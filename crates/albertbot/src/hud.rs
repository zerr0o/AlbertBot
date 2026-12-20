//! HUD : petite fenêtre d'état toujours au-dessus, qui laisse passer les clics,
//! ne prend jamais le focus et n'apparaît pas dans les captures d'écran. Elle
//! s'efface quand la souris approche. Icône de zone de notification : réglages, quitter.
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::i18n::tr;
use crate::theme;
use gpui::{
    point, prelude::*, px, size, Bounds, App, Application, Context, Entity, Render,
    SharedString, Timer, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, div,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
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
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMWA_NCRENDERING_POLICY};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors,
    GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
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
    fn resize_for(self, next: Self) -> Option<f32> {
        match (self == Self::Confirm, next == Self::Confirm) {
            (false, true) => Some(CONFIRM_HEIGHT),
            (true, false) => Some(HUD_HEIGHT),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            State::Boot => tr("démarrage", "starting"),
            State::Ready => tr("prêt", "ready"),
            State::Listening => tr("écoute", "listening"),
            State::Dictation => tr("dictée", "dictation"),
            State::Thinking => tr("réflexion", "thinking"),
            State::Tool => tr("outil", "tool"),
            State::Speaking => tr("parole", "speaking"),
            State::Confirm => tr("confirmer : oui ou non", "confirm: yes or no"),
            State::Error => tr("erreur", "error"),
        }
    }

    /// Les deux compteurs restent visibles, même pendant une confirmation.
    fn missions(self, running: usize) -> String {
        if self == Self::Confirm { return format!("M : {running}"); }
        match running {
            0 => tr("0 mission", "0 missions").to_string(),
            1 => "1 mission".to_string(),
            n => format!("{n} missions"),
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

/// Présentation indépendante de l’état audio. Une destination reste un panneau intégral.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Face { #[default] Panel, Standby, Strip }

/// Messages destinés au HUD (producteurs : orchestrateur, agent, zone de notification).
#[derive(Debug, Clone)]
pub enum AppMsg {
    Status { state: State, face: Face, detail: String, presented: Option<Arc<AtomicBool>> },
    /// Transcription provisoire de l’écoute affichée, jamais transmise au modèle.
    Live { text: String, presented: Option<Arc<AtomicBool>> },
    /// Les réglages ont changé : replacer le HUD (coin, écran).
    Place,
    OpenSettings,
    Quit,
}

pub(crate) const DETAIL_LIMIT: usize = 160;
const HUD_WIDTH: f32 = 420.;
const CONFIRM_HEIGHT: f32 = 196.;
const HUD_HEIGHT: f32 = 116.; // en-tête et quatre lignes de 17 px
/// Caractères gardés avant la mesure de la ligne provisoire.
const LIVE_LIMIT: usize = 96;

/// Fin de la transcription provisoire, sur une seule ligne : sans contrôle ni
/// marque de direction qui pourrait déplacer le libellé voisin, à partir d’un
/// début de mot si possible, jamais sur une marque combinante. « … » si coupée.
fn live_tail(text: &str) -> String {
    let format = |c: char| matches!(c as u32, 0x61c | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f | 0xfeff);
    let clean: String = text.chars().filter(|&c| !format(c)).collect();
    let clean = clean.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let Some((cut, _)) = clean.char_indices().rev().nth(LIVE_LIMIT - 1).filter(|&(i, _)| i > 0) else { return clean };
    let start = if clean[..cut].ends_with(' ') { cut } else { next_start(&clean, cut) };
    format!("…{}", &clean[start..])
}

/// Début lisible suivant `from` : après une espace, sinon après un caractère.
fn next_start(text: &str, from: usize) -> usize {
    let joins = |c: char| matches!(c as u32, 0x300..=0x36f | 0x1ab0..=0x1aff | 0x1dc0..=0x1dff | 0x20d0..=0x20ff
        | 0xfe00..=0xfe0f | 0xfe20..=0xfe2f | 0x1f3fb..=0x1f3ff | 0xe0000..=0xe01ef);
    let rest = &text[from..];
    let skip = match rest.find(' ') {
        Some(i) if i + 1 < rest.len() => i + 1,
        _ => rest.chars().next().map_or(0, char::len_utf8),
    };
    let rest = &rest[skip..];
    from + skip + rest.find(|c| !joins(c)).unwrap_or(rest.len())
}

/// Poignée d'envoi vers le HUD, clonable et utilisable depuis tout thread.
#[derive(Clone)]
pub struct Handle {
    tx: Sender<AppMsg>,
    last: Arc<std::sync::Mutex<Shown>>,
}

/// Dernier statut envoyé et son témoin de présentation éventuel.
struct Shown {
    state: State,
    presented: Option<Arc<AtomicBool>>,
}

impl Handle {
    pub fn new(tx: Sender<AppMsg>) -> Self {
        Self { tx, last: Arc::new(std::sync::Mutex::new(Shown { state: State::Boot, presented: None })) }
    }

    pub fn status(&self, state: State, detail: &str) {
        let mut chars = detail.chars();
        let mut text: String = chars.by_ref().take(DETAIL_LIMIT).collect();
        if chars.next().is_some() {
            text.pop();
            text.push('…');
        }
        let face = if matches!(state, State::Listening | State::Ready) && text.chars().count() <= 50 {
            Face::Strip
        } else { Face::Panel };
        self.send(state, face, text, None);
    }

    /// Question ou destination : texte intégral, accusé propre à cette présentation.
    pub(crate) fn present(&self, state: State, detail: &str) -> Arc<AtomicBool> {
        self.present_as(state, Face::Panel, detail)
    }

    pub(crate) fn listen(&self, face: Face, detail: &str) -> Arc<AtomicBool> {
        self.present_as(State::Listening, face, detail)
    }

    fn present_as(&self, state: State, face: Face, detail: &str) -> Arc<AtomicBool> {
        let presented = Arc::new(AtomicBool::new(false));
        self.send(state, face, detail.to_owned(), Some(presented.clone()));
        presented
    }

    fn send(&self, state: State, face: Face, detail: String, presented: Option<Arc<AtomicBool>>) {
        let mut last = self.last.lock().expect("hud");
        // Les retours de dictée et de parole peuvent arriver depuis un autre
        // thread. Seule la clôture de la question peut remplacer son libellé.
        if last.state == State::Confirm { return; }
        *last = Shown { state, presented: presented.clone() };
        let _ = self.tx.send(AppMsg::Status { state, face, detail, presented });
    }

    /// Texte provisoire sous l’écoute en cours. `shown` : témoin de l’invite
    /// mains libres, conservé tel quel ; `None` : écoute PTT sans
    /// témoin. Tout autre statut, même envoyé ensuite, efface ou ignore ce texte.
    pub(crate) fn live_text(&self, text: &str, shown: Option<&Arc<AtomicBool>>) {
        let last = self.last.lock().expect("hud");
        if last.state != State::Listening || !Hud::same(shown, last.presented.as_ref()) { return; }
        let _ = self.tx.send(AppMsg::Live { text: live_tail(text), presented: shown.cloned() });
    }

    pub(crate) fn dismiss_prompt(&self) {
        let mut last = self.last.lock().expect("hud");
        if last.state != State::Confirm { return; }
        *last = Shown { state: State::Thinking, presented: None };
        let _ = self.tx.send(AppMsg::Status { state: State::Thinking, face: Face::Panel, detail: String::new(), presented: None });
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
        self.last.lock().expect("hud").state
    }
}

// ------------------------------------------------------- styles HWND (Win32)

static HUD_HWND: AtomicIsize = AtomicIsize::new(0);

pub(crate) fn is_hud(id: isize) -> bool {
    id != 0 && id == HUD_HWND.load(Ordering::Acquire)
}
/// Langue changée : le HUD redessine ses libellés au prochain tour de boucle.
static HUD_RELABEL: AtomicBool = AtomicBool::new(false);

fn hwnd_from_window(window: &Window) -> Option<HWND> {
    let handle = <Window as HasWindowHandle>::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut std::ffi::c_void)),
        _ => {
            crate::note!(HudHandle);
            None
        }
    }
}

