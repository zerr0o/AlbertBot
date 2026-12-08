"""Explore les arbres UIA des fenetres cibles (grounding spike).

Dump : nom, ControlType, BoundingRectangle, AutomationId pour les controles
des fenetres Bloc-notes et Explorateur. Mesure aussi le temps d'enumeration
UIA (plafond 150 elements, budget 300 ms).

Exec : spikes\io\.venv\Scripts\python.exe spikes\io\scripts\explore_uia.py
"""
import ctypes
import ctypes.wintypes
import time

import uiautomation as auto

user32 = ctypes.windll.user32
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))  # PER_MONITOR_AWARE_V2


def find_windows(title_substrings):
    """Renvoie [(hwnd, titre)] pour les fenetres visibles dont le titre contient un motif."""
    EnumWindowsProc = ctypes.WINFUNCTYPE(ctypes.c_bool, ctypes.c_void_p, ctypes.c_void_p)
    wins = []

    def cb(hwnd, lp):
        if user32.IsWindowVisible(hwnd):
            n = user32.GetWindowTextLengthW(hwnd)
            buf = ctypes.create_unicode_buffer(n + 1)
            user32.GetWindowTextW(hwnd, buf, n + 1)
            title = buf.value
            if any(t.lower() in title.lower() for t in title_substrings):
                wins.append((int(hwnd), title))
        return True

    user32.EnumWindows(EnumWindowsProc(cb), 0)
    return wins


def dump_tree(ctrl, depth=0, max_depth=4, max_elems=60, out=None):
    if out is None:
        out = []
    if len(out) >= max_elems or depth > max_depth:
        return out
    try:
        name = ctrl.Name
        ct = ctrl.ControlTypeName
        rid = ctrl.ClassName
        br = ctrl.BoundingRectangle
        out.append((depth, ct, name, rid, br))
    except Exception as e:
        out.append((depth, "ERR", str(e), "", None))
        return out
    try:
        for child in ctrl.GetChildren():
            dump_tree(child, depth + 1, max_depth, max_elems, out)
            if len(out) >= max_elems:
                break
    except Exception:
        pass
    return out


def main():
    targets = []
    np_wins = find_windows(["Bloc-notes", "Notepad"])
    print("Bloc-notes:", np_wins)
    if np_wins:
        targets.append(("notepad", np_wins[0][0]))
    ex_wins = find_windows(["Explorateur de fichiers"])
    print("Explorateur:", [(h, t) for h, t in ex_wins])
    # prendre la fenetre la plus grande sur le moniteur primaire
    best = None
    for hwnd, title in ex_wins:
        r = ctypes.wintypes.RECT()
        user32.GetWindowRect(hwnd, ctypes.byref(r))
        area = (r.right - r.left) * (r.bottom - r.top)
        if best is None or area > best[0]:
            best = (area, hwnd, title)
    if best:
        targets.append(("explorer", best[1]))

    for name, hwnd in targets:
        print(f"\n===== {name} (hwnd={hwnd}) =====")
        t0 = time.perf_counter()
        ctrl = auto.ControlFromHandle(hwnd)
        t1 = time.perf_counter()
        print(f"ControlFromHandle: {(t1-t0)*1000:.1f} ms")
        rows = dump_tree(ctrl, max_depth=4, max_elems=60)
        t2 = time.perf_counter()
        print(f"dump {len(rows)} elems: {(t2-t1)*1000:.1f} ms")
        for depth, ct, nm, rid, br in rows:
            brs = f"({br.left},{br.top},{br.right},{br.bottom})" if br else "-"
            print("  " * depth + f"{ct} | {nm!r} | {rid} | {brs}")

    # Mesure latence enumeration UIA : plafond 150 elements, budget 300 ms
    print("\n===== latence enumeration UIA (plafond 150, budget 300 ms) =====")
    for name, hwnd in targets:
        ctrl = auto.ControlFromHandle(hwnd)
        count = 0
        budget_hit = False
        t0 = time.perf_counter()
        deadline = t0 + 0.300

        def walk(c, depth):
            nonlocal count, budget_hit
            if count >= 150 or time.perf_counter() > deadline:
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
        elapsed = (time.perf_counter() - t0) * 1000
        print(f"{name}: {count} elements en {elapsed:.1f} ms (budget/150 hit={budget_hit})")


if __name__ == "__main__":
    main()
