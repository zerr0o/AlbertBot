//! HUD : petite fenêtre d'état toujours au-dessus, qui laisse passer les clics,
//! ne prend jamais le focus et n'apparaît pas dans les captures d'écran. Elle
//! s'efface quand la souris approche. Icône de zone de notification : réglages, quitter.
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::OnceLock;
use std::time::Duration;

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
    NOTIFYICONDATAW, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP,
    NIIF_LARGE_ICON, NIIF_NOSOUND, NIIF_RESPECT_QUIET_TIME, NIIF_USER, NOTIFY_ICON_INFOTIP_FLAGS,
    QUERY_USER_NOTIFICATION_STATE, QUNS_ACCEPTS_NOTIFICATIONS, SHQueryUserNotificationState,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
use windows::Win32::UI::HiDpi::GetDpiForWindow;

// ---------------------------------------------------------------- messages

/// État affiché par le HUD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Boot,
    Ready,
    Listening,
    /// Dictée : la parole est tapée au clavier.
    Dictation,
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
            State::Dictation => "dictée",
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
            State::Listening | State::Dictation => theme::GREEN,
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
    /// Les réglages ont changé : replacer le HUD (coin, écran).
    Place,
    OpenSettings,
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

    /// Replace le HUD selon les réglages courants (coin, écran).
    pub fn place(&self) {
        let _ = self.tx.send(AppMsg::Place);
    }

    pub fn open_settings(&self) {
        let _ = self.tx.send(AppMsg::OpenSettings);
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
            crate::note!("[hud] window_handle inattendu : {other:?}");
            None
        }
    }
}

/// Un écran : zone de travail (hors barre des tâches) en pixels physiques.
#[derive(Clone, Debug)]
pub struct Monitor {
    pub work: RECT,
    pub primary: bool,
}

/// Écrans dans l'ordre de Windows. Sert au HUD et à la liste des réglages.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(mon: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> windows::core::BOOL {
        let list = unsafe { &mut *(out.0 as *mut Vec<Monitor>) };
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if unsafe { GetMonitorInfoW(mon, &mut mi) }.as_bool() {
            list.push(Monitor { work: mi.rcWork, primary: mi.dwFlags & 1 != 0 });
        }
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

/// Place le HUD dans le coin et sur l'écran des réglages (`hud.monitor` : 0 =
/// écran principal, sinon numéro d'écran à partir de 1).
fn place(hwnd: HWND) {
    let cfg = crate::config::get();
    let all = monitors();
    let chosen = match cfg.hud.monitor {
        0 => all.iter().find(|m| m.primary),
        n => all.get(n as usize - 1),
    };
    let Some(work) = chosen.or(all.first()).map(|m| m.work) else { return };
    unsafe {
        let mut rect = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rect);
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        let m = (24.0 * GetDpiForWindow(hwnd).max(96) as f64 / 96.0) as i32;
        let (x, y) = match cfg.hud.corner.as_str() {
            "tl" => (work.left + m, work.top + m),
            "bl" => (work.left + m, work.bottom - h - m),
            "br" => (work.right - w - m, work.bottom - h - m),
            _ => (work.right - w - m, work.top + m),
        };
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
    }
}

/// Opacité du HUD selon la distance du curseur : il s'efface quand la souris
/// approche, pour ne pas cacher ce qu'elle vise (le HUD laisse passer les clics).
fn opacity_for_distance(px: f64) -> f32 {
    const NEAR: f64 = 30.0;
    const FAR: f64 = 180.0;
    (((px - NEAR) / (FAR - NEAR)).clamp(0.0, 1.0) * 0.92 + 0.08) as f32
}

/// Distance du curseur au rectangle du HUD, en pixels physiques (0 = dessus).
fn cursor_distance() -> Option<f64> {
    let raw = HUD_HWND.load(Ordering::Relaxed);
    if raw == 0 {
        return None;
    }
    let (mut r, mut p) = (RECT::default(), POINT::default());
    unsafe {
        GetWindowRect(HWND(raw as *mut std::ffi::c_void), &mut r).ok()?;
        GetCursorPos(&mut p).ok()?;
    }
    let dx = (r.left - p.x).max(p.x - r.right).max(0) as f64;
    let dy = (r.top - p.y).max(p.y - r.bottom).max(0) as f64;
    Some(dx.hypot(dy))
}

