"""Mesure de reference dxcam (duplication DXGI via la lib dxcam).

Protocole comparable au bench Rust (spike_io::capture_dxgi) : une fenetre
blink tkinter 32x32 topmost change de contenu a chaque iteration (present DWM
garanti) ; on mesure du declenchement jusqu'a l'obtention d'une frame neuve
(cam.grab(new_frame_only=True), thread de capture deja demarre).

Exec : python spikes\io\scripts\dxcam_ref.py  (dxcam + tkinter requis)
"""
import json
import os
import statistics
import time
import tkinter as tk

import dxcam

N = 30
OUT = os.path.join(os.path.dirname(__file__), "..", "dxcam_ref.json")


def main():
    root = tk.Tk()
    root.overrideredirect(True)
    root.geometry("32x32+8+8")  # coin haut-gauche du moniteur primaire
    root.attributes("-topmost", True)
    root.configure(bg="black")
    dark = [True]

    def blink():
        dark[0] = not dark[0]
        root.configure(bg="black" if dark[0] else "white")
        root.update()

    cam = dxcam.create(device_idx=0, output_idx=None, output_color="BGRA")
    print(f"cam: {cam.width}x{cam.height} region={cam.region}")
    cam.start(target_fps=60)
    time.sleep(0.3)

    samples = []
    for i in range(N):
        blink()  # present DWM garanti
        t0 = time.perf_counter()
        frame = cam.grab(new_frame_only=True)
        t1 = time.perf_counter()
        if frame is None:
            print(f"frame {i}: grab a renvoye None")
            continue
        samples.append((t1 - t0) * 1000.0)

    cam.stop()
    cam.release()
    root.destroy()

    if not samples:
        print("aucune mesure")
        return
    samples.sort()
    n = len(samples)

    def pct(q):
        return samples[min(n - 1, int(q * (n - 1) + 0.5))]

    result = {
        "spike": "dxcam_reference",
        "note": "mesure de reference : latence trigger -> frame neuve (thread capture dxcam deja actif)",
        "frames": n,
        "p50_ms": round(pct(0.50), 3),
        "p95_ms": round(pct(0.95), 3),
        "min_ms": round(samples[0], 3),
        "max_ms": round(samples[-1], 3),
        "mean_ms": round(statistics.mean(samples), 3),
        "samples_ms": [round(s, 3) for s in samples],
    }
    with open(OUT, "w", encoding="utf-8") as f:
        json.dump(result, f, indent=1)
    print(json.dumps(result, indent=1))


if __name__ == "__main__":
    main()
