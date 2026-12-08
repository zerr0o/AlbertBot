r"""Grounding spike : vraies captures d'apps + vision basalt (AlbertBot Phase 0).

Protocole :
1. Apps cibles : Calculatrice (lancee par nous), Explorateur (fenetre
   existante), Parametres (lances par nous). Discord/Studio en bonus si le
   temps le permet.
2. Capture du moniteur via spike-io dump-frame (DXGI duplication), decoupe au
   rectangle de la fenetre, resize <= 1280 px (PIL).
3. Ground truth = rectangles UIA (coordinates ecran physiques) mappees dans
   l'image redimensionnee.
4. Deux appels basalt par capture : coordinates normalisees 0-1000 vs pixels
   bruts de l'image. Config : x-session-id albertbot-io +
   x-session-conversations 1, reasoning_effort "none" top-level.
5. Score : point predit dans le rectangle vrai.
6. Latence UIA : ControlFromHandle + enumeration plafonnee (150 elements,
   budget 300 ms).

Exec : spikes\io\.venv\Scripts\python.exe spikes\io\scripts\grounding.py
"""
import base64
import ctypes
import ctypes.wintypes as wt
import json
import os
import re
import subprocess
import sys
import time

import requests
import uiautomation as auto
from PIL import Image

ROOT = r"E:\Documents\GitHub\AlbertBot"
FRAMES_DIR = os.path.join(ROOT, "spikes", "io", "frames")
DUMP_EXE = os.path.join(ROOT, "target", "release", "dump-frame.exe")
VENVPY = os.path.join(ROOT, "spikes", "io", ".venv", "Scripts", "python.exe")
API = "http://127.0.0.1:8080/v1/chat/completions"
MODEL = "qwen4-35b-a3b"
MAX_SIDE = 1280

user32 = ctypes.windll.user32
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))  # PER_MONITOR_AWARE_V2


# ---------------------------------------------------------------------------
# Fenetres
# ---------------------------------------------------------------------------

def find_windows(title_substrings, visible_only=True):
    EnumWindowsProc = ctypes.WINFUNCTYPE(ctypes.c_bool, wt.HWND, wt.LPARAM)
    wins = []

    def cb(hwnd, lp):
        vis = user32.IsWindowVisible(hwnd)
        if visible_only and not vis:
            return True
        n = user32.GetWindowTextLengthW(hwnd)
        buf = ctypes.create_unicode_buffer(n + 1)
        user32.GetWindowTextW(hwnd, buf, n + 1)
        title = buf.value
        if any(_norm_title(t) in _norm_title(title) for t in title_substrings):
            r = wt.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(r))
            wins.append({"hwnd": int(hwnd), "title": title,
                         "rect": (r.left, r.top, r.right, r.bottom)})
        return True

    user32.EnumWindows(EnumWindowsProc(cb), 0)
    return wins


def _norm_title(t):
    import unicodedata
    t = unicodedata.normalize("NFD", t or "")
    t = "".join(c for c in t if unicodedata.category(c) != "Mn")
    return t.lower()


def wait_window(title_substrings, timeout=8.0, visible_only=True):
    deadline = time.time() + timeout
    while time.time() < deadline:
        wins = find_windows(title_substrings, visible_only)
        if wins:
            # fenetre la plus grande (la vraie fenetre app)
            wins.sort(key=lambda w: (w["rect"][2]-w["rect"][0]) * (w["rect"][3]-w["rect"][1]),
                      reverse=True)
            return wins[0]
        time.sleep(0.25)
    return None


def move_window(hwnd, x, y):
    # SWP_NOSIZE (garde la taille) | SWP_NOZORDER | SWP_NOACTIVATE ; on bouge.
    user32.SetWindowPos(hwnd, None, x, y, 0, 0, 0x0001 | 0x0004 | 0x0400)


