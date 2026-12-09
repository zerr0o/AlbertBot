//! HUD gpui d'AlbertBot — portage du spike gpui (Phase 0, verdict GO) :
//! fenêtre topmost semi-transparente 420x140, click-through, NOACTIVATE,
//! WDA_EXCLUDEFROMCAPTURE, repositionnée dans la zone de travail (coin tr par défaut),
//! garde topmost périodique, tray « Quitter », pont std-mpsc vers la UI (poll 80 ms).
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::theme;
use gpui::{
    point, prelude::*, px, size, Bounds, App, Application, Context, Entity, Render,
    SharedString, Timer, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, div,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::UI::Shell::{
    NOTIFYICONDATAW, NIM_ADD, NIM_DELETE, NIF_ICON, NIF_MESSAGE, NIF_TIP, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;

// ---------------------------------------------------------------- messages

/// État affiché par le HUD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Boot,
    Ready,
    Listening,
    Thinking,
    Tool,
    Speaking,
    /// L'agent attend un oui ou un non.
    Confirm,
    Error,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            State::Boot => "démarrage",
            State::Ready => "prêt",
            State::Listening => "écoute",
            State::Thinking => "réflexion",
            State::Tool => "outil",
            State::Speaking => "parole",
            State::Confirm => "confirmer : oui ou non",
            State::Error => "erreur",
        }
    }

    /// Couleur du point d'état : jetons de statut de Prime Agent Studio.
    fn color(self) -> u32 {
        match self {
            State::Boot | State::Ready => theme::MUTED,
            State::Listening => theme::GREEN,
            State::Thinking | State::Tool => theme::ACCENT,
            State::Speaking => theme::BLUE,
            State::Confirm => theme::AMBER,
            State::Error => theme::RED,
        }
    }
}

/// Messages destinés au HUD (producteurs : orchestrateur, agent, zone de notification).
#[derive(Debug, Clone)]
pub enum AppMsg {
    Status { state: State, detail: String },
    Quit,
}

/// Poignée d'envoi vers le HUD, clonable et utilisable depuis tout thread.
#[derive(Clone)]
pub struct Handle {
    tx: Sender<AppMsg>,
    last: std::sync::Arc<std::sync::Mutex<State>>,
}

impl Handle {
    pub fn new(tx: Sender<AppMsg>) -> Self {
        Self { tx, last: std::sync::Arc::new(std::sync::Mutex::new(State::Boot)) }
    }

    pub fn status(&self, state: State, detail: &str) {
        *self.last.lock().expect("hud") = state;
        let _ = self.tx.send(AppMsg::Status { state, detail: detail.chars().take(160).collect() });
    }

    /// Dernier état envoyé.
    pub fn state(&self) -> State {
        *self.last.lock().expect("hud")
    }
}

// ------------------------------------------------------- styles HWND (Win32)

static HUD_HWND: AtomicIsize = AtomicIsize::new(0);

fn hwnd_from_window(window: &Window) -> Option<HWND> {
    let handle = <Window as HasWindowHandle>::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut std::ffi::c_void)),
        other => {
            eprintln!("[hud] window_handle inattendu : {other:?}");
            None
        }
    }
}

/// Applique WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT et
/// SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) sur le HWND gpui, puis
/// repositionne dans la zone de travail du moniteur (px physiques, DPI du HWND).
fn apply_styles(window: &Window, no_affinity: bool, corner: &str) {
    let Some(hwnd) = hwnd_from_window(window) else {
        eprintln!("[hud] HWND introuvable — styles non appliqués");
        return;
    };
    HUD_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    unsafe {
        let ex_before = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let mut ex = ex_before as u32;
        ex |= WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );

        // Repositionnement dans la zone de travail du moniteur actuel.
        {
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                rcMonitor: RECT::default(),
                rcWork: RECT::default(),
                dwFlags: 0,
            };
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            let w = rect.right - rect.left;
            let h = rect.bottom - rect.top;
            if !mon.is_invalid() && GetMonitorInfoW(mon, &mut mi).as_bool() {
                let dpi = GetDpiForWindow(hwnd).max(96);
                let scale = dpi as f64 / 96.0;
                let m = (24.0 * scale) as i32; // marge 24 px logiques
                let work = mi.rcWork;
                let (x, y) = match corner {
                    "tl" => (work.left + m, work.top + m),
                    "bl" => (work.left + m, work.bottom - h - m),
                    "br" => (work.right - w - m, work.bottom - h - m),
                    _ => (work.right - w - m, work.top + m), // "tr" par défaut
                };
                let rp =
                    SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                println!(
                    "[hud] repositionnée coin='{corner}' : ({x},{y}) {w}x{h} phys | DPI={dpi} ok={}",
                    rp.is_ok()
                );
            }
        }
        // Workaround gpui 0.2.2 : la fenêtre PopUp est créée sans WS_VISIBLE.
        // SW_SHOWNOACTIVATE (pas SW_SHOW) : montre la HUD SANS qu'elle devienne
        // la fenêtre au premier plan — sinon « focus non volé = false » au boot
        // (mesuré 08/12/2026, run albertbot).
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let affinity = if no_affinity {
            println!("[hud] ALBERTBOT_HUD_NO_AFFINITY=1 : display affinity sauté");
            Ok(())
        } else {
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
        };
        let ex_after = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        println!(
            "[hud] HWND ex-style {:08X} -> {:08X} | TOPMOST={} CLICK_THROUGH={} | EXCLUDEFROMCAPTURE={}",
            ex_before as u32,
            ex_after,
            ex_after & WS_EX_TOPMOST.0 != 0,
            ex_after & WS_EX_TRANSPARENT.0 != 0,
            affinity.is_ok(),
        );
    }
}