/// Applique WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT et
/// SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) sur le HWND gpui, puis
/// repositionne dans la zone de travail du moniteur (px physiques, DPI du HWND).
fn apply_styles(window: &Window) {
    let Some(hwnd) = hwnd_from_window(window) else {
        crate::note!("[hud] HWND introuvable — styles non appliqués");
        return;
    };
    HUD_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 | WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0;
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

        place(hwnd);
        // gpui 0.2.2 crée cette fenêtre sans la montrer. SW_SHOWNOACTIVATE et
        // non SW_SHOW : le HUD ne doit jamais prendre le premier plan.
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        // Le HUD n'apparaît pas dans les captures que le modèle regarde.
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
    }
}

/// Boucle du HUD (33 ms) : applique les messages, suit le curseur pour le
/// fondu, garde la fenêtre au-dessus des autres, quitte sur `Quit`.
/// Le rang est vérifié au changement de premier plan et toutes les 700 ms :
/// si une fenêtre d'un autre processus passe devant le HUD, ou si Windows lui
/// retire WS_EX_TOPMOST, il est remonté sans activation.
fn spawn_bridge(window: &mut Window, cx: &mut App, hud: Entity<Hud>, rx: Receiver<AppMsg>) {
    window
        .spawn(cx, async move |cx| {
            let mut guard = crate::desktop::overlay::TopmostGuard::new();
            loop {
                Timer::after(Duration::from_millis(33)).await;
                let raw = HUD_HWND.load(Ordering::Relaxed);
                if raw != 0 {
                    guard.poll(&[HWND(raw as *mut std::ffi::c_void)]);
                }
                let opacity = cursor_distance().map_or(1.0, opacity_for_distance);
                // Compteur atomique (0 si masqué ou vide) : redessin seulement au changement.
                let unread = crate::inbox::visible_count();
                let msgs: Vec<AppMsg> = rx.try_iter().collect();
                let quit = msgs.iter().any(|m| matches!(m, AppMsg::Quit));
                let _ = cx.update(|_window, app| {
                    for m in msgs {
                        match m {
                            AppMsg::Place => {
                                let raw = HUD_HWND.load(Ordering::Relaxed);
                                if raw != 0 {
                                    place(HWND(raw as *mut std::ffi::c_void));
                                }
                            }
                            AppMsg::OpenSettings => crate::settings::open(app),
                            AppMsg::Status { state, detail } => hud.update(app, |h, cx| {
                                h.state = state;
                                h.detail = detail.into();
                                cx.notify();
                            }),
                            AppMsg::Quit => {}
                        }
                    }
                    hud.update(app, |h, cx| {
                        let mut dirty = false;
                        if (h.opacity - opacity).abs() > 0.01 {
                            h.opacity = opacity;
                            dirty = true;
                        }
                        if h.unread != unread {
                            h.unread = unread;
                            dirty = true;
                        }
                        if dirty {
                            cx.notify();
                        }
                    });
                    if quit {
                        app.quit();
                    }
                });
                if quit {
                    break;
                }
            }
        })
        .detach();
}

// ------------------------------------------------------ tray (zone de notif)

const WM_TRAYICON: u32 = WM_APP + 1;
const ID_QUIT: usize = 101;
const ID_SETTINGS: usize = 102;
const ID_REFRESH: usize = 103;

static TRAY_TX: OnceLock<Sender<AppMsg>> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Icône déjà chargée pour la zone de notification, réutilisée par `notify_count`.
static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);
/// Icône réellement inscrite auprès du shell (dernier NIM_ADD réussi).
static TRAY_ADDED: AtomicBool = AtomicBool::new(false);
/// Message « TaskbarCreated » : la barre des tâches (re)démarre, l'icône est perdue.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
const TRAY_UID: u32 = 1;
const TRAY_TIP: &str = "AlbertBot · clic : réglages · clic droit : menu";

