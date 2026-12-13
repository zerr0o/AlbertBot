//! Fenêtres Win32 : énumération, foreground, géométrie, validation attendue,
//! focus (séquence AttachThreadInput reprise de Prime Agent Studio).
use anyhow::{Context, Result};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
    GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindowVisible, SetForegroundWindow,
    ShowWindowAsync, SW_RESTORE,
};

use super::frames::Rect;

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: i64,
    pub title: String,
    pub rect: Rect,
    pub visible: bool,
    pub minimized: bool,
}

fn rect_of(hwnd: HWND) -> Rect {
    let mut r: RECT = unsafe { std::mem::zeroed() };
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
        Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    } else {
        Rect::default()
    }
}

pub fn foreground_hwnd() -> Option<i64> {
    let h = unsafe { GetForegroundWindow() };
    if h.is_invalid() {
        None
    } else {
        Some(h.0 as i64)
    }
}

/// Fenêtre et zone cliente figées à l’appui. Aucun titre ni texte à ce stade.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct Focus {
    pub hwnd: i64,
    pub pid: u32,
    pub client: Rect,
}

impl Focus {
    pub fn current() -> Option<Self> {
        use ::windows::Win32::Foundation::{POINT, RECT};
        use ::windows::Win32::Graphics::Gdi::ClientToScreen;
        use ::windows::Win32::UI::WindowsAndMessaging::GetClientRect;
        let hwnd = foreground_hwnd()?;
        let h = HWND(hwnd as *mut _);
        let (mut pid, mut pos, mut r) = (0, POINT::default(), RECT::default());
        unsafe {
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == 0 || pid == std::process::id() || !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() { return None; }
            GetClientRect(h, &mut r).ok()?;
            ClientToScreen(h, &mut pos).ok().ok()?;
        }
        let client = Rect { x: pos.x, y: pos.y, w: r.right, h: r.bottom };
        (client.w > 0 && client.h > 0).then_some(Self { hwnd, pid, client })
    }
}

pub fn window_rect(hwnd: i64) -> Option<Rect> {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let r = rect_of(h);
    if r.w <= 0 || r.h <= 0 {
        None
    } else {
        Some(r)
    }
}

pub fn is_minimized(hwnd: i64) -> bool {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    unsafe { IsIconic(h) }.as_bool()
}

pub fn title_of(hwnd: i64) -> String {
    let h = HWND(hwnd as *mut core::ffi::c_void);
    let len = unsafe { GetWindowTextLengthW(h) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let n = unsafe { GetWindowTextW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n as usize])
}

/// Énumère les fenêtres visibles avec titre (plafond de sécurité 500).
pub fn list_windows() -> Result<Vec<WindowInfo>> {
    let mut out: Vec<WindowInfo> = Vec::new();
    unsafe {
        extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let list = unsafe { &mut *(lparam.0 as *mut Vec<WindowInfo>) };
            if list.len() >= 500 {
                return BOOL(0); // arrête l'énumération
            }
            if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
                return BOOL(1);
            }
            let len = unsafe { GetWindowTextLengthW(hwnd) };
            if len <= 0 {
                return BOOL(1);
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
            let title = String::from_utf16_lossy(&buf[..n as usize]);
            if title.trim().is_empty() {
                return BOOL(1);
            }
            let mut r: RECT = unsafe { std::mem::zeroed() };
            let rect = if unsafe { GetWindowRect(hwnd, &mut r) }.is_ok() {
                Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
            } else {
                Rect::default()
            };
            list.push(WindowInfo {
                hwnd: hwnd.0 as i64,
                title,
                rect,
                visible: true,
                minimized: unsafe { IsIconic(hwnd) }.as_bool(),
            });
            BOOL(1)
        }
        EnumWindows(Some(enum_proc), LPARAM(&mut out as *mut Vec<WindowInfo> as isize))
            .context("EnumWindows")?;
    }
    Ok(out)
}