/// Ré-applique WS_EX_TOPMOST si le bit a été perdu (non déterministe sur cette machine
/// — garde du spike Phase 0). Renvoie true si ré-appliqué.
static TOPMOST_REAPPLIES: AtomicU64 = AtomicU64::new(0);

fn ensure_topmost() -> bool {
    let raw = HUD_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return false;
    }
    let hwnd = HWND(raw as *mut std::ffi::c_void);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if ex & WS_EX_TOPMOST.0 == 0 {
            let r = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let n = TOPMOST_REAPPLIES.fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 5 || n % 100 == 0 {
                println!("[hud] TOPMOST perdu -> reappliqué (ok={}, #{n})", r.is_ok());
            }
            true
        } else {
            false
        }
    }
}

fn spawn_verify(window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            Timer::after(Duration::from_millis(1500)).await;
            let _ = cx.update(|_window, _app| {
                let raw = HUD_HWND.load(Ordering::Relaxed);
                if raw == 0 {
                    return;
                }
                let hwnd = HWND(raw as *mut std::ffi::c_void);
                unsafe {
                    let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
                    if ex & WS_EX_TOPMOST.0 == 0 {
                        ensure_topmost();
                        println!("[hud] TOPMOST perdu après 1.5 s -> reappliqué");
                    } else {
                        println!("[hud] vérif +1.5 s : TOPMOST conservé (ex={ex:08X})");
                    }
                    let fg = GetForegroundWindow();
                    println!(
                        "[hud] focus non volé = {}",
                        fg != hwnd
                    );
                }
            });
        })
        .detach();
}

/// Poll 80 ms : draine les AppMsg vers la HUD, garde topmost (700 ms), quitte sur Quit.
fn spawn_bridge(window: &mut Window, cx: &mut App, hud: Entity<Hud>, rx: Receiver<AppMsg>) {
    window
        .spawn(cx, async move |cx| {
            let mut last_topmost_guard = Instant::now();
            loop {
                Timer::after(Duration::from_millis(80)).await;

                if last_topmost_guard.elapsed() >= Duration::from_millis(700) {
                    last_topmost_guard = Instant::now();
                    ensure_topmost();
                }

                let mut quit = false;
                let mut msgs: Vec<AppMsg> = Vec::new();
                while let Ok(m) = rx.try_recv() {
                    if matches!(m, AppMsg::Quit) {
                        quit = true;
                    }
                    msgs.push(m);
                }
                for m in msgs {
                    let hud = hud.clone();
                    let _ = cx.update(move |_window, app| {
                        hud.update(app, |h, cx| {
                            h.apply(m.clone());
                            cx.notify();
                        });
                    });
                }

                if quit {
                    println!("[hud] AppMsg::Quit reçu -> app.quit()");
                    let _ = cx.update(|_window, app| app.quit());
                    break;
                }
            }
        })
        .detach();
}

// ------------------------------------------------------ tray (zone de notif)

const WM_TRAYICON: u32 = WM_APP + 1;
const ID_QUIT: usize = 101;

static TRAY_TX: OnceLock<Sender<AppMsg>> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn tray_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAYICON => {
                let event = (lp.0 as u32) & 0xFFFF;
                if event == WM_RBUTTONUP {
                    show_tray_menu(hwnd);
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                if (wp.0 as u32 & 0xFFFF) == ID_QUIT as u32 {
                    println!("[hud] tray : « Quitter » cliqué");
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(AppMsg::Quit);
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = 1;
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            eprintln!("[hud] CreatePopupMenu a échoué");
            return;
        };
        if let Err(e) = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quitter")) {
            eprintln!("[hud] AppendMenuW a échoué : {e}");
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            // indispensable pour que le menu se referme au clic extérieur
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
        }
        let _ = DestroyMenu(menu);
    }
}

