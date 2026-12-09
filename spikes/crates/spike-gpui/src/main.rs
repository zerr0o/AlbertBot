//! AlbertBot — SPIKE GPUI 0.2.2 (Windows x64).
//!
//! Valide, pour la HUD d'AlbertBot :
//!  1. fenêtre gpui topmost semi-transparente 420x140, position configurable (défaut haut-droite, dans la zone de travail) ;
//!  2. styles HWND via la crate `windows` : WS_EX_NOACTIVATE, WS_EX_TRANSPARENT (click-through),
//!     SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE), topmost conservé ;
//!  3. pont gpui <-> tokio : tokio -> UI (statuts) et UI -> tokio (clic bouton / heartbeat timer) ;
//!  4. icône de zone de notification (Shell_NotifyIconW) avec menu minimal « Quitter » ;
//!  5. build release mesuré (voir REPORT.md).
//!
//! Modes :
//!  - défaut          : HUD complet (click-through ON, conforme à la spec AlbertBot) ;
//!  - --interactive   : WS_EX_TRANSPARENT retiré pour tester les clics réels UI -> tokio.
//!
//! Variables d'environnement :
//!  - SPIKE_HUD_CORNER   : tr (défaut) | br | bl | tl — coin de l'écran pour la HUD ;
//!  - SPIKE_HUD_NO_AFFINITY=1 : saute SetWindowDisplayAffinity (test A/B captures).

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gpui::{
    hsla, point, prelude::*, px, size, Bounds, App, Application, ClickEvent, Context, Entity,
    Render, SharedString, Timer, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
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
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::GetDpiForWindow;

// ---------------------------------------------------------------- messages

/// Messages destinés à la UI gpui (producteurs : tâche tokio, thread tray).
#[derive(Debug, Clone)]
enum AppMsg {
    Status {
        text: String,
        detail: String,
        accent: [f32; 3],
    },
    Quit,
}

/// Commandes de la UI gpui vers le monde tokio.
#[derive(Debug, Clone, Copy)]
enum UiCmd {
    /// Battement émis par un timer gpui (mode click-through : pas de clic possible).
    Heartbeat,
    /// Clic réel sur le bouton « Ping » (mode --interactive).
    Ping(u64),
}

// ------------------------------------------------------- styles HWND (Win32)

static HUD_HWND: AtomicIsize = AtomicIsize::new(0);

fn hwnd_from_window(window: &Window) -> Option<HWND> {
    let handle = <Window as HasWindowHandle>::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut std::ffi::c_void)),
        other => {
            eprintln!("[spike] window_handle inattendu : {other:?}");
            None
        }
    }
}

/// Applique WS_EX_TOPMOST | WS_EX_NOACTIVATE (+ WS_EX_TRANSPARENT si click-through)
/// et SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) sur le HWND gpui.
fn apply_styles(window: &Window, click_through: bool, no_affinity: bool, corner: &str) {
    let Some(hwnd) = hwnd_from_window(window) else {
        eprintln!("[spike] HWND introuvable — styles non appliqués");
        return;
    };
    HUD_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    unsafe {
        let ex_before = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let mut ex = ex_before as u32;
        ex |= WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0;
        if click_through {
            ex |= WS_EX_TRANSPARENT.0;
        }
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex as isize);
        let mid = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        println!(
            "[diag] après SetWindowLongPtrW : ex={mid:08X} TOPMOST={}",
            mid & WS_EX_TOPMOST.0 != 0
        );
        let swp = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        println!("[spike] SetWindowPos(HWND_TOPMOST) ok = {}", swp.is_ok());

        // Repositionnement dans la zone de travail du moniteur actuel (px physiques,
        // DPI du HWND) — la HUD ne doit jamais passer sous la barre des tâches
        // (retour utilisateur 08/12/2026 : popup apparue derrière la barre Windows).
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
                let rp = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                println!(
                    "[spike] HUD repositionnée coin='{}' : ({},{}) {w}x{h} phys | work=({},{})-({},{}) | DPI={} ok={}",
                    corner, x, y, work.left, work.top, work.right, work.bottom, dpi, rp.is_ok()
                );
            }
        }
        // Workaround gpui 0.2.2 : la fenêtre PopUp est créée sans WS_VISIBLE et gpui la
        // « montre » via SetWindowPlacement avec le showCmd courant (SW_HIDE) -> reste cachée.
        let was_visible = IsWindowVisible(hwnd).as_bool();
        let show_ok = ShowWindow(hwnd, SW_SHOW).as_bool();
        let now_visible = IsWindowVisible(hwnd).as_bool();
        println!(
            "[spike] ShowWindow(SW_SHOW) forcé : ok={} visible avant={} après={}",
            show_ok, was_visible, now_visible
        );
        let post = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        println!(
            "[diag] après SetWindowPos : ex={post:08X} TOPMOST={}",
            post & WS_EX_TOPMOST.0 != 0
        );
        let affinity = if no_affinity {
            println!("[spike] SPIKE_HUD_NO_AFFINITY=1 : SetWindowDisplayAffinity sauté");
            Ok(())
        } else {
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)
        };
        let ex_after = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        println!(
            "[spike] HWND {:?} ex-style {:08X} -> {:08X} | TOPMOST={} NOACTIVATE={} CLICK_THROUGH={} | display_affinity(exclu capture)={}",
            hwnd,
            ex_before as u32,
            ex_after,
            ex_after & WS_EX_TOPMOST.0 != 0,
            ex_after & WS_EX_NOACTIVATE.0 != 0,
            ex_after & WS_EX_TRANSPARENT.0 != 0,
            affinity.is_ok(),
        );
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok() {
            println!(
                "[spike] GetWindowRect : left={} top={} right={} bottom={} => {}x{} px physiques",
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                rect.right - rect.left,
                rect.bottom - rect.top,
            );
        }
    }
}

