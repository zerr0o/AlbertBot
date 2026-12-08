"""Vérifie la HUD AlbertBot : capture DXGI (dxcam) du rect du HUD + stats.

Usage: python verify_hud.py <logfile> <png_sortie>
Rect physique parsé dans le log du spike (GetWindowRect).
Layout multi-écrans : dxcam capture par output ; on traduit le rect virtuel
en coordonnées locales de l'output qui le couvre (DesktopCoordinates).
"""
import sys, re, time
import dxcam
from PIL import Image

log_path, out_png = sys.argv[1], sys.argv[2]
txt = open(log_path, encoding="utf-8", errors="replace").read()
m = re.search(r"left=(-?\d+) top=(-?\d+) right=(-?\d+) bottom=(-?\d+)", txt)
if not m:
    print("RECT INTROUVABLE dans", log_path); sys.exit(1)
L, T, R, B = map(int, m.groups())
print(f"rect physique: ({L},{T})-({R},{B})")

factory = dxcam.__dict__["__factory"]
target = None
for dev_i, outputs in enumerate(factory.outputs):
    for out_i, o in enumerate(outputs):
        dc = o.desc.DesktopCoordinates
        if dc.left <= L and dc.top <= T and dc.right >= R and dc.bottom >= B:
            target = (dev_i, out_i, (dc.left, dc.top, dc.right, dc.bottom))
            break
    if target:
        break
if target is None:
    print("aucun output DXGI ne couvre le rect"); sys.exit(1)
dev_i, out_i, (ol, ot, orr, ob) = target
print(f"output device#{dev_i} idx#{out_i}: ({ol},{ot})-({orr},{ob})")

cam = dxcam.create(device_idx=dev_i, output_idx=out_i, max_buffer_len=16)
region = (L - ol, T - ot, R - ol, B - ot)
frame = None
for _ in range(40):
    frame = cam.grab(region=region, copy=True)
    if frame is not None and getattr(frame, "size", 0):
        break
    time.sleep(0.1)
cam.release()
if frame is None:
    print("grab échoué"); sys.exit(1)
img = Image.fromarray(frame[:, :, :3])
img.save(out_png)
a = frame[:, :, :3].astype(float)
print(f"crop {out_png}: {frame.shape[1]}x{frame.shape[0]} px, mean RGB={a[...,0].mean():.1f},{a[...,1].mean():.1f},{a[...,2].mean():.1f}, lum mean={a.mean():.1f} stdev={a.std():.1f} min={int(a.min())} max={int(a.max())}")