/// Thread dédié avec sa propre boucle de messages : fenêtre message-only + Shell_NotifyIconW.
pub fn spawn_tray(app_tx: Sender<AppMsg>) {
    std::thread::Builder::new()
        .name("albert-tray".to_string())
        .spawn(move || unsafe {
            TRAY_TX.set(app_tx).ok();

            let mut hmodule = windows::Win32::Foundation::HMODULE::default();
            let hm_ok = GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                None::<&PCWSTR>,
                &mut hmodule,
            );
            if let Err(e) = hm_ok {
                eprintln!("[hud] GetModuleHandleExW a échoué : {e}");
            }
            let hinstance = windows::Win32::Foundation::HINSTANCE(hmodule.0);

            let class_name = w!("AlbertBotTrayWindowClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinstance,
                lpszClassName: class_name,
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 {
                eprintln!("[hud] RegisterClassW a échoué");
            }

            let hwnd = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("AlbertBotTray"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinstance),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("[hud] CreateWindowExW (tray) a échoué : {e}");
                    return;
                }
            };
            TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

            let icon = LoadIconW(None, IDI_APPLICATION).ok();
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = 1;
            nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
            nid.uCallbackMessage = WM_TRAYICON;
            nid.hIcon = icon
                .unwrap_or(windows::Win32::UI::WindowsAndMessaging::HICON(std::ptr::null_mut()));
            let tip = "AlbertBot — HUD (clic droit = menu)\0";
            let mut sz_tip = [0u16; 128];
            for (i, ch) in tip.encode_utf16().enumerate().take(128) {
                sz_tip[i] = ch;
            }
            nid.szTip = sz_tip;
            let added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            println!("[hud] tray : icône ajoutée = {added}");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            println!("[hud] tray : boucle de messages terminée");
        })
        .expect("thread tray");
}

// ------------------------------------------------------------ vue HUD

struct Hud {
    state: State,
    detail: SharedString,
}

impl Hud {
    fn apply(&mut self, msg: AppMsg) {
        if let AppMsg::Status { state, detail } = msg {
            self.state = state;
            self.detail = detail.into();
        }
    }
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Surface, ligne et textes : jetons sombres de Prime Agent Studio.
        div()
            .size_full()
            .bg(gpui::rgba(theme::SURFACE_RAISED << 8 | 0xf0))
            .border_1()
            .border_color(gpui::rgb(theme::LINE))
            .rounded(px(12.))
            .flex()
            .flex_col()
            .justify_center()
            .px(px(16.))
            .gap(px(6.))
            .font_family(theme::FONT_UI)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(14.))
                    .text_color(gpui::rgb(theme::TEXT))
                    .child(div().size(px(8.)).rounded_full().bg(gpui::rgb(self.state.color())))
                    .child(self.state.label()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(gpui::rgb(theme::MUTED))
                    .child(self.detail.clone()),
            )
    }
}

// ------------------------------------------------------------------- app

/// Bloque le thread appelant jusqu'à « Quitter » (tray). À appeler depuis main().
pub fn run(app_rx: Receiver<AppMsg>, corner: String, no_affinity: bool) {
    // Receiver non-Clone : transmis au callback open_window via Arc<Mutex<Option<..>>>.
    let app_rx = std::sync::Arc::new(std::sync::Mutex::new(Some(app_rx)));
    let hud_w = px(420.0);
    let hud_h = px(96.0);
    let margin = px(24.0);

    Application::new().run(move |cx: &mut App| {
        let (sw, sh) = cx
            .primary_display()
            .map(|d| (d.bounds().size.width, d.bounds().size.height))
            .unwrap_or((px(1920.0), px(1080.0)));
        let origin_x = match corner.as_str() {
            "tl" | "bl" => margin,
            _ => sw - hud_w - margin,
        };
        let origin_y = match corner.as_str() {
            "tl" | "tr" => margin,
            _ => sh - hud_h - margin,
        };
        let bounds = Bounds {
            origin: point(origin_x, origin_y),
            size: size(hud_w, hud_h),
        };

        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                window_background: WindowBackgroundAppearance::Transparent,
                focus: false,
                show: true,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            move |window, cx| {
                let hud = cx.new(|_| Hud { state: State::Boot, detail: "chargement".into() });
                apply_styles(window, no_affinity, corner.as_str());
                let rx = app_rx
                    .lock()
                    .expect("app_rx mutex")
                    .take()
                    .expect("app_rx déjà pris");
                spawn_bridge(window, cx, hud.clone(), rx);
                spawn_verify(window, cx);
                hud
            },
        )
        .expect("ouverture de la fenêtre HUD");
        println!("[hud] fenêtre ouverte");
    });

    // gpui terminé : éteindre le tray proprement.
    let tray = TRAY_HWND.load(Ordering::Relaxed);
    if tray != 0 {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(tray as *mut std::ffi::c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
    println!("[hud] app gpui terminée");
}