/// Un écran : zone de travail (hors barre des tâches) en pixels physiques.
#[derive(Clone, Debug)]
pub struct Monitor {
    pub screen: RECT,
    pub work: RECT,
    pub primary: bool,
    pub id: String,
}

/// Le chemin de l'interface moniteur identifie aussi deux écrans du même
/// modèle. Le nom GDI (DISPLAY1, DISPLAY2…) ne sert qu'à l'obtenir.
fn display_id(device: &[u16; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut entry = DISPLAY_DEVICEW { cb: std::mem::size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
    for i in 0.. {
        if !unsafe { EnumDisplayDevicesW(PCWSTR(device.as_ptr()), i, &mut entry, EDD_GET_DEVICE_INTERFACE_NAME) }.as_bool() { break; }
        if !entry.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) { continue; }
        let Some(end) = entry.DeviceID.iter().position(|&c| c == 0) else { continue };
        if end > 0 {
            let path = String::from_utf16_lossy(&entry.DeviceID[..end]).to_uppercase();
            return format!("{:x}", Sha256::digest(path.as_bytes()));
        }
    }
    String::new()
}

/// Écrans dans l'ordre de Windows. Sert au HUD et à la liste des réglages.
pub fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(mon: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> windows::core::BOOL {
        let list = unsafe { &mut *(out.0 as *mut Vec<Monitor>) };
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(mon, std::ptr::addr_of_mut!(info).cast()) }.as_bool() {
            let mi = info.monitorInfo;
            list.push(Monitor {
                screen: mi.rcMonitor, work: mi.rcWork, primary: mi.dwFlags & 1 != 0,
                id: display_id(&info.szDevice),
            });
        }
        true.into()
    }
    let mut list: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut list as *mut _ as isize));
    }
    list
}

impl crate::config::Hud {
    /// Ne jamais traiter l'ancien rang d'un écran débranché comme son identité.
    pub(crate) fn selected(&self, all: &[Monitor]) -> Option<usize> {
        if self.monitor == 0 { return Some(0); }
        if !self.monitor_id.is_empty() {
            return all.iter().position(|m| m.id == self.monitor_id).map(|i| i + 1);
        }
        let n = self.monitor as usize;
        (n <= all.len()).then_some(n)
    }

    pub(crate) fn select(&mut self, n: usize, id: &str) {
        self.monitor = n as u32;
        self.monitor_id = if n == 0 { String::new() } else { id.to_owned() };
    }

    /// À l’application des réglages, convertir un ancien choix par numéro.
    pub(crate) fn remember_display(&mut self, all: &[Monitor]) {
        if self.monitor_id.is_empty() && self.monitor != 0 {
            if let Some(m) = all.get(self.monitor as usize - 1) { self.monitor_id.clone_from(&m.id); }
        }
    }

    fn target<'a>(&self, all: &'a [Monitor]) -> Option<&'a Monitor> {
        self.selected(all).and_then(|n| n.checked_sub(1)).and_then(|i| all.get(i))
            .or_else(|| all.iter().find(|m| m.primary)).or_else(|| all.first())
    }
}

/// Place le HUD dans le coin choisi. Un repli ne modifie pas les réglages.
fn place(hwnd: HWND) -> bool {
    let cfg = crate::config::get();
    let all = monitors();
    let Some(work) = cfg.hud.target(&all).map(|m| m.work) else { return false };
    // WM_DPICHANGED peut modifier les dimensions dès le premier déplacement.
    // Recalculer une fois le coin et la marge à la nouvelle échelle.
    for _ in 0..2 {
        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() { return false; }
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            let dpi = GetDpiForWindow(hwnd).max(96);
            let m = (24.0 * dpi as f64 / 96.0) as i32;
            let (x, y) = match cfg.hud.corner.as_str() {
                "tl" => (work.left + m, work.top + m),
                "bl" => (work.left + m, work.bottom - h - m),
                "br" => (work.right - w - m, work.bottom - h - m),
                _ => (work.right - w - m, work.top + m),
            };
            if SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE).is_err() { return false; }
            if GetDpiForWindow(hwnd).max(96) == dpi { return true; }
        }
    }
    false
}

/// Opacité du HUD selon la distance du curseur : il s'efface quand la souris
/// approche, pour ne pas cacher ce qu'elle vise (le HUD laisse passer les clics).
fn opacity_for_distance(px: f64) -> f32 {
    const NEAR: f64 = 30.0;
    const FAR: f64 = 180.0;
    ((px - NEAR) / (FAR - NEAR)).clamp(0.0, 1.0) as f32
}

/// Distance logique à la surface peinte, sans la partie transparente de la fenêtre.
fn cursor_distance(hud: &Hud) -> Option<f64> {
    let raw = HUD_HWND.load(Ordering::Relaxed);
    if raw == 0 { return None; }
    let hwnd = HWND(raw as *mut std::ffi::c_void);
    let (mut r, mut p) = (RECT::default(), POINT::default());
    let scale = unsafe {
        GetWindowRect(hwnd, &mut r).ok()?;
        GetCursorPos(&mut p).ok()?;
        GetDpiForWindow(hwnd).max(96) as f64 / 96.
    };
    if hud.compact.face != Face::Panel {
        let (w, h) = hud.compact_size();
        let (w, h) = ((w as f64 * scale).round() as i32, (h as f64 * scale).round() as i32);
        if hud.compact.left { r.right = r.left + w; } else { r.left = r.right - w; }
        if hud.compact.bottom { r.top = r.bottom - h; } else { r.bottom = r.top + h; }
    }
    let dx = (r.left - p.x).max(p.x - r.right).max(0) as f64;
    let dy = (r.top - p.y).max(p.y - r.bottom).max(0) as f64;
    Some(dx.hypot(dy) / scale)
}

// TRANSPARENT seul influe sur la peinture. Pour le hit-test, y compris au-dessus
// d'un autre processus, Windows exige aussi LAYERED. Conserver les bits de GPUI
// (TOOLWINDOW, NOREDIRECTIONBITMAP avec DirectComposition). SetWindowPos gère le rang.
fn hud_ex_style(current: u32) -> u32 {
    current | WS_EX_NOACTIVATE.0 | WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0
}