def focus_window(hwnd):
    # SetForegroundWindow simple est souvent bloque (foreground lock) :
    # attache notre thread au thread au premier plan, puis force.
    kernel32 = ctypes.windll.kernel32
    fg = user32.GetForegroundWindow()
    fg_tid = user32.GetWindowThreadProcessId(fg, None)
    cur_tid = kernel32.GetCurrentThreadId()
    user32.AttachThreadInput(cur_tid, fg_tid, True)
    user32.BringWindowToTop(hwnd)
    user32.SetForegroundWindow(hwnd)
    user32.ShowWindow(hwnd, 5)  # SW_SHOW
    time.sleep(0.35)
    user32.AttachThreadInput(cur_tid, fg_tid, False)


# ---------------------------------------------------------------------------
# Capture (DXGI via dump-frame) + decoupe/resize
# ---------------------------------------------------------------------------

def capture_monitor(monitor_index=0):
    """Capture le moniteur via dump-frame ; renvoie (Image, meta)."""
    name = f"monitor{monitor_index}_{int(time.time())}"
    out = os.path.join(FRAMES_DIR, name + ".bgra")
    cmd = [DUMP_EXE, "--out", out, "--monitor", str(monitor_index)]
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        raise RuntimeError(f"dump-frame echoue: {r.stdout} {r.stderr}")
    meta = json.load(open(out + ".meta.json", encoding="utf-8"))
    w, h = meta["output_size"]
    # BGRA brut (octets B,G,R,A) -> RGB pour PIL
    import numpy as np
    arr = np.frombuffer(open(out, "rb").read(), dtype=np.uint8).reshape(h, w, 4)
    img = Image.fromarray(arr[:, :, [2, 1, 0]], "RGB")
    os.remove(out)
    return img, meta


def capture_monitor_probe(monitor_index=0):
    """Comme capture_monitor mais renvoie meta sans garder l'image (sonde)."""
    name = f"probe{monitor_index}_{int(time.time())}"
    out = os.path.join(FRAMES_DIR, name + ".bgra")
    cmd = [DUMP_EXE, "--out", out, "--monitor", str(monitor_index)]
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
    if r.returncode != 0:
        raise RuntimeError(f"dump-frame echoue: {r.stdout} {r.stderr}")
    meta = json.load(open(out + ".meta.json", encoding="utf-8"))
    os.remove(out)
    os.remove(out + ".meta.json")
    return None, meta


def find_monitor_for_rect(rect):
    """Index du moniteur (DXGI) contenant le centre du rectangle."""
    cx = (rect[0] + rect[2]) // 2
    cy = (rect[1] + rect[3]) // 2
    for cand in (0, 1, 2):
        try:
            _, meta = capture_monitor_probe(cand)
            ow, oh = meta["output_size"]
            ox, oy = meta.get("monitor_origin", [0, 0])
            if ox <= cx < ox + ow and oy <= cy < oy + oh:
                return cand
        except Exception:
            continue
    return 0


def crop_resize(img, rect, mon_origin=(0, 0), mon_size=None):
    """Roging au rectangle fenetre (coords screen -> locales au moniteur,
    clamp au moniteur) + resize <= 1280."""
    l, t, r_, b = rect
    ox, oy = mon_origin
    l, t, r_, b = l - ox, t - oy, r_ - ox, b - oy
    if mon_size:
        l = max(l, 0); t = max(t, 0)
        r_ = min(r_, mon_size[0]); b = min(b, mon_size[1])
    crop = img.crop((l, t, r_, b))
    cw, ch = crop.size
    scale = min(1.0, MAX_SIDE / max(cw, ch))
    if scale < 1.0:
        crop = crop.resize((max(1, int(cw * scale)), max(1, int(ch * scale))), Image.LANCZOS)
    return crop, scale


# ---------------------------------------------------------------------------
# UIA : ground truth + latence
# ---------------------------------------------------------------------------

