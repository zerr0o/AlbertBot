//! Bordure orange autour de chaque écran pendant que le modèle pilote
//! l'ordinateur. Même aspect que Prime Agent Studio : #FF8A24, opaque sur les
//! 2 pixels du bord, fondu quadratique jusqu'à 24 pixels vers l'intérieur.
//! Les fenêtres laissent passer les clics, ne prennent jamais le focus et sont
//! exclues des captures : le modèle ne voit pas la bordure. Sans exclusion
//! confirmée, la bordure n'est pas affichée.
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::*;

const FADE_PX: i32 = 24;
const ALPHA_MAX: f64 = 240.0;
const R: u32 = 255;
const G: u32 = 138;
const B: u32 = 36;
const WM_SHOW: u32 = WM_APP + 1;
const WM_HIDE: u32 = WM_APP + 2;

/// Rectangle d'un écran en pixels physiques : (x, y, largeur, hauteur).
type Screen = (i32, i32, i32, i32);

/// Pixel BGRA prémultiplié à `distance` pixels du bord de l'écran.
fn border_pixel(distance: i32) -> u32 {
    if distance >= FADE_PX {
        return 0;
    }
    let alpha = if distance < 2 {
        ALPHA_MAX
    } else {
        let t = (FADE_PX - distance) as f64 / (FADE_PX - 2) as f64;
        ALPHA_MAX * t * t
    }
    .round() as u32;
    (alpha << 24) | (R * alpha / 255) << 16 | (G * alpha / 255) << 8 | (B * alpha / 255)
}

/// Les quatre bandes d'un écran, en coordonnées locales : (x, y, largeur, hauteur).
/// Quatre bandes fines plutôt qu'une fenêtre plein écran : ~1 Mo par écran au lieu de ~30.
fn strips(w: i32, h: i32) -> [(i32, i32, i32, i32); 4] {
    [
        (0, 0, w, FADE_PX),
        (0, h - FADE_PX, w, FADE_PX),
        (0, FADE_PX, FADE_PX, h - 2 * FADE_PX),
        (w - FADE_PX, FADE_PX, FADE_PX, h - 2 * FADE_PX),
    ]
}

pub struct Overlay {
    thread_id: Arc<AtomicU32>,
}

impl Overlay {
    pub fn spawn() -> Self {
        let thread_id = Arc::new(AtomicU32::new(0));
        let slot = thread_id.clone();
        let _ = std::thread::Builder::new().name("overlay".into()).spawn(move || unsafe { run(slot) });
        Self { thread_id }
    }

    pub fn show(&self) {
        self.post(WM_SHOW);
    }

    pub fn hide(&self) {
        self.post(WM_HIDE);
    }

    fn post(&self, msg: u32) {
        let tid = self.thread_id.load(Ordering::Relaxed);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

fn screens() -> Vec<Screen> {
    super::capture::list_outputs()
        .unwrap_or_default()
        .iter()
        .filter(|o| o.attached)
        .map(|o| (o.left, o.top, o.width as i32, o.height as i32))
        .collect()
}

/// Crée une bande, la peint et vérifie son exclusion des captures. `None` si
/// une étape échoue : rien n'est alors affiché.
unsafe fn create_strip(hinst: HINSTANCE, screen: Screen, strip: (i32, i32, i32, i32)) -> Option<HWND> {
    unsafe {
        let (sx, sy, sw, sh) = screen;
        let (x, y, w, h) = strip;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("AlbertBotOverlay"),
            w!(""),
            WS_POPUP,
            sx + x,
            sy + y,
            w,
            h,
            None,
            None,
            Some(hinst),
            None,
        )
        .ok()?;
        let mut affinity = 0u32;
        let excluded = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok()
            && GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok()
            && affinity == WDA_EXCLUDEFROMCAPTURE.0;
        if !excluded {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // négatif : première ligne en haut
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let painted = CreateDIBSection(Some(screen_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok().map(|bitmap| {
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (w * h) as usize);
            for (i, px) in pixels.iter_mut().enumerate() {
                let (mx, my) = (x + i as i32 % w, y + i as i32 / w);
                *px = border_pixel(mx.min(my).min(sw - 1 - mx).min(sh - 1 - my));
            }
            let old = SelectObject(mem_dc, HGDIOBJ(bitmap.0));
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let ok = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                Some(&POINT { x: sx + x, y: sy + y }),
                Some(&SIZE { cx: w, cy: h }),
                Some(mem_dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok();
            SelectObject(mem_dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            ok
        });
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        if painted != Some(true) {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        Some(hwnd)
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

unsafe fn run(slot: Arc<AtomicU32>) {
    unsafe {
        let hinst = HINSTANCE(GetModuleHandleW(None).unwrap_or_default().0);
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            lpszClassName: w!("AlbertBotOverlay"),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return;
        }
        let mut msg = MSG::default();
        // Crée la file de messages du thread avant de publier son identifiant.
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        slot.store(GetCurrentThreadId(), Ordering::Relaxed);

        let mut built_for: Vec<Screen> = Vec::new();
        let mut windows: Vec<HWND> = Vec::new();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            match msg.message {
                WM_SHOW => {
                    // Écrans changés depuis la dernière fois : on reconstruit.
                    let now = screens();
                    if now != built_for {
                        windows.drain(..).for_each(|h| drop(DestroyWindow(h)));
                        let built: Option<Vec<HWND>> = now
                            .iter()
                            .flat_map(|&s| strips(s.2, s.3).into_iter().map(move |strip| (s, strip)))
                            .map(|(s, strip)| create_strip(hinst, s, strip))
                            .collect();
                        match built {
                            Some(all) => windows = all,
                            None => crate::note!("[overlay] bordure non affichée : exclusion des captures impossible"),
                        }
                        built_for = now;
                    }
                    for &h in &windows {
                        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    }
                }
                WM_HIDE => {
                    for &h in &windows {
                        let _ = ShowWindow(h, SW_HIDE);
                    }
                }
                _ => {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_is_opaque_at_the_edge_and_fades_to_nothing() {
        assert_eq!(border_pixel(0) >> 24, 240);
        assert_eq!(border_pixel(1) >> 24, 240);
        assert!(border_pixel(12) >> 24 < 120);
        assert_eq!(border_pixel(24), 0);
        // Prémultiplié : aucune composante ne dépasse l'alpha.
        let p = border_pixel(5);
        assert!((p >> 16 & 0xff) <= p >> 24);
    }

    #[test]
    fn strips_cover_the_frame_without_overlap() {
        let area: i32 = strips(1920, 1080).iter().map(|s| s.2 * s.3).sum();
        assert_eq!(area, 1920 * 1080 - (1920 - 48) * (1080 - 48));
    }
}