fn hud_configured(before: u32, actual: u32, alpha: u8, flags: LAYERED_WINDOW_ATTRIBUTES_FLAGS, affinity: u32) -> bool {
    let required = hud_ex_style(before) | WS_EX_TOPMOST.0;
    actual & required == required && flags == LWA_ALPHA && alpha == 255 && affinity == WDA_EXCLUDEFROMCAPTURE.0
}

const HUD_POSITION: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(SWP_NOACTIVATE.0 | SWP_NOMOVE.0);

fn configure_hud(hwnd: HWND) -> windows::core::Result<bool> {
    unsafe {
        let before = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, hud_ex_style(before) as isize);
        // Alpha global neutre : GPUI conserve le fondu, les questions restent opaques.
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
        // Le cadre Windows peut projeter une ombre même quand GPUI n’affiche plus rien.
        let policy = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY,
            &policy as *const _ as _, std::mem::size_of_val(&policy) as u32);
        SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, HUD_POSITION | SWP_NOSIZE | SWP_FRAMECHANGED)?;
        SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)?;
        let (mut alpha, mut flags, mut affinity) = (0, LAYERED_WINDOW_ATTRIBUTES_FLAGS::default(), 0);
        GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags))?;
        GetWindowDisplayAffinity(hwnd, &mut affinity)?;
        let actual = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        Ok(hud_configured(before, actual, alpha, flags, affinity))
    }
}

// Les essais rapides couvrent les démarrages ordinaires. Un écran ou un pilote
// tardif ne doit jamais exiger de rouvrir les réglages pour sortir de l’échec.
#[derive(Default)]
struct HudRetry {
    failures: usize,
    next: Option<Instant>,
}

impl HudRetry {
    fn due(&self, now: Instant, reposition: bool) -> bool {
        reposition || self.next.is_none_or(|at| now >= at)
    }

    /// Vrai une seule fois par panne, au passage en reprise lente.
    fn failed(&mut self, now: Instant) -> bool {
        let delays = [250, 750, 1500, 3000];
        let ms = delays.get(self.failures).copied().unwrap_or(15_000);
        self.next = Some(now + Duration::from_millis(ms));
        self.failures = self.failures.saturating_add(1);
        self.failures == delays.len() + 1
    }
}

// Le fondu est interne à GPUI. Une fenêtre qui recouvre le bandeau relève de
// TopmostGuard, pas d’une panne : ne jamais relancer sur !visible() seul.
fn on_screen(hwnd: HWND) -> bool {
    use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
    unsafe {
        IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool()
            && !MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_invalid()
    }
}

fn show_hud(hwnd: HWND, height: f32) -> Result<(), crate::latency::Note> {
    use crate::latency::Note;
    if !matches!(configure_hud(hwnd), Ok(true)) { return Err(Note::HudStyle); }
    if !resize_hud(hwnd, height) { return Err(Note::HudSize); }
    if !place(hwnd) { return Err(Note::HudPlace); }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if !on_screen(hwnd) {
            let _ = ShowWindow(hwnd, SW_HIDE);
            return Err(Note::HudShow);
        }
    }
    HUD_HWND.store(hwnd.0 as isize, Ordering::Release);
    Ok(())
}

fn warn_hud() {
    crate::note!(HudPassive);
    tray_notice(tr(
        "Bandeau indisponible. Nouvel essai automatique toutes les 15 secondes. Confirmations refusées en attendant.",
        "Overlay unavailable. Retrying automatically every 15 seconds. Approvals are denied until it returns.",
    ));
}

pub(crate) fn visible() -> bool {
    let raw = HUD_HWND.load(Ordering::Acquire);
    let hwnd = HWND(raw as *mut std::ffi::c_void);
    raw != 0 && on_screen(hwnd) && crate::desktop::overlay::unobscured(hwnd)
}

fn client_size(height: f32, dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.;
    ((HUD_WIDTH * scale).round() as i32, (height * scale).round() as i32)
}

// Le resize de GPUI 0.2.2 appelle SetWindowPos avec SWP_NOMOVE seul, ce qui
// peut activer le HUD. Redimensionner sans activation, hors de l'emprunt GPUI
// (WM_SIZE est synchrone). Le PopUp ne porte pas de barre de titre.
fn resize_hud(hwnd: HWND, height: f32) -> bool {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi == 0 { return false; }
        let (width, height) = client_size(height, dpi);
        let (mut outer, mut client) = (RECT::default(), RECT::default());
        if GetWindowRect(hwnd, &mut outer).is_err() || GetClientRect(hwnd, &mut client).is_err() { return false; }
        let w = width + outer.right - outer.left - client.right;
        let h = height + outer.bottom - outer.top - client.bottom;
        // Même un appel réussi ne suffit pas si Windows a imposé une autre taille.
        SetWindowPos(hwnd, None, 0, 0, w, h, HUD_POSITION | SWP_NOZORDER).is_ok()
            && GetClientRect(hwnd, &mut client).is_ok() && (client.right, client.bottom) == (width, height)
    }
}

/// Boucle du HUD (33 ms) : applique les messages, suit le curseur pour le
/// fondu, garde la fenêtre au-dessus des autres, quitte sur `Quit`.
/// Le rang est vérifié au changement de premier plan et toutes les 700 ms :
/// si une fenêtre d'un autre processus passe devant le HUD, ou si Windows lui
/// retire WS_EX_TOPMOST, il est remonté sans activation.
// Le pont existe même si l’agent attend encore un fournisseur. Appliquer le
// diagnostic après les messages du lot : ni un ancien statut ni un changement
// de langue ne peuvent masquer la panne ou réafficher une question.
fn pin_audio_fault(h: &mut Hud, faults: &crate::audio::StreamFaults, resize: &mut Option<f32>) -> bool {
    let Some(detail) = faults.message() else { return false };
    if h.state == State::Error && h.detail.as_ref() == detail { return false; }
    if let Some(flag) = h.presented.take() { flag.store(false, Ordering::Release); }
    h.live = SharedString::default();
    *resize = h.state.resize_for(State::Error).or(*resize);
    h.state = State::Error;
    h.compact.show(Face::Panel);
    h.detail = detail.into();
    true
}