/// Données de base de l'icône : taille, fenêtre propriétaire et identifiant.
fn tray_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    // SAFETY : NOTIFYICONDATAW est une structure C pure (entiers, tableaux, handles) ; zéro est valide.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_UID;
    nid
}

/// Données NIM_ADD : message de rappel, icône et infobulle.
fn add_data(hwnd: HWND, icon: HICON) -> NOTIFYICONDATAW {
    let mut nid = tray_nid(hwnd);
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = icon;
    fill_wide(&mut nid.szTip, TRAY_TIP);
    nid
}

/// Inscrit l'icône auprès du shell et mémorise le résultat. Appelé au
/// démarrage, sur « TaskbarCreated », ou une fois si NIM_MODIFY échoue.
fn add_icon(hwnd: HWND) -> bool {
    let icon = HICON(TRAY_ICON.load(Ordering::Relaxed) as *mut std::ffi::c_void);
    let nid = add_data(hwnd, icon);
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    if !ok {
        let err = unsafe { windows::Win32::Foundation::GetLastError() };
        crate::note!("[hud] Shell_NotifyIconW(NIM_ADD) refusé, code {}", err.0);
    }
    TRAY_ADDED.store(ok, Ordering::Relaxed);
    ok
}

unsafe extern "system" fn tray_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAYICON => {
                let event = (lp.0 as u32) & 0xFFFF;
                if event == WM_RBUTTONUP {
                    show_tray_menu(hwnd);
                } else if event == WM_LBUTTONUP {
                    if let Some(tx) = TRAY_TX.get() {
                        let _ = tx.send(AppMsg::OpenSettings);
                    }
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let msg = match wp.0 & 0xFFFF {
                    ID_QUIT => Some(AppMsg::Quit),
                    ID_SETTINGS => Some(AppMsg::OpenSettings),
                    ID_REFRESH => {
                        crate::orchestrator::refresh();
                        None
                    }
                    _ => None,
                };
                if let (Some(msg), Some(tx)) = (msg, TRAY_TX.get()) {
                    let _ = tx.send(msg);
                }
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                // Explorer a redémarré : l'ancienne icône n'existe plus.
                crate::note!("[hud] barre des tâches recréée : icône réinscrite");
                add_icon(hwnd);
                LRESULT(0)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                TRAY_ADDED.store(false, Ordering::Relaxed);
                let _ = Shell_NotifyIconW(NIM_DELETE, &tray_nid(hwnd));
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
            crate::note!("[hud] CreatePopupMenu a échoué");
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, w!("Réglages"));
        let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH, w!("Reconnecter les serveurs MCP"));
        if let Err(e) = AppendMenuW(menu, MF_STRING, ID_QUIT, w!("Quitter")) {
            crate::note!("[hud] AppendMenuW a échoué : {e}");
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

/// Thread dédié avec sa propre boucle de messages : fenêtre cachée + Shell_NotifyIconW.
/// La fenêtre est de premier niveau (jamais affichée, WS_EX_TOOLWINDOW) et non
/// message-only : seules les fenêtres de premier niveau reçoivent la diffusion
/// « TaskbarCreated » qui permet de réinscrire l'icône après un redémarrage
/// d'Explorer ou un lancement avant la barre des tâches.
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
                crate::note!("[hud] GetModuleHandleExW a échoué : {e}");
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
                crate::note!("[hud] RegisterClassW a échoué");
            }

            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
            let hwnd = match CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name,
                w!("AlbertBotTray"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    crate::note!("[hud] CreateWindowExW (tray) a échoué : {e}");
                    return;
                }
            };
            TRAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

            let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
            if taskbar_created != 0 {
                // Processus élevé : laisser passer la diffusion d'Explorer (UIPI).
                let _ = ChangeWindowMessageFilterEx(hwnd, taskbar_created, MSGFLT_ALLOW, None);
            }

            // Icône de l'exécutable (ressource n° 1), sinon l'icône générique de Windows.
            let icon = LoadImageW(Some(hinstance), PCWSTR(1 as _), IMAGE_ICON, 0, 0, LR_DEFAULTSIZE | LR_SHARED)
                .map(|h| HICON(h.0))
                .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                .unwrap_or(HICON(std::ptr::null_mut()));
            TRAY_ICON.store(icon.0 as isize, Ordering::Relaxed);
            // En cas d'échec (barre des tâches pas encore prête), « TaskbarCreated » réessaie.
            add_icon(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })
        .expect("thread tray");
}