/// Ré-applique WS_EX_TOPMOST si le bit a été perdu (gpui/Windows peuvent le retirer
/// de façon non déterministe — garde nécessaire pour AlbertBot). Renvoie true si ré-appliqué.
static TOPMOST_REAPPLIES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
                println!(
                    "[spike] TOPMOST perdu -> reappliqué (ok={}, #{n})",
                    r.is_ok()
                );
            }
            true
        } else {
            false
        }
    }
}

/// Revérifie le topmost ~1,5 s après la création (gpui pourrait reposer la Z-order)
/// et vérifie que la HUD ne vole jamais le focus.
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
                        println!("[spike] TOPMOST perdu après 1.5 s -> reappliqué");
                    } else {
                        println!("[spike] vérif +1.5 s : TOPMOST conservé (ex={ex:08X})");
                    }
                    let fg = GetForegroundWindow();
                    println!(
                        "[spike] focus : hwnd HUD={:?} foreground={:?} -> focus non volé = {}",
                        hwnd,
                        fg,
                        fg != hwnd,
                    );
                }
            });
        })
        .detach();
}

// ------------------------------------------------- pont gpui <-> tokio

/// Boucle de poll sur l'executor gpui : draine les AppMsg (tokio -> UI) toutes les
/// 80 ms, émet un heartbeat UiCmd (UI -> tokio) toutes les 3 s, quitte l'app sur Quit.
fn spawn_bridge(
    window: &mut Window,
    cx: &mut App,
    hud: Entity<Hud>,
    rx: Receiver<AppMsg>,
    ui_tx: tokio::sync::mpsc::UnboundedSender<UiCmd>,
) {
    window
        .spawn(cx, async move |cx| {
            let mut last_beat = Instant::now();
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

                if last_beat.elapsed() >= Duration::from_secs(3) {
                    last_beat = Instant::now();
                    ui_tx.send(UiCmd::Heartbeat);
                }

                if quit {
                    println!("[spike] AppMsg::Quit reçu (tray ou bouton) -> app.quit()");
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

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
) -> LRESULT {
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
                println!("[spike] tray : « Quitter » cliqué");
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
            // retire l'icône avant de mourir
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
            eprintln!("[spike] CreatePopupMenu a échoué");
            return;
        };
        if let Err(e) = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quitter")) {
            eprintln!("[spike] AppendMenuW a échoué : {e}");
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            // indispensable pour que le menu se referme au clic extérieur
            let _ = SetForegroundWindow(hwnd);
            TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, None, hwnd, None);
        }
        let _ = DestroyMenu(menu);
    }
}

