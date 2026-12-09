"""Repro minimale : SetWindowLongPtr/SetWindowPos TOPMOST sur une fenêtre Win32 brute."""
import ctypes, time
from ctypes import wintypes

user32 = ctypes.windll.user32
try:
    user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
except Exception:
    pass

WNDPROC = ctypes.WINFUNCTYPE(ctypes.c_long, wintypes.HWND, ctypes.c_uint, wintypes.WPARAM, wintypes.LPARAM)
user32.DefWindowProcW.restype = ctypes.c_long

GWL_EXSTYLE = -20
WS_EX_TOPMOST = 0x8
WS_EX_TOOLWINDOW = 0x80
WS_EX_NOREDIRECTIONBITMAP = 0x00200000
SWP_NOMOVE, SWP_NOSIZE, SWP_NOACTIVATE = 0x2, 0x1, 0x10
HWND_TOPMOST = wintypes.HWND(-1)

user32.GetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int]; user32.GetWindowLongW.restype = ctypes.c_long
user32.SetWindowLongW.argtypes = [wintypes.HWND, ctypes.c_int, ctypes.c_long]
user32.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_uint]

def make_window(extra_ex, label):
    cls = f"ReproClass_{label}"
    wc = ctypes.c_void_p  # placeholder
    class WNDCLASS(ctypes.Structure):
        _fields_ = [("style", ctypes.c_uint), ("lpfnWndProc", WNDPROC), ("cbClsExtra", ctypes.c_int),
                    ("cbWndExtra", ctypes.c_int), ("hInstance", wintypes.HINSTANCE), ("hIcon", wintypes.HANDLE),
                    ("hCursor", wintypes.HANDLE), ("hbrBackground", wintypes.HANDLE),
                    ("lpszMenuName", ctypes.c_wchar_p), ("lpszClassName", ctypes.c_wchar_p)]
    wc = WNDCLASS()
    wc.lpfnWndProc = WNDPROC(user32.DefWindowProcW)
    wc.hInstance = ctypes.windll.kernel32.GetModuleHandleW(None)
    wc.lpszClassName = cls
    atom = user32.RegisterClassW(ctypes.byref(wc))
    hwnd = user32.CreateWindowExW(extra_ex, cls, cls, 0, 100, 100, 300, 100, None, None, wc.hInstance, None)
    return hwnd

def probe(hwnd, label):
    ex0 = user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & 0xFFFFFFFF
    prev = user32.SetWindowLongW(hwnd, GWL_EXSTYLE, ex0 | WS_EX_TOPMOST) & 0xFFFFFFFF
    ex1 = user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & 0xFFFFFFFF
    user32.SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
    ex2 = user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & 0xFFFFFFFF
    time.sleep(2)
    ex3 = user32.GetWindowLongW(hwnd, GWL_EXSTYLE) & 0xFFFFFFFF
    print(f"{label}: ex0={ex0:08X} prev={prev:08X} aprèsSetLong={ex1:08X} topmost={bool(ex1&WS_EX_TOPMOST)} "
          f"aprèsSetPos={ex2:08X} topmost={bool(ex2&WS_EX_TOPMOST)} +2s={ex3:08X} topmost={bool(ex3&WS_EX_TOPMOST)}")
    user32.DestroyWindow(hwnd)

for extra, label in [(0, "plain"), (WS_EX_TOOLWINDOW, "toolwindow"), (WS_EX_NOREDIRECTIONBITMAP, "noreidirbitmap"), (WS_EX_TOOLWINDOW|WS_EX_NOREDIRECTIONBITMAP, "tool+noredir")]:
    h = make_window(extra, label)
    if not h:
        print(label, "create failed"); continue
    probe(h, label)