// ------------------------------------------- notifications non lues (compteur)

/// Libellé du compteur, sans aucun titre ni texte de notification.
/// `None` pour 0 ; plafonné à « 99+ notifications » pour ne pas déborder.
pub fn unread_label(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("1 notification".to_string()),
        2..=99 => Some(format!("{count} notifications")),
        _ => Some("99+ notifications".to_string()),
    }
}

/// Copie `text` en UTF-16 terminé par 0 dans `dst`, tronqué si besoin.
fn fill_wide<const N: usize>(dst: &mut [u16; N], text: &str) {
    *dst = [0; N];
    for (slot, ch) in dst.iter_mut().zip(text.encode_utf16().take(N.saturating_sub(1))) {
        *slot = ch;
    }
}

/// Drapeaux de la bulle : toujours muette (NIIF_NOSOUND, le bip est joué
/// localement par Albert), icône de l'application en grand format (l'icône
/// chargée en LR_DEFAULTSIZE fait SM_CXICON) et respect du mode silencieux Windows.
fn info_flags() -> NOTIFY_ICON_INFOTIP_FLAGS {
    NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME | NIIF_NOSOUND
}

/// Données NIM_MODIFY de la bulle : compteur seul, titre fixe, aucun contenu.
fn balloon_data(hwnd: HWND, icon: HICON, label: &str) -> NOTIFYICONDATAW {
    let mut nid = tray_nid(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = info_flags();
    nid.hBalloonIcon = icon;
    fill_wide(&mut nid.szInfoTitle, "AlbertBot");
    fill_wide(&mut nid.szInfo, label);
    nid
}

/// Notifie le nombre de notifications non lues par l'icône de zone de
/// notification existante (bulle / toast Windows), STRICTEMENT SILENCIEUSE.
/// Contenu : compteur seul, jamais de titre de message ni de texte privé.
/// Aucune action au clic. Windows applique ses règles (Ne pas déranger,
/// Focus Assist, NIIF_RESPECT_QUIET_TIME). Si le shell refuse parce que
/// l'icône n'est plus inscrite, une seule réinscription puis un seul nouvel
/// essai. Renvoie `false` si rien n'a été accepté (compteur nul, icône
/// absente, refus du shell). Utilisable depuis tout thread.
pub fn notify_count(count: usize) -> bool {
    let Some(label) = unread_label(count) else { return false };
    let tray = TRAY_HWND.load(Ordering::Relaxed);
    if tray == 0 {
        return false;
    }
    let hwnd = HWND(tray as *mut std::ffi::c_void);
    let icon = HICON(TRAY_ICON.load(Ordering::Relaxed) as *mut std::ffi::c_void);
    let nid = balloon_data(hwnd, icon, &label);
    let send = || unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) }.as_bool();
    if send() {
        return true;
    }
    let err = unsafe { windows::Win32::Foundation::GetLastError() };
    crate::note!(
        "[hud] Shell_NotifyIconW(NIM_MODIFY) refusé, code {}, icône inscrite={}",
        err.0,
        TRAY_ADDED.load(Ordering::Relaxed)
    );
    // Cause identifiée seulement : icône absente côté shell (NIM_ADD raté ou
    // Explorer relancé sans diffusion reçue). Une réinscription, un essai.
    add_icon(hwnd) && send()
}