/// Thread dédié avec sa propre boucle de messages : fenêtre message-only + Shell_NotifyIconW.
fn spawn_tray(app_tx: Sender<AppMsg>) {
    std::thread::Builder::new()
        .name("albert-tray".to_string())
        .spawn(move || unsafe {
            TRAY_TX.set(app_tx).ok();

            // HINSTANCE du module courant : GetModuleHandleExW(NULL) => module de l'exe.
            let mut hmodule = windows::Win32::Foundation::HMODULE::default();
            let hm_ok = GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                None::<&PCWSTR>,
                &mut hmodule,
            );
            if let Err(e) = hm_ok {
                eprintln!("[spike] GetModuleHandleExW a échoué : {e}");
            }
            let hinstance = windows::Win32::Foundation::HINSTANCE(hmodule.0);

            let class_name = w!("AlbertBotTrayWindowClass");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinstance,
                lpszClassName: class_name,
                ..Default::default()
            };
            let atom = RegisterClassW(&wc);
            if atom == 0 {
                eprintln!("[spike] RegisterClassW a échoué");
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
                    eprintln!("[spike] CreateWindowExW (tray) a échoué : {e}");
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
            nid.hIcon = icon.unwrap_or(windows::Win32::UI::WindowsAndMessaging::HICON(std::ptr::null_mut()));
            let tip = "AlbertBot — HUD spike (clic droit = menu)\0";
            let mut sz_tip = [0u16; 128];
            for (i, ch) in tip.encode_utf16().enumerate().take(128) {
                sz_tip[i] = ch;
            }
            nid.szTip = sz_tip;
            let added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
            println!("[spike] tray : icône ajoutée = {added} (hwnd message-only {hwnd:?})");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            println!("[spike] tray : boucle de messages terminée");
        })
        .expect("thread tray");
}

// ------------------------------------------------------------ vue HUD

static LAUNCH: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);

struct Hud {
    status: SharedString,
    detail: SharedString,
    accent: [f32; 3],
    updated_at: String,
    pings: u64,
    interactive: bool,
    app_tx: Sender<AppMsg>,
    ui_tx: tokio::sync::mpsc::UnboundedSender<UiCmd>,
}

impl Hud {
    fn new(
        app_tx: Sender<AppMsg>,
        ui_tx: tokio::sync::mpsc::UnboundedSender<UiCmd>,
        interactive: bool,
    ) -> Self {
        Self {
            status: "démarrage…".into(),
            detail: "HUD gpui — spike AlbertBot".into(),
            accent: [0.45, 0.5, 0.55],
            updated_at: "t+0.0s".into(),
            pings: 0,
            interactive,
            app_tx,
            ui_tx,
        }
    }

    fn apply(&mut self, msg: AppMsg) {
        match msg {
            AppMsg::Status { text, detail, accent } => {
                println!("[spike] UI <- tokio : statut « {text} » appliqué à la HUD");
                self.status = text.into();
                self.detail = detail.into();
                self.accent = accent;
                self.updated_at = format!("t+{:.1}s", LAUNCH.elapsed().as_secs_f32());
            }
            AppMsg::Quit => {}
        }
    }

    fn on_ping(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.pings += 1;
        let n = self.pings;
        self.ui_tx.send(UiCmd::Ping(n));
        self.status = format!("ping #{n} → tokio").into();
        self.detail = "clic UI -> canal tokio : envoyé".into();
        self.updated_at = format!("t+{:.1}s", LAUNCH.elapsed().as_secs_f32());
        cx.notify();
    }

    fn on_quit(&mut self, _: &ClickEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        let _ = self.app_tx.send(AppMsg::Quit);
    }
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let accent = hsla(self.accent[0], self.accent[1], self.accent[2], 1.0);
        let mode = if self.interactive {
            "interactif (WS_EX_TRANSPARENT retiré)"
        } else {
            "HUD click-through (spec)"
        };
        div()
            .size_full()
            .bg(hsla(0.0, 0.0, 0.07, 0.75))
            .border_1()
            .border_color(hsla(0.0, 0.0, 1.0, 0.15))
            .rounded_md()
            .flex()
            .flex_col()
            .justify_center()
            .px_4()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_xl()
                    .text_color(gpui::white())
                    .child(div().size(px(10.)).rounded_md().bg(accent))
                    .child(self.status.clone()),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(hsla(0.0, 0.0, 1.0, 0.6))
                    .child(self.detail.clone()),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(hsla(0.0, 0.0, 1.0, 0.4))
                    .child(format!("{mode} · maj {}", self.updated_at)),
            )
            .when(self.interactive, |this| {
                this.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            div()
                                .id("btn-ping")
                                .px_3()
                                .bg(hsla(0.0, 0.0, 1.0, 0.12))
                                .border_1()
                                .border_color(hsla(0.0, 0.0, 1.0, 0.2))
                                .rounded_md()
                                .cursor_pointer()
                                .text_sm()
                                .text_color(gpui::white())
                                .active(|el| el.opacity(0.7))
                                .on_click(cx.listener(Self::on_ping))
                                .child("Ping → tokio"),
                        )
                        .child(
                            div()
                                .id("btn-quit")
                                .px_3()
                                .bg(hsla(0.0, 0.0, 1.0, 0.12))
                                .border_1()
                                .border_color(hsla(0.0, 0.0, 1.0, 0.2))
                                .rounded_md()
                                .cursor_pointer()
                                .text_sm()
                                .text_color(gpui::white())
                                .active(|el| el.opacity(0.7))
                                .on_click(cx.listener(Self::on_quit))
                                .child("Quitter"),
                        ),
                )
            })
    }
}