/// Validation `expectedFrame` (tolérances de la référence : ± 2 px géométrie fenêtre).
/// Err(code) : STALE_FRAME (géométrie changée), WINDOW_MINIMIZED, FOCUS_CHANGED.
pub fn validate_expected(
    window_id: Option<i64>,
    frame_window_rect: Option<Rect>,
    captured_foreground: Option<i64>,
    require_foreground: bool,
) -> Result<(), &'static str> {
    if let Some(wid) = window_id {
        if is_minimized(wid) {
            return Err("WINDOW_MINIMIZED");
        }
        let cur = window_rect(wid).ok_or("STALE_FRAME")?;
        let fw = frame_window_rect.ok_or("STALE_FRAME")?;
        if cur.x.abs_diff(fw.x) > 2 || cur.y.abs_diff(fw.y) > 2
            || cur.w.abs_diff(fw.w) > 2 || cur.h.abs_diff(fw.h) > 2 {
            return Err("STALE_FRAME");
        }
    }
    if require_foreground {
        // Clavier : le premier plan doit être CELUI DE LA CAPTURE (référence :
        // foregroundWindowId exact). Bug corrigé 09/12/2026 : on comparait à
        // window_id (None en capture plein écran → FOCUS_CHANGED systématique,
        // boucle observe/act infinie). Plein écran : on compare quand même le
        // foreground capturé — l'utilisateur peut avoir changé de fenêtre entre
        // observe et act. Capture de fenêtre : le foreground doit aussi être la cible.
        let current = foreground_hwnd();
        if current != captured_foreground {
            return Err("FOCUS_CHANGED");
        }
        if let Some(wid) = window_id {
            if current != Some(wid) {
                return Err("FOCUS_CHANGED");
            }
        }
    }
    Ok(())
}

/// Focus d'une fenêtre, séquence reprise de Prime Agent Studio :
/// AttachThreadInput (current↔foreground + current↔cible), détaché sur tous les
/// chemins ; minimized restauré (ShowWindowAsync(9) + polling 10×50 ms) ;
/// 4 tentatives × 150 ms de settle ; échec -> FOCUS_REFUSED + diagnostic
/// (cible vs premier plan). Jamais d'elevation bypass.
pub fn focus_window(hwnd_raw: i64, stop: &dyn Fn() -> bool) -> Result<(), String> {
    if stop() { return Err("STOPPED".into()); }
    let target = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        if IsIconic(target).as_bool() {
            let _ = ShowWindowAsync(target, SW_RESTORE);
            for _ in 0..10 {
                if stop() { return Err("STOPPED".into()); }
                if !IsIconic(target).as_bool() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        let my_tid = GetCurrentThreadId();
        for attempt in 0..4u32 {
            if stop() { return Err("STOPPED".into()); }
            let fg = GetForegroundWindow();
            if fg == target {
                return Ok(());
            }
            let fg_tid = GetWindowThreadProcessId(fg, None);
            let tgt_tid = GetWindowThreadProcessId(target, None);
            let _ = AttachThreadInput(my_tid, fg_tid, true);
            let _ = AttachThreadInput(my_tid, tgt_tid, true);
            let _ = SetForegroundWindow(target);
            let _ = BringWindowToTop(target);
            let _ = AttachThreadInput(my_tid, fg_tid, false);
            let _ = AttachThreadInput(my_tid, tgt_tid, false);
            if attempt < 3 {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
        if !stop() && GetForegroundWindow() == target { return Ok(()); }
        Err(format!(
            "FOCUS_REFUSED : cible {hwnd_raw} != premier plan {}",
            GetForegroundWindow().0 as i64
        ))
    }
}

/// Première fenêtre visible dont le titre contient `needle` (insensible à la casse).
pub fn find_by_title(needle: &str) -> Option<WindowInfo> {
    let n = needle.to_lowercase();
    list_windows()
        .unwrap_or_default()
        .into_iter()
        .find(|w| w.visible && w.title.to_lowercase().contains(&n))
}
