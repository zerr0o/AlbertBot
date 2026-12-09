"""Test automatisé AlbertBot : injection de prompt UDP + surveillance JSONL/écran.

Usage : python tests/inject_test.py "prompt" [timeout_s]
"""
import json, socket, sys, time
from pathlib import Path
from datetime import datetime

ROOT = Path(r"E:\Documents\GitHub\AlbertBot")
JSONL = ROOT / "logs" / "albertbot-latency.jsonl"
SHOTS = ROOT / "target" / "shots"
SHOTS.mkdir(parents=True, exist_ok=True)


def send_prompt(text, port=39017):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.sendto(text.encode("utf-8"), ("127.0.0.1", port))


def load_events():
    with open(JSONL, encoding="utf-8") as f:
        return [json.loads(l) for l in f if l.strip()]


def shot(name):
    from PIL import ImageGrab
    img = ImageGrab.grab(all_screens=True)
    img = img.resize((max(1, img.width // 4), max(1, img.height // 4)))
    img.save(SHOTS / name)
    print(f"[shot] {name}", flush=True)


def main():
    prompt = sys.argv[1] if len(sys.argv) > 1 else "mets de la musique sur youtube"
    timeout = float(sys.argv[2]) if len(sys.argv) > 2 else 180
    shot("pre.png")
    base = len(load_events())
    t0 = time.time()
    send_prompt(prompt)
    print(f"[inject] {prompt!r} @ {datetime.now():%H:%M:%S}", flush=True)
    seen, last_shot = 0, t0
    while time.time() - t0 < timeout:
        evs = load_events()[base:]
        for e in evs[seen:]:
            t = datetime.fromtimestamp(e["epoch_ms"] / 1000).strftime("%H:%M:%S")
            rest = {k: v for k, v in e.items() if k not in ("t_rel_ms", "epoch_ms", "event", "root")}
            print(f"{t} {e['event']:16s} {json.dumps(rest, ensure_ascii=False)[:150]}", flush=True)
        seen = len(evs)
        if any(e["event"] == "turn_done" for e in evs):
            print(f"[ok] turn_done en {time.time() - t0:.1f}s", flush=True)
            break
        if any(e["event"] == "stt_error" for e in evs):
            print("[err] stt_error", flush=True)
            break
        if time.time() - last_shot > 20:
            shot(f"mid_{int(time.time() - t0)}s.png")
            last_shot = time.time()
        time.sleep(0.5)
    else:
        print(f"[timeout] pas de turn_done apres {timeout}s", flush=True)
    shot("post.png")
    evs = load_events()[base:]
    print(f"[fin] {len(evs)} evenements, dernier: {evs[-1]['event'] if evs else '-'}", flush=True)


if __name__ == "__main__":
    main()