def uia_walk(ctrl, max_elems=400, max_depth=12):
    """Enumeration breadth-first plafonnee ; renvoie (elems, elapsed_ms, hit_cap)."""
    elems = []
    hit_cap = False
    t0 = time.perf_counter()

    def walk(c, depth):
        nonlocal hit_cap
        if len(elems) >= max_elems or depth > max_depth:
            hit_cap = True
            return
        try:
            elems.append({
                "name": c.Name, "ctype": c.ControlTypeName, "class": c.ClassName,
                "rect": c.BoundingRectangle,
            })
        except Exception:
            return
        try:
            for ch in c.GetChildren():
                walk(ch, depth + 1)
                if len(elems) >= max_elems:
                    hit_cap = True
                    return
        except Exception:
            pass

    walk(ctrl, 0)
    return elems, (time.perf_counter() - t0) * 1000, hit_cap


def uia_latency(hwnd, cap=150, budget_ms=300):
    """Mesure latence UIA comme specifie au plan : plafond 150 elements,
    budget 300 ms. Renvoie dict de mesures."""
    t0 = time.perf_counter()
    ctrl = auto.ControlFromHandle(hwnd)
    t_handle = (time.perf_counter() - t0) * 1000
    count = 0
    budget_hit = False
    t1 = time.perf_counter()
    deadline = t1 + budget_ms / 1000.0

    def walk(c, depth):
        nonlocal count, budget_hit
        if count >= cap or time.perf_counter() > deadline:
            budget_hit = True
            return
        count += 1
        try:
            for ch in c.GetChildren():
                walk(ch, depth + 1)
                if budget_hit:
                    return
        except Exception:
            pass

    walk(ctrl, 0)
    t_walk = (time.perf_counter() - t1) * 1000
    return {"control_from_handle_ms": round(t_handle, 1),
            "walk_ms": round(t_walk, 1),
            "elements": count, "cap": cap, "budget_ms": budget_ms,
            "budget_hit": budget_hit,
            "total_ms": round(t_handle + t_walk, 1)}


import unicodedata


def _norm(t):
    """minuscules + sans accents (pour matcher 'égal' avec 'egal')."""
    t = unicodedata.normalize("NFD", t or "")
    t = "".join(c for c in t if unicodedata.category(c) != "Mn")
    return t.lower()


def match_target(elems, needles, ctype_filter=None):
    """Premier element dont le nom contient un des motifs (accents/casse ignores)."""
    if isinstance(needles, str):
        needles = [needles]
    needles_n = [_norm(n) for n in needles]
    for e in elems:
        if ctype_filter and not e["ctype"].startswith(ctype_filter):
            continue
        if e["name"]:
            en = _norm(e["name"])
            if any(nd in en for nd in needles_n):
                return e
    return None


# ---------------------------------------------------------------------------
# Basalt
# ---------------------------------------------------------------------------

def call_basalt(image_path, prompt, max_tokens=700):
    headers = {
        "x-session-id": "albertbot-io",
        "x-session-conversations": "1",
        "Content-Type": "application/json",
    }
    b64 = base64.b64encode(open(image_path, "rb").read()).decode()
    payload = {
        "model": MODEL,
        "messages": [{"role": "user", "content": [
            {"type": "text", "text": prompt},
            {"type": "image_url", "image_url": {"url": f"data:image/png;base64,{b64}"}},
        ]}],
        "reasoning_effort": "none",
        "max_tokens": max_tokens,
        "temperature": 0,
        "stream": False,
    }
    t0 = time.perf_counter()
    resp = requests.post(API, headers=headers, json=payload, timeout=180)
    dt = (time.perf_counter() - t0) * 1000
    resp.raise_for_status()
    data = resp.json()
    usage = data.get("usage", {})
    content = data["choices"][0]["message"]["content"]
    return dt, usage, content


def parse_json_response(text):
    """Extrait le premier objet JSON du texte (gere les fences ```)."""
    m = re.search(r"\{.*\}", text, re.S)
    if not m:
        return None
    try:
        return json.loads(m.group(0))
    except Exception:
        return None