/// État de session WTS -> déverrouillée ? Seule une session active et
/// explicitement déverrouillée compte ; tout le reste (inconnu) donne `false`.
fn unlocked_from(connect_state: i32, session_flags: i32) -> bool {
    use windows::Win32::System::RemoteDesktop::{WTSActive, WTS_SESSIONSTATE_UNLOCK};
    connect_state == WTSActive.0 && session_flags == WTS_SESSIONSTATE_UNLOCK as i32
}

/// Session Windows courante active et déverrouillée (WTSQuerySessionInformationW,
/// WTSSessionInfoEx, lecture locale sans privilège). `false` si inconnu.
pub fn session_unlocked() -> bool {
    use windows::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
        WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
    };
    let mut buf = windows::core::PWSTR::null();
    let mut bytes = 0u32;
    unsafe {
        if WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buf,
            &mut bytes,
        )
        .is_err()
            || buf.is_null()
        {
            return false;
        }
        let ok = if (bytes as usize) >= std::mem::size_of::<WTSINFOEXW>() {
            let info = &*(buf.0 as *const WTSINFOEXW);
            if info.Level == 1 {
                let l1 = info.Data.WTSInfoExLevel1;
                unlocked_from(l1.SessionState.0, l1.SessionFlags)
            } else {
                false
            }
        } else {
            false
        };
        WTSFreeMemory(buf.0 as *mut std::ffi::c_void);
        ok
    }
}

/// État Windows -> son permis ? Seul QUNS_ACCEPTS_NOTIFICATIONS l'autorise.
fn sound_from_state(state: QUERY_USER_NOTIFICATION_STATE) -> bool {
    state == QUNS_ACCEPTS_NOTIFICATIONS
}

/// Son permis par Windows (SHQueryUserNotificationState). Plein écran,
/// présentation, jeu D3D, heures calmes ou erreur : `false` (silence).
pub fn sound_allowed() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(sound_from_state)
}

// ------------------------------------------------------------ vue HUD

struct Hud {
    state: State,
    detail: SharedString,
    opacity: f32,
    /// Notifications non lues visibles (compteur seul, jamais de contenu).
    unread: usize,
}

impl Render for Hud {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Surface, ligne et textes : jetons sombres de Prime Agent Studio.
        div()
            .size_full()
            .opacity(self.opacity)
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
                    .child(div().flex_none().size(px(8.)).rounded_full().bg(gpui::rgb(self.state.color())))
                    .child(div().flex_1().min_w(px(0.)).truncate().child(self.state.label()))
                    .children(unread_label(self.unread).map(|label| {
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_size(px(12.))
                            .text_color(gpui::rgb(theme::ACCENT))
                            .child(label)
                    })),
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
pub fn run(app_rx: Receiver<AppMsg>, voice: std::sync::Arc<crate::voice::Voice>) {
    // Receiver non-Clone : transmis au callback open_window via Arc<Mutex<Option<..>>>.
    let app_rx = std::sync::Arc::new(std::sync::Mutex::new(Some(app_rx)));
    let hud_w = px(420.0);
    let hud_h = px(96.0);

    Application::new().run(move |cx: &mut App| {
        crate::settings::init(cx, voice.clone());
        // Position provisoire : `place` met le HUD au bon coin du bon écran.
        let bounds = Bounds { origin: point(px(0.), px(0.)), size: size(hud_w, hud_h) };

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
                let hud = cx.new(|_| Hud {
                    state: State::Boot,
                    detail: "chargement".into(),
                    opacity: 1.0,
                    unread: crate::inbox::visible_count(),
                });
                apply_styles(window);
                let rx = app_rx
                    .lock()
                    .expect("app_rx mutex")
                    .take()
                    .expect("app_rx déjà pris");
                spawn_bridge(window, cx, hud.clone(), rx);
                hud
            },
        )
        .expect("ouverture de la fenêtre HUD");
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
    }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unread_label_french_plural_and_cap() {
        assert_eq!(unread_label(0), None);
        assert_eq!(unread_label(1).as_deref(), Some("1 notification"));
        assert_eq!(unread_label(3).as_deref(), Some("3 notifications"));
        assert_eq!(unread_label(99).as_deref(), Some("99 notifications"));
        assert_eq!(unread_label(100).as_deref(), Some("99+ notifications"));
        assert_eq!(unread_label(usize::MAX).as_deref(), Some("99+ notifications"));
        // Libellé court : tient à côté de l'état sans déborder.
        assert!(unread_label(usize::MAX).unwrap().chars().count() <= 17);
    }