fn spawn_bridge(cx: &mut App, hud: Entity<Hud>, rx: Receiver<AppMsg>, faults: crate::audio::StreamFaults) {
    cx
        .spawn(async move |cx| {
            let mut window = None;
            let mut next_check = Instant::now();
            let mut retry = HudRetry::default();
            let mut guard = crate::desktop::overlay::TopmostGuard::new();
            let mut height = HUD_HEIGHT;
            loop {
                Timer::after(Duration::from_millis(33)).await;
                let raw = HUD_HWND.load(Ordering::Relaxed);
                if raw != 0 {
                    guard.poll(&[HWND(raw as *mut std::ffi::c_void)]);
                }
                // Compteur atomique (0 si masqué ou vide) : redessin seulement au changement.
                let unread = crate::inbox::visible_count();
                let msgs: Vec<AppMsg> = rx.try_iter().collect();
                let quit = msgs.iter().any(|m| matches!(m, AppMsg::Quit));
                let mut resize = None;
                let mut reposition = false;
                let updated = cx.update(|app| {
                    for m in msgs {
                        match m {
                            AppMsg::Place => reposition = true,
                            AppMsg::OpenSettings => crate::settings::open(app),
                            AppMsg::Status { state, face, detail, presented } => hud.update(app, |h, cx| {
                                // Le dernier passage en/hors confirmation fixe la taille du lot.
                                resize = h.state.resize_for(state).or(resize);
                                h.state = state;
                                h.compact.show(face);
                                h.detail = detail.into();
                                h.presented = presented;
                                h.live = SharedString::default();
                                h.retry_prompt = false;
                                cx.notify();
                            }),
                            // Le pont revérifie : un statut du même lot l’emporte.
                            AppMsg::Live { text, presented } => hud.update(app, |h, cx| {
                                if h.live_text(text, presented.as_ref()) { cx.notify(); }
                            }),
                            AppMsg::Quit => {}
                        }
                    }
                    hud.update(app, |h, cx| {
                        let mut dirty = pin_audio_fault(h, &faults, &mut resize);
                        dirty |= h.tick(crate::subagents::running());
                    let waiting = crate::subagents::waiting();
                    if h.waiting != waiting { h.waiting = waiting; dirty = true; }
                        if h.unread != unread {
                            h.unread = unread;
                            dirty = true;
                        }
                        if reposition || (raw == 0 && retry.due(Instant::now(), false)) {
                            h.compact.corner(&crate::config::get().hud.corner);
                            dirty = true;
                        }
                        dirty |= h.compact.advance();
                        let opacity = cursor_distance(h).map_or(1., opacity_for_distance);
                        if h.opacity != opacity {
                            h.opacity = opacity;
                            dirty = true;
                        }
                        if HUD_RELABEL.swap(false, Ordering::Relaxed) {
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
                if quit || updated.is_err() { break; }
                if let Some(size) = resize { height = size; }
                let now = Instant::now();
                let result = if raw == 0 {
                    if !retry.due(now, reposition) { continue; }
                    if window.is_none() { window = open_hud(cx, &hud); }
                    // Ne manipuler la fenêtre native qu’en dehors de la mise à jour GPUI.
                    let hwnd = window.and_then(|win| match win.update(cx, |_, w, _| hwnd_from_window(w)) {
                        Ok(handle) => handle,
                        Err(_) => { window = None; None }
                    });
                    hwnd.ok_or(crate::latency::Note::HudHwnd).and_then(|hwnd| show_hud(hwnd, height))
                } else {
                    let hwnd = HWND(raw as *mut std::ffi::c_void);
                    if now >= next_check || reposition || resize.is_some() {
                        next_check = now + Duration::from_secs(2);
                        if !on_screen(hwnd) { Err(crate::latency::Note::HudShow) }
                        else if resize.is_some() && !resize_hud(hwnd, height) { Err(crate::latency::Note::HudSize) }
                        else if (resize.is_some() || reposition) && !place(hwnd) { Err(crate::latency::Note::HudPlace) }
                        else { continue; }
                    } else { continue; }
                };
                if let Err(reason) = result {
                    // Invalider les accords avant de masquer la fenêtre. Une reprise
                    // ne doit jamais pouvoir acquitter une ancienne question.
                    HUD_HWND.store(0, Ordering::Release);
                    if raw != 0 { unsafe { let _ = ShowWindow(HWND(raw as *mut _), SW_HIDE); } }
                    let _ = cx.update(|app| hud.update(app, |h, _| {
                        if h.state == State::Confirm {
                            if let Some(flag) = h.presented.take() { flag.store(false, Ordering::Release); }
                        }
                    }));
                    crate::latency::note(reason);
                    if retry.failed(Instant::now()) { warn_hud(); }
                } else if let Some(win) = window {
                    retry = HudRetry::default();
                    next_check = now + Duration::from_secs(2);
                    guard.wake();
                    let _ = win.update(cx, |_, window, cx| {
                        cx.notify();
                        cx.on_next_frame(window, |_, _, _| {
                            if visible() { crate::note!(HudShown); } else { crate::note!(HudCovered); }
                        });
                    });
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
/// Langue changée : l'infobulle est réécrite sur le thread du tray.
const WM_TRAYLANG: u32 = WM_APP + 2;

static DISPLAYS_CHANGED: AtomicBool = AtomicBool::new(false);

pub(crate) fn displays_changed() -> bool {
    DISPLAYS_CHANGED.swap(false, Ordering::AcqRel)
}

static TRAY_TX: OnceLock<Sender<AppMsg>> = OnceLock::new();
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Icône déjà chargée pour la zone de notification, réutilisée par `notify_count`.
static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);
/// Icône réellement inscrite auprès du shell (dernier NIM_ADD réussi).
static TRAY_ADDED: AtomicBool = AtomicBool::new(false);
/// Message « TaskbarCreated » : la barre des tâches (re)démarre, l'icône est perdue.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
const TRAY_UID: u32 = 1;
fn tray_tip() -> &'static str {
    tr("AlbertBot · clic : réglages · clic droit : menu", "AlbertBot · click: settings · right-click: menu")
}

/// Applique la langue courante au HUD et à l'infobulle du tray, sans recréer
/// l'icône. Utilisable depuis tout thread ; le shell est appelé par le thread du tray.
pub(crate) fn refresh_language() {
    HUD_RELABEL.store(true, Ordering::Relaxed);
    let tray = TRAY_HWND.load(Ordering::Relaxed);
    if tray != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(tray as *mut std::ffi::c_void)), WM_TRAYLANG, WPARAM(0), LPARAM(0));
        }
    }
}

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
    fill_wide(&mut nid.szTip, tray_tip());
    nid
}

/// Inscrit l'icône auprès du shell et mémorise le résultat. Appelé au
/// démarrage, sur « TaskbarCreated », ou une fois si NIM_MODIFY échoue.
fn add_icon(hwnd: HWND) -> bool {
    let icon = HICON(TRAY_ICON.load(Ordering::Relaxed) as *mut std::ffi::c_void);
    let nid = add_data(hwnd, icon);
    let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool();
    if !ok {
        crate::note!(TrayAdd);
    }
    TRAY_ADDED.store(ok, Ordering::Relaxed);
    ok
}

unsafe extern "system" fn tray_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_DISPLAYCHANGE => {
                DISPLAYS_CHANGED.store(true, Ordering::Release);
                if let Some(tx) = TRAY_TX.get() { let _ = tx.send(AppMsg::Place); }
                LRESULT(0)
            }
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
            WM_TRAYLANG => {
                if TRAY_ADDED.load(Ordering::Relaxed) {
                    let mut nid = tray_nid(hwnd);
                    nid.uFlags = NIF_TIP;
                    fill_wide(&mut nid.szTip, tray_tip());
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.load(Ordering::Relaxed) => {
                // Explorer a redémarré : l'ancienne icône n'existe plus.
                crate::note!(TrayRecreated);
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
            crate::note!(TrayMenu);
            return;
        };
        let item = |fr, en| HSTRING::from(tr(fr, en));
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS, &item("Réglages", "Settings"));
        let _ = AppendMenuW(menu, MF_STRING, ID_REFRESH, &item("Reconnecter les serveurs MCP", "Reconnect MCP servers"));
        if AppendMenuW(menu, MF_STRING, ID_QUIT, &item("Quitter", "Quit")).is_err() {
            crate::note!(TrayMenuItem);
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
            if hm_ok.is_err() {
                crate::note!(TrayModule);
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
                crate::note!(TrayClass);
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
                Err(_) => {
                    crate::note!(TrayWindow);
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
    tray_notice(&label)
}

fn tray_notice(label: &str) -> bool {
    let tray = TRAY_HWND.load(Ordering::Relaxed);
    if tray == 0 {
        return false;
    }
    let hwnd = HWND(tray as *mut std::ffi::c_void);
    let icon = HICON(TRAY_ICON.load(Ordering::Relaxed) as *mut std::ffi::c_void);
    let nid = balloon_data(hwnd, icon, label);
    let send = || unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) }.as_bool();
    if send() {
        return true;
    }
    crate::note!(TrayBalloon);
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
    presented: Option<Arc<AtomicBool>>,
    /// Transcription provisoire (`live_tail`), vide hors écoute.
    live: SharedString,
    /// Première trame occultée : attendre le retour de visibilité avant de redessiner.
    retry_prompt: bool,
    opacity: f32,
    compact: Compact,
    /// Notifications non lues visibles (compteur seul, jamais de contenu).
    unread: usize,
    running: usize,
    waiting: usize,
}

// Surface peinte dans la fenêtre transparente : une seule géométrie pour le dessin et la souris.
#[derive(Default)]
struct Compact {
    face: Face,
    left: bool,
    bottom: bool,
    fold: u8,
}

impl Compact {
    fn show(&mut self, face: Face) {
        if self.face != face {
            self.fold = if face == Face::Standby { 5 } else { 0 };
            self.face = face;
        }
    }

    fn corner(&mut self, corner: &str) {
        self.left = matches!(corner, "tl" | "bl");
        self.bottom = matches!(corner, "bl" | "br");
    }

    // Cinq passages du pont (~165 ms), sans minuteur ni redessin en veille stable.
    fn advance(&mut self) -> bool {
        if self.fold == 0 { return false; }
        self.fold -= 1;
        true
    }
}

impl Hud {
    fn has_activity(&self) -> bool { self.running != 0 || self.unread != 0 || self.waiting != 0 }

    fn counters(&self, short: bool) -> String {
        let mut label = if short { format!("M : {} | N : {}", self.running, self.unread) }
            else { format!("{} | {}", self.state.missions(self.running), self.notifications()) };
        if self.waiting > 0 {
            let unit = if self.waiting == 1 { "question" } else { "questions" };
            if short { label.push_str(&format!(" | Q : {}", self.waiting)); }
            else { label.push_str(&format!(" | {} {unit}", self.waiting)); }
        }
        label
    }

    fn compact_size(&self) -> (f32, f32) {
        if self.compact.face == Face::Strip {
            return (HUD_WIDTH, if self.live.is_empty() { 32. } else { 54. });
        }
        // Même ancrage et même zone de fondu que le point, quel que soit le DPI.
        let (w, h) = if self.waiting > 0 { (356., 28.) } else if self.has_activity() { (256., 28.) } else { (12., 12.) };
        let t = (self.compact.fold as f32 / 5.).powi(3);
        (w + (HUD_WIDTH - w) * t, h + (HUD_HEIGHT - h) * t)
    }

    fn compact_view(&self, window: &Window) -> gpui::Div {
        let (w, h) = self.compact_size();
        let marker = div().w(px(w)).h(px(h)).flex_none().flex().items_center().justify_center()
            .font_family(theme::FONT_UI).text_size(px(12.)).line_height(px(17.));
        let dot = div().flex_none().size(px(8.)).rounded_full().bg(gpui::rgb(self.state.color()));
        let surface = gpui::rgba(theme::SURFACE_RAISED << 8 | 0xe8);
        let marker = if self.compact.face == Face::Standby {
            if self.has_activity() {
                marker.rounded_full().bg(surface).gap(px(8.)).text_color(gpui::rgb(theme::TEXT))
                    .child(dot).child(self.counters(false))
            } else {
                marker.rounded_full().bg(gpui::rgb(theme::GREEN)).border_1()
                    .border_color(gpui::rgba(0x15332699)).opacity(0.62)
            }
        } else {
            marker.rounded(px(15.)).bg(surface)
                .text_color(gpui::rgb(theme::TEXT)).px(px(12.)).flex_col().gap(px(3.))
                .child(div().w_full().flex().items_center().gap(px(8.))
                    .child(dot)
                    .child(div().flex_1().min_w(px(0.)).truncate().child(self.detail.clone()))
                    .when(self.has_activity(), |d| d.child(div().flex_none().text_color(gpui::rgb(theme::GREEN))
                        .child(self.counters(true)))))
                .when(!self.live.is_empty(), |d| d.child(div().w_full().truncate()
                    .child(live_line(window, &self.live, px(w - 26.)))))
        };
        div().w_full().h_full().flex().flex_col().opacity(self.opacity)
            .when(!self.compact.left, |d| d.items_end())
            .when(self.compact.bottom, |d| d.justify_end())
            .child(marker)
    }

    /// Même écoute : le témoin présenté, toujours valide, ou aucun des deux (PTT).
    fn same(shown: Option<&Arc<AtomicBool>>, presented: Option<&Arc<AtomicBool>>) -> bool {
        match (shown, presented) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) && a.load(Ordering::Acquire),
            _ => false,
        }
    }

    /// Le pont revérifie : un statut ou un retrait du témoin l’emporte. Vrai si redessin.
    fn live_text(&mut self, text: String, shown: Option<&Arc<AtomicBool>>) -> bool {
        if self.state != State::Listening || !Self::same(shown, self.presented.as_ref()) || self.live.as_ref() == text {
            return false;
        }
        self.live = text.into();
        true
    }

    /// Le pont appelle cette méthode même si les compteurs restent fixes.
    fn tick(&mut self, count: usize) -> bool {
        let changed = self.running != count;
        self.running = count;
        if let Some(flag) = &self.presented {
            if flag.load(Ordering::Acquire) {
                // Comme après un recadrage, une perte de lisibilité constatée
                // après présentation invalide définitivement cette question.
                if !visible() {
                    flag.store(false, Ordering::Release);
                    self.presented = None;
                    return !std::mem::take(&mut self.live).is_empty() || changed;
                }
            } else if self.retry_prompt && visible() {
                self.retry_prompt = false;
                return true;
            }
        }
        changed
    }

    fn notifications(&self) -> String {
        if self.state == State::Confirm {
            return if self.unread > 99 { "N : 99+".into() } else { format!("N : {}", self.unread) };
        }
        unread_label(self.unread).unwrap_or_else(|| tr("0 notification", "0 notifications").into())
    }
}

/// Ligne provisoire mesurée : retirer des mots en tête jusqu’à ce que la fin tienne.
fn live_line(window: &Window, text: &SharedString, max: gpui::Pixels) -> SharedString {
    let body = text.strip_prefix('…').unwrap_or(text);
    let (mut start, mut cut) = (0, body.len() != text.len());
    loop {
        let line: SharedString = if cut { format!("…{}", &body[start..]).into() } else { text.clone() };
        let mut run = window.text_style().to_run(line.len());
        run.font = gpui::font(theme::FONT_UI);
        if start == body.len() || window.text_system().shape_line(line.clone(), px(12.), &[run], None).width <= max {
            return line;
        }
        start = next_start(body, start);
        cut = true;
    }
}

impl Render for Hud {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Ni fondu ni troncature pour une question ou une destination à acquitter.
        let full_text = self.state == State::Confirm || self.presented.is_some();
        self.retry_prompt = false;
        // La ligne provisoire n’est ajoutée que si le libellé intégral garde sa place.
        let mut live_room = self.presented.is_none();
        if let Some(flag) = &self.presented {
            let viewport = window.viewport_size();
            let mut run = window.text_style().to_run(self.detail.len());
            run.font = gpui::font(theme::FONT_MONO);
            let layout = window.text_system().shape_text(
                self.detail.clone(), px(12.), &[run], Some(viewport.width - px(36.)), None,
            );
            let fits = layout.is_ok_and(|lines| lines.len() == 1 && {
                let height = lines[0].size(px(17.)).height + px(48.);
                live_room = height + px(23.) <= viewport.height;
                height <= viewport.height
            });
            if !fits {
                // Si une question déjà présentée ne tient plus, aucun rendu
                // suivant ne peut rétablir l’accord pour cette même question.
                if flag.swap(false, Ordering::AcqRel) {
                    self.presented = None;
                    self.live = SharedString::default();
                }
            } else if !flag.load(Ordering::Acquire) {
                let flag = flag.clone();
                cx.on_next_frame(window, move |h, window, _| {
                    // Une ancienne trame ne peut ni acquitter une autre question,
                    // ni rétablir un accusé déjà retiré.
                    if h.presented.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &flag))
                        || window.viewport_size() != viewport { return; }
                    if visible() {
                        flag.store(true, Ordering::Release);
                    } else {
                        h.retry_prompt = true;
                    }
                });
            }
        }
        // Les témoins de parole gardent l’acquittement du cadre, même pendant le fondu.
        // Questions et destinations utilisent toujours le panneau intégral opaque.
        if self.compact.face != Face::Panel { return self.compact_view(window); }
        let live = (!self.live.is_empty() && live_room)
            .then(|| live_line(window, &self.live, window.viewport_size().width - px(36.)));
        let counter = |label: String, color| {
            div().flex_none().whitespace_nowrap().text_size(px(12.)).text_color(gpui::rgb(color)).child(label)
        };
        // Surface, ligne et textes : jetons sombres de Prime Agent Studio.
        div()
            .size_full()
            .opacity(if full_text { 1. } else { self.opacity })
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
                    // Zéro discret, sinon texte courant ; jamais tronqué.
                    .when(self.waiting == 0, |row| row
                        .child(counter(self.state.missions(self.running), if self.running == 0 { theme::MUTED } else { theme::TEXT }))
                        .child(counter(self.notifications(), if self.unread == 0 { theme::MUTED } else { theme::ACCENT })))
                    .when(self.waiting > 0, |row| row.child(counter(self.counters(true), theme::ACCENT))),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(gpui::rgb(if full_text { theme::TEXT } else { theme::MUTED }))
                    .when(full_text, |d| d.font_family(theme::FONT_MONO))
                    .when(!full_text, |d| d.line_clamp(if live.is_some() { 2 } else { 4 }).text_ellipsis())
                    .child(self.detail.clone()),
            )
            // Provisoire : fin des derniers mots, une ligne, sans troncature du libellé.
            .children(live.map(|text| {
                div()
                    .text_size(px(12.))
                    .line_height(px(17.))
                    .text_color(gpui::rgb(theme::TEXT))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .child(text)
            }))
    }
}