def prompt_for(elements_desc, img_w, img_h, mode):
    if mode == "normalized":
        coord_spec = (f"COORDONNEES NORMALISEES 0-1000 par rapport a l'image "
                      f"(x: 0=bord gauche, 1000=bord droit ; y: 0=haut, 1000=bas).")
    else:
        coord_spec = (f"COORDONNEES EN PIXELS de l'image fournie ({img_w}x{img_h}), "
                      f"origine en haut-a-gauche.")
    listing = "\n".join(f"- {name} : {desc}" for name, desc in elements_desc)
    return (
        "Capture d'écran d'une fenetre d'application Windows (redimensionnee).\n"
        f"Localise chaque element demande et donne le POINT CENTRAL de son rectangle.\n"
        f"{coord_spec}\n"
        f"Elements a localiser :\n{listing}\n"
        "Reponds UNIQUEMENT avec un objet JSON de la forme :\n"
        '{"targets": [{"name": "<nom>", "x": <int>, "y": <int>}]}\n'
        "Si un element n'est pas visible, mets x=-1 et y=-1."
    )


# ---------------------------------------------------------------------------
# Score
# ---------------------------------------------------------------------------

def score_mode(mode, parsed, targets_gt, img_size):
    """targets_gt: {name: (l,t,r,b) en coords IMAGE}. Renvoie (hits, details)."""
    hits = 0
    details = []
    pred = {}
    if parsed and isinstance(parsed.get("targets"), list):
        for t in parsed["targets"]:
            if isinstance(t, dict) and "name" in t:
                pred[str(t["name"]).strip().lower()] = (t.get("x"), t.get("y"))
    W, H = img_size
    for name, (l, t_, r_, b_) in targets_gt.items():
        key = name.lower()
        # correspondance souple sur le nom renvoye
        px = py = None
        for k, v in pred.items():
            if k == key or key in k or k in key:
                px, py = v
                break
        if px is None or py is None or px == -1 or py == -1:
            details.append({"name": name, "hit": False, "reason": "absent/invalide",
                            "pred": [px, py]})
            continue
        if mode == "normalized":
            x = px / 1000.0 * W
            y = py / 1000.0 * H
        else:
            x, y = float(px), float(py)
        hit = (l <= x <= r_) and (t_ <= y <= b_)
        # distance au rectangle (centree) pour diagnostic
        cx, cy = (l + r_) / 2, (t_ + b_) / 2
        dist = ((x - cx) ** 2 + (y - cy) ** 2) ** 0.5
        details.append({"name": name, "hit": hit, "pred_img": [round(x, 1), round(y, 1)],
                        "gt_rect_img": [l, t_, r_, b_], "dist_to_center_px": round(dist, 1)})
        hits += 1 if hit else 0
    return hits, details


# ---------------------------------------------------------------------------
# Pipeline par app
# ---------------------------------------------------------------------------