    #[test]
    fn fill_wide_truncates_and_terminates() {
        let mut buf = [7u16; 4];
        fill_wide(&mut buf, "abcdef");
        assert_eq!(buf, [b'a' as u16, b'b' as u16, b'c' as u16, 0]);
        fill_wide(&mut buf, "é");
        assert_eq!(buf, [0xe9, 0, 0, 0]);
    }

    #[test]
    fn info_flags_always_silent_and_quiet_time() {
        let f = info_flags().0;
        for flag in [NIIF_NOSOUND, NIIF_USER, NIIF_RESPECT_QUIET_TIME, NIIF_LARGE_ICON] {
            assert_eq!(f & flag.0, flag.0);
        }
    }

    fn wide(buf: &[u16]) -> String {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    #[test]
    fn balloon_data_is_silent_counter_only_modify() {
        let nid = balloon_data(HWND(std::ptr::null_mut()), HICON(std::ptr::null_mut()), "3 notifications");
        assert_eq!(nid.cbSize as usize, std::mem::size_of::<NOTIFYICONDATAW>());
        assert_eq!(nid.uID, TRAY_UID);
        // NIF_INFO seul : ne touche ni l'icône, ni l'infobulle, ni le rappel.
        assert_eq!(nid.uFlags, NIF_INFO);
        assert_eq!(nid.dwInfoFlags.0 & NIIF_NOSOUND.0, NIIF_NOSOUND.0);
        assert_eq!(wide(&nid.szInfoTitle), "AlbertBot");
        assert_eq!(wide(&nid.szInfo), "3 notifications");
        assert_eq!(nid.szTip[0], 0);
    }

    #[test]
    fn add_data_registers_callback_icon_and_tip() {
        let nid = add_data(HWND(std::ptr::null_mut()), HICON(std::ptr::null_mut()));
        assert_eq!(nid.cbSize as usize, std::mem::size_of::<NOTIFYICONDATAW>());
        assert_eq!(nid.uID, TRAY_UID);
        assert_eq!(nid.uFlags, NIF_MESSAGE | NIF_ICON | NIF_TIP);
        assert_eq!(nid.uCallbackMessage, WM_TRAYICON);
        assert_eq!(wide(&nid.szTip), TRAY_TIP);
        // Pas de bulle à l'inscription.
        assert_eq!(nid.szInfo[0], 0);
        assert_eq!(nid.dwInfoFlags.0, 0);
    }

    #[test]
    fn session_unlocked_only_when_active_and_unlocked() {
        use windows::Win32::System::RemoteDesktop::{
            WTSActive, WTSDisconnected, WTS_SESSIONSTATE_LOCK, WTS_SESSIONSTATE_UNKNOWN,
            WTS_SESSIONSTATE_UNLOCK,
        };
        assert!(unlocked_from(WTSActive.0, WTS_SESSIONSTATE_UNLOCK as i32));
        assert!(!unlocked_from(WTSActive.0, WTS_SESSIONSTATE_LOCK as i32));
        assert!(!unlocked_from(WTSActive.0, WTS_SESSIONSTATE_UNKNOWN as i32));
        assert!(!unlocked_from(WTSDisconnected.0, WTS_SESSIONSTATE_UNLOCK as i32));
    }

    #[test]
    fn sound_only_when_windows_accepts_notifications() {
        use windows::Win32::UI::Shell::{QUNS_APP, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_QUIET_TIME};
        assert!(sound_from_state(QUNS_ACCEPTS_NOTIFICATIONS));
        for s in [QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_QUIET_TIME, QUNS_APP, QUERY_USER_NOTIFICATION_STATE(0)] {
            assert!(!sound_from_state(s));
        }
    }
}