// ------------------------------------------------------------------- app

// Le récepteur et l’état du HUD vivent dans l’application, pas dans la fenêtre :
// un échec d’ouverture ne perd ni les réglages, ni Quitter, ni les statuts.
fn open_hud(cx: &gpui::AsyncApp, hud: &Entity<Hud>) -> Option<gpui::WindowHandle<Hud>> {
    let bounds = Bounds { origin: point(px(0.), px(0.)), size: size(px(HUD_WIDTH), px(HUD_HEIGHT)) };
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            focus: false,
            show: false, // afficher sans activation, après vérification des styles
            kind: WindowKind::PopUp,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        |window, cx| {
            // Fermer la dernière fenêtre ferait quitter GPUI sous Windows.
            window.on_window_should_close(cx, |_, _| false);
            hud.clone()
        },
    ).ok()
}

/// Bloque le thread appelant jusqu'à « Quitter » (tray). À appeler depuis main().
pub fn run(app_rx: Receiver<AppMsg>, voice: std::sync::Arc<crate::voice::Voice>) {
    Application::new().run(move |cx: &mut App| {
        crate::settings::init(cx, voice.clone());
        let hud = cx.new(|_| Hud {
            state: State::Boot,
            detail: tr("chargement", "loading").into(),
            presented: None,
            live: SharedString::default(),
            retry_prompt: false,
            opacity: 1.0,
            compact: Compact::default(),
            unread: crate::inbox::visible_count(),
            running: crate::subagents::running(),
        waiting: crate::subagents::waiting(),
        });
        spawn_bridge(cx, hud, app_rx, voice.faults.clone());
    });

    HUD_HWND.store(0, Ordering::Release);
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

    fn screen(id: &str, primary: bool) -> Monitor {
        let rect = RECT { right: 1920, bottom: 1080, ..Default::default() };
        Monitor { screen: rect, work: rect, primary, id: id.into() }
    }

    #[test]
    fn pinned_display_survives_reordering_disconnect_and_reconnect() {
        let mut hud = crate::config::Hud::default();
        let original = [screen("one", true), screen("two", false)];
        hud.select(2, &original[1].id);
        let reordered = [screen("two", false), screen("one", true)];
        assert_eq!(hud.selected(&reordered), Some(1));
        assert_eq!(hud.target(&reordered).unwrap().id, "two");
        let missing = [screen("new", false), screen("other", false), screen("one", true)];
        assert_eq!(hud.selected(&missing), None);
        assert_eq!(hud.target(&missing).unwrap().id, "one");
        hud.remember_display(&missing);
        assert_eq!(hud.target(&original).unwrap().id, "two");
        assert!(hud.target(&[]).is_none());
        hud.select(0, "");
        assert_eq!(hud.selected(&reordered), Some(0));
        assert!(hud.monitor_id.is_empty());
        assert_eq!(hud.target(&reordered).unwrap().id, "one");
        assert_eq!(hud.target(&[screen("two", true)]).unwrap().id, "two");
    }

    #[test]
    fn legacy_display_number_is_upgraded_on_apply_not_during_fallback() {
        let mut cfg = crate::config::Config::parse("[hud]\nmonitor = 2\ncorner = 'bl'").unwrap();
        let old = [screen("first", true), screen("saved", false)];
        cfg.hud.remember_display(&old[..1]);
        assert!(cfg.hud.monitor_id.is_empty());
        assert_eq!(cfg.hud.target(&old).unwrap().id, "saved");
        cfg.hud.remember_display(&old);
        let saved = crate::config::Config::parse(&toml::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(saved.hud.corner, "bl");
        assert_eq!(saved.hud.monitor_id, "saved");
        assert_eq!(saved.hud.selected(&[screen("saved", true)]), Some(1));
        cfg.hud.select(1, "");
        assert_eq!(cfg.hud.target(&old).unwrap().id, "first");
    }


    #[test]
    fn hud_passes_clicks_to_other_processes_without_stealing_focus() {
        // Win32 : TRANSPARENT seul ne suffit pas entre processus. Vérifier
        // les deux modes de création du PopUp GPUI (avec et sans DComp).
        let pass_through = WS_EX_LAYERED.0 | WS_EX_TRANSPARENT.0;
        for extra in [0, WS_EX_NOREDIRECTIONBITMAP.0] {
            let popup = WS_EX_TOOLWINDOW.0 | extra;
            let style = hud_ex_style(popup);
            assert_eq!(style & pass_through, pass_through, "le HUD intercepte les clics");
            assert_ne!(style & WS_EX_NOACTIVATE.0, 0);
            assert_eq!(style & popup, popup);
            assert_eq!(hud_ex_style(style), style);
        }
    }

    #[test]
    fn hud_will_not_show_if_the_native_configuration_is_incomplete() {
        let before = WS_EX_TOOLWINDOW.0 | WS_EX_NOREDIRECTIONBITMAP.0;
        let style = hud_ex_style(before) | WS_EX_TOPMOST.0;
        let affinity = WDA_EXCLUDEFROMCAPTURE.0;
        assert!(hud_configured(before, style, 255, LWA_ALPHA, affinity));
        for bit in [WS_EX_LAYERED, WS_EX_TRANSPARENT, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOPMOST] {
            assert!(!hud_configured(before, style & !bit.0, 255, LWA_ALPHA, affinity));
        }
        assert!(!hud_configured(before, style, 0, LWA_ALPHA, affinity));
        assert!(!hud_configured(before, style, 255, LWA_COLORKEY, affinity));
        assert!(!hud_configured(before, style, 255, LWA_ALPHA, 0));
        // Les passages 116 ↔ 196 doivent également conserver le focus de l'autre fenêtre.
        assert_ne!(HUD_POSITION.0 & SWP_NOACTIVATE.0, 0);
    }

    #[test]
    fn hud_keeps_retrying_without_apply_and_warns_only_once() {
        let mut retry = HudRetry::default();
        let mut now = Instant::now();
        for (i, ms) in [250, 750, 1500, 3000, 15_000, 15_000, 15_000, 15_000].into_iter().enumerate() {
            assert!(retry.due(now, false));
            assert_eq!(retry.failed(now), i == 4);
            assert!(!retry.due(now, false));
            assert!(retry.due(now, true), "screen change / Apply should not wait");
            now += Duration::from_millis(ms);
            assert!(!retry.due(now - Duration::from_millis(1), false));
        }
        assert!(retry.due(now, false));
    }

    #[test]
    fn prompt_size_tracks_the_last_transition_even_in_a_batch() {
        use State::{Confirm, Ready, Thinking};
        assert_eq!(Ready.resize_for(Thinking), None);
        assert_eq!(Confirm.resize_for(Confirm), None);
        assert_eq!(Ready.resize_for(Confirm), Some(CONFIRM_HEIGHT));
        assert_eq!(Confirm.resize_for(Ready), Some(HUD_HEIGHT));
        let mut resize = None;
        let mut previous = Confirm;
        for state in [Thinking, Ready, Confirm, Confirm] {
            resize = previous.resize_for(state).or(resize);
            previous = state;
        }
        assert_eq!(resize, Some(CONFIRM_HEIGHT));
        for (dpi, w, normal, question) in [(96, 420, 116, 196), (120, 525, 145, 245), (144, 630, 174, 294)] {
            assert_eq!(client_size(HUD_HEIGHT, dpi), (w, normal));
            assert_eq!(client_size(CONFIRM_HEIGHT, dpi), (w, question));
        }
    }

    #[test]
    fn stream_loss_overrides_stale_hud_messages_and_tracks_language() {
        use crate::config::{Config, TEST_CONFIG};
        use crate::i18n::Language;
        let faults = crate::audio::StreamFaults::default();
        let shown = Arc::new(AtomicBool::new(true));
        let mut h = Hud {
            state: State::Confirm, detail: "?".into(), presented: Some(shown.clone()), live: "x".into(),
            retry_prompt: false, opacity: 1., compact: Compact::default(), unread: 2, running: 0, waiting: 0,
        };
        let mut resize = None;
        assert!(!pin_audio_fault(&mut h, &faults, &mut resize));
        faults.on_error(crate::audio::Stream::Output, cpal::StreamError::DeviceNotAvailable);
        for (language, word) in [(Language::Fr, "relancez"), (Language::En, "restart")] {
            TEST_CONFIG.sync_scope(Config { language, ..Default::default() }.into(), || {
                assert!(pin_audio_fault(&mut h, &faults, &mut resize));
                assert_eq!(h.state, State::Error);
                assert!(h.detail.contains(word) && h.live.is_empty());
                assert!(!pin_audio_fault(&mut h, &faults, &mut resize));
            });
        }
        assert_eq!(resize, Some(HUD_HEIGHT));
        assert!(!shown.load(Ordering::Acquire) && h.presented.is_none());
        h.state = State::Listening;
        h.compact.show(Face::Standby);
        h.detail = "PTT".into();
        assert!(pin_audio_fault(&mut h, &faults, &mut None));
        assert_eq!(h.state, State::Error);
        assert_eq!(h.compact.face, Face::Panel);
        assert_eq!(h.unread, 2);
    }

    #[test]
    fn hover_fades_to_zero_and_speech_uses_a_separate_presentation() {
        assert_eq!(opacity_for_distance(0.), 0.);
        assert_eq!(opacity_for_distance(30.), 0.);
        assert_eq!(opacity_for_distance(105.), 0.5);
        assert_eq!(opacity_for_distance(180.), 1.);
        let (tx, rx) = std::sync::mpsc::channel();
        let hud = Handle::new(tx);
        let standby = hud.listen(Face::Standby, "Albert");
        let speaking = hud.listen(Face::Strip, "Parlez");
        let target = hud.present(State::Listening, "Contexte");
        for (face, flag) in [(Face::Standby, standby), (Face::Strip, speaking), (Face::Panel, target)] {
            let AppMsg::Status { state: State::Listening, face: actual, presented: Some(p), .. } = rx.try_recv().unwrap() else { panic!() };
            assert_eq!(face, actual);
            assert!(Arc::ptr_eq(&flag, &p) && !p.load(Ordering::Acquire));
        }
        hud.status(State::Listening, "PTT");
        assert!(matches!(rx.try_recv(), Ok(AppMsg::Status { face: Face::Strip, .. })));
        hud.status(State::Dictation, "Dictée");
        assert!(matches!(rx.try_recv(), Ok(AppMsg::Status { face: Face::Panel, .. })));
    }

    #[test]
    fn only_status_messages_may_be_abbreviated() {
        let (tx, rx) = std::sync::mpsc::channel();
        let hud = Handle::new(tx);
        let full = "é".repeat(DETAIL_LIMIT);
        hud.status(State::Error, &format!("{full}x"));
        let AppMsg::Status { detail, .. } = rx.try_recv().unwrap() else { panic!() };
        assert_eq!(detail.chars().count(), DETAIL_LIMIT);
        assert!(detail.ends_with('…'));
        for state in [State::Listening, State::Confirm] {
            let flag = hud.present(state, &full);
            let AppMsg::Status { detail, presented: Some(shown), .. } = rx.try_recv().unwrap() else { panic!() };
            assert_eq!(detail, full);
            assert!(Arc::ptr_eq(&flag, &shown) && !flag.load(Ordering::Acquire));
        }
    }

    #[test]
    fn live_text_only_follows_the_same_listening() {
        let (tx, rx) = std::sync::mpsc::channel();
        let hud = Handle::new(tx);
        let live = |rx: &Receiver<AppMsg>| match rx.try_recv() {
            Ok(AppMsg::Live { text, presented }) => Some((text, presented)),
            Ok(other) => panic!("{other:?}"),
            Err(_) => None,
        };
        // PTT : écoute sans témoin.
        hud.status(State::Listening, "PTT");
        let _ = rx.try_recv();
        hud.live_text(" bonjour\n  Albert\u{202e} ", None);
        let (text, presented) = live(&rx).unwrap();
        assert!(text == "bonjour Albert" && presented.is_none());
        let other = Arc::new(AtomicBool::new(true));
        hud.live_text("x", Some(&other));
        assert!(live(&rx).is_none());
        // Mains libres : seul le témoin présenté et acquitté, jamais remplacé.
        let shown = hud.present(State::Listening, "Contexte vers https://model.example.org");
        let _ = rx.try_recv();
        hud.live_text("trop tôt", Some(&shown));
        hud.live_text("PTT", None);
        hud.live_text("autre", Some(&other));
        assert!(live(&rx).is_none());
        shown.store(true, Ordering::Release);
        hud.live_text("hello there", Some(&shown));
        let (text, presented) = live(&rx).unwrap();
        assert_eq!(text, "hello there");
        assert!(Arc::ptr_eq(&presented.unwrap(), &shown) && shown.load(Ordering::Acquire));
        hud.live_text("PTT", None);
        assert!(live(&rx).is_none());
        shown.store(false, Ordering::Release);
        hud.live_text("révoqué", Some(&shown));
        assert!(live(&rx).is_none());
        // Aucun autre état, ni question, ni dictée.
        for state in [State::Dictation, State::Thinking, State::Ready, State::Confirm] {
            hud.status(state, "");
            let _ = rx.try_recv();
            hud.live_text("tardif", None);
            assert!(live(&rx).is_none());
            assert_eq!(hud.state(), state);
        }
        hud.dismiss_prompt();
        let _ = rx.try_recv();
        hud.live_text("après", None);
        assert!(live(&rx).is_none());
    }

    #[test]
    fn the_bridge_rechecks_live_text_without_touching_the_label() {
        let shown = Arc::new(AtomicBool::new(true));
        let mut h = Hud {
            state: State::Listening, detail: "dest".into(), presented: Some(shown.clone()), live: "".into(),
            retry_prompt: false, opacity: 1., compact: Compact::default(), unread: 0, running: 0, waiting: 0,
        };
        assert!(!h.live_text("x".into(), None));
        assert!(!h.live_text("x".into(), Some(&Arc::new(AtomicBool::new(true)))));
        assert!(h.live_text("x".into(), Some(&shown)));
        assert!(!h.live_text("x".into(), Some(&shown)), "same text must not redraw");
        assert_eq!((h.live.as_ref(), h.detail.as_ref()), ("x", "dest"));
        shown.store(false, Ordering::Release);
        assert!(!h.live_text("y".into(), Some(&shown)));
        h.presented = None;
        h.state = State::Thinking;
        assert!(!h.live_text("y".into(), None));
        assert_eq!(h.live.as_ref(), "x");
    }

    #[test]
    fn live_tail_keeps_a_readable_unicode_end() {
        assert_eq!(live_tail("\t\u{200f}l’été\u{0}  est\r\nlà "), "l’été est là");
        assert_eq!(live_tail(""), "");
        let words: Vec<String> = (0..60).map(|i| format!("mot{i}")).collect();
        let tail = live_tail(&words.join(" "));
        let body = tail.strip_prefix('…').unwrap();
        assert!(tail.chars().count() <= LIVE_LIMIT + 1 && body.starts_with("mot") && body.ends_with("mot59"));
        assert!(words.join(" ").ends_with(&format!(" {body}")), "partial first word");
        // Mot unique : jamais de marque combinante ni de modificateur en tête.
        for unit in ["e\u{301}", "👍🏽", "日本", "x"] {
            let tail = live_tail(&unit.repeat(LIVE_LIMIT + 1));
            let first = tail.strip_prefix('…').unwrap().chars().next().unwrap();
            assert!(!matches!(first as u32, 0x300..=0x36f | 0x1f3fb..=0x1f3ff), "{tail:?}");
            assert!(tail.ends_with(unit) && tail.chars().count() <= LIVE_LIMIT + 1);
        }
        for i in 0..400 {
            let text = "ab 🇫🇷 é\u{301}  ".repeat(i % 40);
            let start = next_start(&text, 0);
            assert!(text.is_char_boundary(start));
            let _ = live_tail(&text);
        }
    }

    #[test]
    fn counters_stay_live_in_every_state_including_presented_prompts() {
        use crate::config::{Config, TEST_CONFIG};
        use crate::i18n::Language;
        for (language, zero, one, many) in [
            (Language::Fr, "0 mission", "1 mission", "2 missions"),
            (Language::En, "0 missions", "1 mission", "2 missions"),
        ] {
            for enabled in [false, true] {
                let mut cfg = Config { language, ..Default::default() };
                cfg.notifications.enabled = enabled;
                TEST_CONFIG.sync_scope(cfg.into(), || {
                    for state in [State::Ready, State::Listening, State::Thinking, State::Speaking,
                                  State::Boot, State::Error, State::Confirm, State::Dictation, State::Tool] {
                        let mut view = Hud {
                            state, detail: "PTT".into(), presented: None, live: "".into(),
                            retry_prompt: false, opacity: 1., compact: Compact::default(), unread: 0, running: 0, waiting: 0,
                        };
                        assert!(view.notifications().starts_with(if state == State::Confirm { "N : 0" } else { "0 notification" }));
                        for presented in [false, true] {
                            view.presented = presented.then(|| Arc::new(AtomicBool::new(false)));
                            for (n, expected) in [(2, many), (1, one), (0, zero)] {
                                assert!(view.tick(n));
                                assert!(!view.tick(n));
                                let label = if state == State::Confirm { format!("M : {n}") } else { expected.to_string() };
                                assert_eq!(view.state.missions(view.running), label);
                            }
                            assert_eq!(view.detail.as_ref(), "PTT");
                        }
                    }
                });
            }
        }
    }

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
        assert_eq!(wide(&nid.szTip), tray_tip());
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
