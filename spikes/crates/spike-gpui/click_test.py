"""Test clic UI->tokio : lance le spike en mode --interactive, clique sur le bouton Ping.

Usage: python click_test.py <log_app> <x> <y>
(x,y = coordonnées physiques du bouton, lues sur la capture.)
"""
import sys, time, ctypes, subprocess, pathlib

user32 = ctypes.windll.user32
try:
    user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
except Exception:
    pass

log, x, y = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
exe = r"E:\Documents\GitHub\AlbertBot\target\debug\spike-gpui.exe"
env = dict(__import__("os").environ)
env["SPIKE_HUD_NO_AFFINITY"] = "1"
p = subprocess.Popen([exe, "--interactive"], stdout=open(log, "w", encoding="utf-8"),
                     stderr=subprocess.STDOUT, env=env)
time.sleep(4)
# clic
user32.SetCursorPos(x, y)
time.sleep(0.3)
user32.mouse_event(0x0002, 0, 0, 0, 0)  # LEFTDOWN
time.sleep(0.05)
user32.mouse_event(0x0004, 0, 0, 0, 0)  # LEFTUP
time.sleep(2)
p.terminate()
try: p.wait(timeout=8)
except Exception: p.kill()
txt = pathlib.Path(log).read_text(encoding="utf-8", errors="replace")
print(txt)
print("PING_RECU =", "ping #" in txt and "reçu" in txt)
