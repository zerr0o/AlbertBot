//! Fenêtre « nudge » : force DWM à présenter une frame sur la sortie capturée.
//! DXGI AcquireNextFrame ne rend une frame QUE si quelque chose a été présenté
//! depuis le dernier appel : écran statique → WAIT_TIMEOUT (vérifié 09/12/2026,
//! premier test computer_observe). Parade : bascule noir/blanc
//! d'une petite fenêtre topmost avant chaque capture. Ici en plus
//! WDA_EXCLUDEFROMCAPTURE (comme le HUD) : le carré reste visible pour l'utilisateur
//! mais n'entre JAMAIS dans la capture.
//! La fenêtre vit sur son propre thread (pump de messages = thread créateur) ;
//! kick() n'utilise que des appels thread-safe (SetWindowPos + PostMessage).
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, InvalidateRect,
    PAINTSTRUCT, UpdateWindow,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_KICK: u32 = 0x8001; // WM_APP + 1
static DARK: AtomicBool = AtomicBool::new(true);

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT { unsafe {
    match msg {
        WM_KICK => {
            DARK.store(!DARK.load(Ordering::Relaxed), Ordering::Relaxed);
            let _ = InvalidateRect(Some(hwnd), None, true);
            let _ = UpdateWindow(hwnd); // WM_PAINT synchrone → present DWM
            LRESULT(0)
        }
        0x000F => {
            // WM_PAINT : noir/blanc selon la bascule courante.
            let dark = DARK.load(Ordering::Relaxed);
            let mut ps = std::mem::zeroed::<PAINTSTRUCT>();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut r = std::mem::zeroed::<RECT>();
            let _ = GetClientRect(hwnd, &mut r);
            let brush = CreateSolidBrush(COLORREF(if dark { 0x000000 } else { 0xFFFFFF }));
            FillRect(hdc, &r, brush);
            let _ = DeleteObject(HGDIOBJ(brush.0));
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}}

pub struct Nudge {
    hwnd: Arc<AtomicIsize>,
}

impl Nudge {
    /// Crée la fenêtre (32x32, topmost, no-activate) sur un thread dédié +
    /// WDA_EXCLUDEFROMCAPTURE. None si la création échoue (capture dégradée).
    pub fn spawn() -> Option<Self> {
        let nudge = Self { hwnd: Arc::new(AtomicIsize::new(0)) };
        let slot = Arc::clone(&nudge.hwnd);
        std::thread::Builder::new()
            .name("nudge".to_string())
            .spawn(move || unsafe {
                let hinst =
                    windows::Win32::System::LibraryLoader::GetModuleHandleW(None).unwrap_or_default();
                let class = w!("AlbertBotNudge");
                let wc = WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(proc),
                    hInstance: HINSTANCE(hinst.0),
                    lpszClassName: class,
                    ..Default::default()
                };
                if RegisterClassExW(&wc) == 0 {
                    return;
                }
                let hwnd = match CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                    class,
                    w!(""),
                    WS_POPUP,
                    8, 8, 32, 32,
                    None, None, Some(HINSTANCE(hinst.0)), None,
                ) {
                    Ok(h) => h,
                    Err(_) => return,
                };
                // Alpha 12/255 : quasi invisible pour l'utilisateur (remarqué le
                // 09/12/2026 — carré noir gênerait) mais toujours composité par DWM
                // → force le present. WDA_EXCLUDEFROMCAPTURE en plus : jamais capturé.
                let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 12, LWA_ALPHA);
                if !super::overlay::exclude_from_capture(hwnd) {
                    let _ = DestroyWindow(hwnd);
                    return;
                }
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                slot.store(hwnd.0 as isize, Ordering::Release);
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                slot.store(0, Ordering::Release);
            })
            .ok()?;
        Some(nudge)
    }

    pub(super) fn hwnd(&self) -> isize {
        self.hwnd.load(Ordering::Acquire)
    }

    /// Déplace le carré en (x, y) — coin haut-gauche de la sortie cible — puis
    /// bascule noir/blanc : garantit un present DWM sur CETTE sortie (multi-écran).
    pub fn kick(&self, x: i32, y: i32) {
        let h = self.hwnd();
        if h == 0 {
            return; // thread pas encore prêt : la capture réessaiera
        }
        let hwnd = HWND(h as *mut std::ffi::c_void);
        unsafe {
            let _ = SetWindowPos(
                hwnd, None, x, y, 0, 0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
            let _ = PostMessageW(Some(hwnd), WM_KICK, WPARAM(0), LPARAM(0));
        }
    }
}