def process_app(app_name, hwnd, rect, targets_spec, results, monitor_index=None):
    print(f"\n===== {app_name} (hwnd={hwnd}) rect={rect} =====")
    focus_window(hwnd)
    if monitor_index is None:
        monitor_index = find_monitor_for_rect(rect)
    print(f"moniteur DXGI : {monitor_index}")

    img_full, meta = capture_monitor(monitor_index)
    mon_origin = tuple(meta.get("monitor_origin", [0, 0]))
    img, scale = crop_resize(img_full, rect, mon_origin, meta["output_size"])
    img_path = os.path.join(FRAMES_DIR, f"{app_name}.png")
    img.save(img_path)
    print(f"capture : {img.size[0]}x{img.size[1]} (scale={scale:.3f}) -> {img_path}")

    # UIA : tree + latence
    lat = uia_latency(hwnd)
    print(f"latence UIA : {lat}")
    ctrl = auto.ControlFromHandle(hwnd)
    elems, walk_ms, hit_cap = uia_walk(ctrl)
    print(f"UIA walk : {len(elems)} elements en {walk_ms:.1f} ms (cap={hit_cap})")

    # ground truth
    targets_gt = {}
    elements_desc = []
    for name, desc, needle, ctype in targets_spec:
        e = match_target(elems, needle, ctype)
        if e is None:
            print(f"  GT introuvable : {name} (motif {needle!r})")
            continue
        br = e["rect"]
        # rect UIA (ecran physique) -> coords image
        l = (br.left - rect[0]) * scale
        t = (br.top - rect[1]) * scale
        r = (br.right - rect[0]) * scale
        b = (br.bottom - rect[1]) * scale
        if r <= l or b <= t:
            print(f"  GT hors image : {name}")
            continue
        targets_gt[name] = (l, t, r, b)
        elements_desc.append((name, desc))
        print(f"  GT {name}: {e['ctype']} {e['name']!r} rect_ecran=({br.left},{br.top},{br.right},{br.bottom})")

    app_result = {"app": app_name, "hwnd": hwnd, "window_rect": rect,
                  "image_size": img.size, "scale": round(scale, 4),
                  "uia_latency": lat, "uia_walk_elements": len(elems),
                  "uia_walk_ms": round(walk_ms, 1), "modes": {}}

    for mode in ["normalized", "pixels"]:
        prompt = prompt_for(elements_desc, img.size[0], img.size[1], mode)
        dt, usage, content = call_basalt(img_path, prompt)
        parsed = parse_json_response(content)
        hits, details = score_mode(mode, parsed, targets_gt, img.size)
        n = len(targets_gt)
        app_result["modes"][mode] = {
            "latency_ms": round(dt, 1),
            "usage": {k: usage.get(k) for k in ("prompt_tokens", "completion_tokens", "total_tokens")},
            "cached_tokens": (usage.get("prompt_tokens_details") or {}).get("cached_tokens"),
            "hits": hits, "targets": n,
            "details": details,
            "raw_response": content[:800],
        }
        print(f"  mode {mode}: {hits}/{n} en {dt:.0f} ms, tokens={usage.get('prompt_tokens')}/{usage.get('completion_tokens')}")

    results["apps"].append(app_result)
    return app_result