// ------------------------------------------------------------------- main

fn main() -> anyhow::Result<()> {
    println!("[spike] AlbertBot — spike gpui 0.2.2 (Windows x64)");
    let interactive = std::env::args().any(|a| a == "--interactive");
    let corner = std::env::var("SPIKE_HUD_CORNER").unwrap_or_else(|_| "tr".to_string());
    let no_affinity = std::env::var("SPIKE_HUD_NO_AFFINITY").ok().as_deref() == Some("1");
    let click_through = !interactive;
    println!(
        "[spike] mode = {} | corner = {corner} | no_affinity = {no_affinity}",
        if interactive { "--interactive" } else { "défaut (click-through)" }
    );

    // Canaux : tokio/tray -> UI (std mpsc, pollé par gpui) ; UI -> tokio (tokio mpsc).
    let (app_tx, app_rx) = std::sync::mpsc::channel::<AppMsg>();
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel::<UiCmd>();

    // ---- runtime tokio à côté de l'app gpui ----
    let app_tx_for_tray = app_tx.clone();
    let app_tx_for_tokio = app_tx.clone();
    let rt = tokio::runtime::Runtime::new()?;
    rt.spawn(async move {
        let app_tx = app_tx_for_tokio;
        println!("[tokio] orchestrateur démarré");
        let states: [(&str, &str, [f32; 3]); 4] = [
            ("idle", "en veille — micro ouvert", [0.45, 0.50, 0.55]),
            ("écoute", "PTT enfoncé — capture audio", [0.20, 0.80, 0.40]),
            ("réflexion", "STT → LLM (basalt) en cours", [0.95, 0.75, 0.20]),
            ("parole", "TTS en cours de lecture", [0.30, 0.60, 0.95]),
        ];
        let mut i = 0usize;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(1500)) => {
                    let (label, detail, accent) = states[i % states.len()];
                    i += 1;
                    let _ = app_tx.send(AppMsg::Status {
                        text: label.to_string(),
                        detail: detail.to_string(),
                        accent,
                    });
                }
                cmd = ui_rx.recv() => {
                    match cmd {
                        Some(UiCmd::Heartbeat) => {
                            println!("[tokio] ← heartbeat de la UI (timer gpui, toutes les 3 s)");
                        }
                        Some(UiCmd::Ping(n)) => {
                            println!("[tokio] ← ping #{n} reçu de la UI (clic bouton)");
                            let _ = app_tx.send(AppMsg::Status {
                                text: format!("ping #{n} reçu ✓"),
                                detail: "UI → tokio : message arrivé".to_string(),
                                accent: [0.20, 0.80, 0.40],
                            });
                        }
                        None => break,
                    }
                }
            }
        }
        println!("[tokio] orchestrateur terminé");
    });

    // ---- tray ----
    spawn_tray(app_tx_for_tray);

    // ---- app gpui ----
    let hud_w = px(420.0);
    let hud_h = px(140.0);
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
                let hud = cx.new(|_| Hud::new(app_tx.clone(), ui_tx.clone(), interactive));
                // styles HWND dès la création de la fenêtre
                apply_styles(window, click_through, no_affinity, corner.as_str());
                spawn_bridge(window, cx, hud.clone(), app_rx, ui_tx.clone());
                spawn_verify(window, cx);
                hud
            },
        )
        .expect("ouverture de la fenêtre HUD");
        println!("[spike] fenêtre HUD ouverte");
    });

    // gpui est terminé : on éteint le tray proprement.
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
    println!("[spike] app gpui terminée, au revoir");
    Ok(())
}
