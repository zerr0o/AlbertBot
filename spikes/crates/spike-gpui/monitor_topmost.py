"""Monitore le ex-style de la fenêtre gpui (classe 'Zed::Window') pendant que l'app tourne."""
import ctypes, subprocess, time, os, sys
from ctypes import wintypes

user32 = ctypes.windll.user32
try:
    user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
except Exception:
    pass

GWL_EXSTYLE = -20
GWL_STYLE = -16
WS_EX_TOPMOST = 0x8

exe = r"E:\Documents\GitHub\AlbertBot\target\debug\spike-gpui.exe"
log = r"E:\Documents\GitHub\AlbertBot\crates\spike-gpui\run_mon.log"
env = dict(os.environ)
p = subprocess.Popen([exe], stdout=open(log, "w", encoding="utf-8"), stderr=subprocess.STDOUT, env=env)
time.sleep(3)

hwnd = user32.FindWindowW(None, "Zed::Window")
print("hwnd =", hwnd)
if not hwnd:
    p.terminate(); sys.exit(1)

user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]
user32.GetWindowLongW.restype = ctypes.c_long
user32.IsWindowVisible.argtypes = [wintypes.HWND]
rect = wintypes.RECT()
user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]

last = None
t0 = time.time()
transitions = []
while time.time() - t0 < 8:
    ex = user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & 0xFFFFFFFF
    st = user32.GetWindowLongW(hwnd, GWL_STYLE) & 0xFFFFFFFF
    vis = user32.IsWindowVisible(hwnd)
    user32.GetWindowRect(hwnd, ctypes.byref(rect))
    cur = (ex, st, vis, rect.left, rect.top, rect.right, rect.bottom)
    if cur != last:
        t = time.time() - t0
        transitions.append((t, ex, st, vis, (rect.left, rect.top, rect.right, rect.bottom)))
        print(f"t={t:5.2f}s ex={ex:08X} style={st:08X} visible={vis} rect={(rect.left, rect.top, rect.right, rect.bottom)} topmost={bool(ex & WS_EX_TOPMOST)}")
        last = cur
    time.sleep(0.03)

p.terminate()
try: p.wait(timeout=8)
except Exception: p.kill()
print("transitions:", len(transitions))
print("--- app log tail ---")
print(open(log, encoding="utf-8", errors="replace").read()[-800:])