def main():
    os.makedirs(FRAMES_DIR, exist_ok=True)
    results = {"spike": "grounding_real_captures", "model": MODEL,
               "max_side_px": MAX_SIDE, "apps": [], "notes": []}

    # --- 1. Calculatrice (lancee par nous) ---
    subprocess.Popen(["calc.exe"])
    calc = wait_window(["Calculatrice", "Calculator"], timeout=10)
    if calc:
        move_window(calc["hwnd"], 80, 80)
        time.sleep(0.4)
        r = wt.RECT()
        user32.GetWindowRect(calc["hwnd"], ctypes.byref(r))
        calc_rect = (r.left, r.top, r.right, r.bottom)
        targets = [
            ("bouton_7", "le bouton du chiffre 7", ["sept"], "Button"),
            ("bouton_moins", "le bouton de soustraction (-)", ["moins"], "Button"),
            ("bouton_plus", "le bouton d'addition (+)", ["plus"], "Button"),
            ("bouton_egale", "le bouton egal (=)", ["egal"], "Button"),
            ("affichage", "la zone d'affichage du calcul (en haut)", ["affichage"], None),
        ]
        process_app("calculator", calc["hwnd"], calc_rect, targets, results)
    else:
        results["notes"].append("Calculatrice : fenetre introuvable")

    # --- 2. Explorateur (fenetre existante de l'utilisateur, non deplacee) ---
    ex = None
    for subs in (["970evo"], ["ce pc"], ["explorateur de fichiers"]):
        wins = find_windows(subs)
        if wins:
            wins.sort(key=lambda w: (w["rect"][2]-w["rect"][0]) * (w["rect"][3]-w["rect"][1]), reverse=True)
            ex = wins[0]
            break
    if ex:
        targets = [
            ("barre_adresses", "la barre d'adresses en haut", ["barre d'adresses", "barre d"], "Edit"),
            ("zone_recherche", "la zone de recherche", ["rechercher dans", "rechercher"], "Edit"),
            ("bouton_precedent", "le bouton de navigation precedente", ["precedent"], "Button"),
            ("bouton_nouveau", "le bouton Nouveau", ["nouveau"], "Button"),
            ("bouton_fermer", "le bouton de fermeture de la fenetre", ["fermer"], "Button"),
        ]
        process_app("explorer", ex["hwnd"], ex["rect"], targets, results)
    else:
        results["notes"].append("Explorateur : fenetre '970evo' introuvable")

    # --- 3. Parametres (lances par nous) ---
    subprocess.Popen("start ms-settings:", shell=True)
    st = wait_window(["Parametres", "Settings"], timeout=10)
    if st:
        move_window(st["hwnd"], 700, 80)
        time.sleep(0.4)
        r = wt.RECT()
        user32.GetWindowRect(st["hwnd"], ctypes.byref(r))
        st_rect = (r.left, r.top, r.right, r.bottom)
        targets = [
            ("zone_recherche", "la zone de recherche des parametres (en haut)", ["rechercher un parametre"], "Edit"),
            ("bouton_retour", "le bouton Retour (en haut a gauche)", ["retour"], "Button"),
            ("item_systeme", "l'entree de navigation 'Systeme'", ["systeme"], "ListItem"),
        ]
        process_app("settings", st["hwnd"], st_rect, targets, results)
    else:
        results["notes"].append("Parametres : fenetre introuvable")

    # --- 4. Discord (Electron, app utilisateur) : best effort ---
    import numpy as np  # noqa: F401 (dispo dans le venv)
    dw = None
    wins = find_windows(["discord"])
    if wins:
        wins.sort(key=lambda w: (w["rect"][2]-w["rect"][0]) * (w["rect"][3]-w["rect"][1]), reverse=True)
        dw = wins[0]
    if dw:
        mon_index = 0
        try:
            outs = json.load(open(os.path.join(FRAMES_DIR, "monitor0.meta.json"), encoding="utf-8")) if False else None
        except Exception:
            outs = None
        # enumeration via dump-frame non dispo ici : on capture le moniteur
        # primaire par defaut ; si la fenetre est ailleurs, on essaie les
        # moniteurs voisins (0, 1, 2) et on garde celui qui la contient.
        mon_index = find_monitor_for_rect(dw["rect"])
        targets = [
            ("zone_message", "la zone de saisie de message (en bas)", ["ecrire un message", "message"], None),
            ("zone_recherche", "la barre de recherche (en haut)", ["rechercher"], None),
        ]
        process_app("discord", dw["hwnd"], dw["rect"], targets, results, monitor_index=mon_index)
    else:
        results["notes"].append("Discord : fenetre introuvable")

    # --- Resume ---
    print("\n===== RESUME =====")
    for app in results["apps"]:
        for mode, m in app["modes"].items():
            print(f"{app['app']} [{mode}] : {m['hits']}/{m['targets']} "
                  f"({m['latency_ms']:.0f} ms, prompt={m['usage'].get('prompt_tokens')}, "
                  f"cached={m['cached_tokens']})")
    # cleanup best-effort des apps lancees par nous
    for img in ("CalculatorApp.exe", "Calculator.exe", "SystemSettings.exe"):
        subprocess.run(["taskkill", "/F", "/IM", img], capture_output=True)

    out_path = os.path.join(ROOT, "spikes", "io", "grounding.json")
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(results, f, ensure_ascii=False, indent=1)
    print(f"\nJSON ecrit : {out_path}")


if __name__ == "__main__":
    main()
