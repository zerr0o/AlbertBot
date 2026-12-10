//! Moniteur PTT (push-to-talk) via Raw Input Windows — squelette reutilisable.
//!
//! Principe : une fenetre "message-only" (jamais visible, jamais de focus)
//! enregistre les devices HID generiques (clavier + souris) avec
//! RIDEV_INPUTSINK : les evenements down/up arrivent en WM_INPUT globalement,
//! Meme quand une autre application a le focus. Pas de hook : aucun delay
//! d'inject/retirer, pas de retrait silencieux par le systeme.
//!
//! Decision produit : touches TOUTES configurables.
//! - Clavier : F13-F24 (0x7C..0x87) et Ctrl droit (0xA3) par defaut — touches
//!   sans effet systeme, donc sans risque de side-effect (la touche PTT n'est
//!   PAS bloquee par Raw Input).
//! - Souris : boutons left/right/middle/X1/X2 par defaut.
//! - StreamDeck : ses profils envoient des evenements clavier/souris
//!   configurables cote Elgato — couverts par la meme liste de vkeys/boutons.
//!
//! Filtrage : les injections de l'agent lui-meme (SendInput) portent un
//! dwExtraInfo de tag ; les evenements Raw Input correspondants sont ignores.
//!
//! Limites documentees (voir REPORT.md) :
//! - Bureau securise (invite UAC) : aucun evenement Raw Input n'est livre.
//! - La touche n'est pas bloquee : choisir une touche inoffensive (F13-F24).
//! - Un processus NON eleve recoit les evenements meme quand une fenetre
//!   elevee a le focus (Raw Input n'est pas filtre par integrite a la
//!   reception) ; a revalider empiriquement sur la machine cible.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RegisterRawInputDevices,
    RIDEV_INPUTSINK, RID_INPUT,
};
use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG,
    PostThreadMessageW, RegisterClassExW, TranslateMessage, WNDCLASSEXW, WM_INPUT,
};

use crate::timing::Timer;

// Constantes Win32 classiques absentes des bindings 0.101 (valeurs winuser.h).
/// Code wParam de WM_INPUT : entree recue alors que l'app n'est pas au
/// premier plan (notre cas : RIDEV_INPUTSINK).
pub const RIM_INPUTSINK: usize = 1;
/// Code wParam de WM_INPUT : entree recue au premier plan (DefWindowProc requis).
pub const RIM_INPUT: usize = 0;

pub const RI_KEY_BREAK: u16 = 0x0001; // bit "up" du FLAGS RAWKEYBOARD
pub const RI_KEY_E0: u16 = 0x0002; // touche etendue (prefixe scancode E0)
pub const RIM_TYPEMOUSE: u32 = 0;
pub const RIM_TYPEKEYBOARD: u32 = 1;
pub const RI_MOUSE_LEFT_BUTTON_DOWN: u32 = 0x0001;
pub const RI_MOUSE_LEFT_BUTTON_UP: u32 = 0x0002;
pub const RI_MOUSE_RIGHT_BUTTON_DOWN: u32 = 0x0004;
pub const RI_MOUSE_RIGHT_BUTTON_UP: u32 = 0x0008;
pub const RI_MOUSE_MIDDLE_BUTTON_DOWN: u32 = 0x0010;
pub const RI_MOUSE_MIDDLE_BUTTON_UP: u32 = 0x0020;
pub const RI_MOUSE_BUTTON_4_DOWN: u32 = 0x0040;
pub const RI_MOUSE_BUTTON_4_UP: u32 = 0x0080;
pub const RI_MOUSE_BUTTON_5_DOWN: u32 = 0x0100;
pub const RI_MOUSE_BUTTON_5_UP: u32 = 0x0200;

pub const VK_F13: u16 = 0x7C;
pub const VK_F24: u16 = 0x83;
pub const VK_RCONTROL: u16 = 0xA3;

/// Boutons souris suivis par le moniteur PTT.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Evenement PTT horodate (QPC en ns, au moment du traitement WM_INPUT).
#[derive(Debug, Clone, Copy)]
pub enum PtEvent {
    KeyDown { vkey: u16, ts_ns: u64 },
    KeyUp { vkey: u16, ts_ns: u64 },
    MouseDown { button: MouseButton, ts_ns: u64 },
    MouseUp { button: MouseButton, ts_ns: u64 },
}

/// Configuration : touches suivies + tag d'injection a ignorer.
#[derive(Clone)]
pub struct PttConfig {
    pub keyboard_vkeys: Vec<u16>,
    pub mouse_buttons: Vec<MouseButton>,
    /// dwExtraInfo pose par SendInput de l'agent ; les events correspondants
    /// sont filtres (l'agent ne doit pas declencher son propre PTT).
    pub injection_tag: usize,
}

impl Default for PttConfig {
    fn default() -> Self {
        Self {
            keyboard_vkeys: (VK_F13..=VK_F24).chain([VK_RCONTROL]).collect(),
            mouse_buttons: vec![
                MouseButton::Left,
                MouseButton::Right,
                MouseButton::Middle,
                MouseButton::X1,
                MouseButton::X2,
            ],
            injection_tag: 0x41424552, // "ABER"
        }
    }
}

/// Compteurs de diagnostic (toujours actifs, surcout nul).
pub static DBG_WM_INPUT: AtomicUsize = AtomicUsize::new(0);
pub static DBG_FILTERED_TAG: AtomicUsize = AtomicUsize::new(0);
pub static DBG_VKEY_OK: AtomicUsize = AtomicUsize::new(0);
pub static DBG_VKEY_REJ: AtomicUsize = AtomicUsize::new(0);
pub static DBG_MOUSE_OK: AtomicUsize = AtomicUsize::new(0);
pub static DBG_REG_FAILED: AtomicUsize = AtomicUsize::new(0);
pub static DBG_THREAD_STARTED: AtomicUsize = AtomicUsize::new(0);

struct ListenerState {
    tx: mpsc::Sender<PtEvent>,
    freq: u64,
    config: PttConfig,
}

static STATE: OnceLock<ListenerState> = OnceLock::new();
static LISTENER_THREAD_ID: OnceLock<u32> = OnceLock::new();

/// Demarre le moniteur PTT sur un thread dedie (fenetre message-only + boucle
/// de messages). Renvoie le receiver d'evenements et un handle d'arret.
pub fn start(config: PttConfig) -> Result<(mpsc::Receiver<PtEvent>, PttHandle)> {
    let (tx, rx) = mpsc::channel();
    let state = ListenerState { tx, freq: Timer::new().freq(), config };
    STATE.set(state).map_err(|_| anyhow::anyhow!("PttListener deja demarre"))?;

    let handle = std::thread::Builder::new()
        .name("ptt-rawinput".into())
        .spawn(run_listener)
        .context("spawn thread PTT")?;
    Ok((rx, PttHandle { handle: Some(handle) }))
}

/// Handle : arret best-effort du thread listener.
pub struct PttHandle {
    handle: Option<std::thread::JoinHandle<()>>,
}

impl PttHandle {
    pub fn stop(&mut self) {
        if let Some(tid) = LISTENER_THREAD_ID.get() {
            let _ = unsafe { PostThreadMessageW(*tid, WM_QUIT_CONST, WPARAM(0), LPARAM(0)) };
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

const WM_QUIT_CONST: u32 = 0x0012;

fn run_listener() {
    unsafe {
        let _ = LISTENER_THREAD_ID.set(GetCurrentThreadId());
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let class_name = w!("AlbertBotPttSink");

        let wc = WNDCLASSEXW {
            cbSize: core::mem::size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: HINSTANCE(hinstance.0),
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::default(),
            lpszClassName: class_name,
            hIconSm: Default::default(),
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 {
            eprintln!("ptt: RegisterClassExW a echoue");
            return;
        }

        // Fenetre message-only : pas visible, pas de focus, receptionne WM_INPUT.
        let hwnd = CreateWindowExW(
            Default::default(),
            class_name,
            w!(""),
            Default::default(),
            0, 0, 0, 0,
            Some(HWND_MESSAGE),
            None,
            Some(HINSTANCE(hinstance.0)),
            None,
        );
        let Ok(hwnd) = hwnd else {
            eprintln!("ptt: CreateWindowExW a echoue");
            return;
        };

        // Enregistrement Raw Input : clavier (page 1, usage 6) + souris (1, 2),
        // RIDEV_INPUTSINK = recevoir meme sans le focus.
        let devices = [
            RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
            RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd },
        ];
        DBG_THREAD_STARTED.fetch_add(1, Ordering::Relaxed);
        if let Err(e) = RegisterRawInputDevices(&devices, core::mem::size_of::<RAWINPUTDEVICE>() as u32) {
            eprintln!("ptt: RegisterRawInputDevices a echoue: {e}");
            DBG_REG_FAILED.fetch_add(1, Ordering::Relaxed);
            return;
        }

        let mut msg = MSG::default();
        loop {
            let ret = GetMessageW(&mut msg, None, 0, 0);
            if ret.0 == 0 || ret.0 == -1 {
                break; // WM_QUIT ou erreur
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT { unsafe {
    if msg == WM_INPUT {
        // wParam = code d'entree : RIM_INPUT (0, app au premier plan) ou
        // RIM_INPUTSINK (1, input sans focus). lParam = handle HRAWINPUT.
        handle_raw_input(lp);
        if wp.0 == RIM_INPUT {
            // cas "au premier plan" : le systeme doit faire son cleanup.
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}}

unsafe fn handle_raw_input(lparam: LPARAM) { unsafe {
    DBG_WM_INPUT.fetch_add(1, Ordering::Relaxed);
    let Some(state) = STATE.get() else { return };
    // lParam de WM_INPUT = handle HRAWINPUT (PAS wParam, qui est le code
    // RIM_INPUT/RIM_INPUTSINK).
    let hraw = HRAWINPUT(lparam.0 as *mut core::ffi::c_void);
    let header_size = core::mem::size_of::<RAWINPUTHEADER>() as u32;

    let mut size: u32 = 0;
    let rc = GetRawInputData(hraw, RID_INPUT, None, &mut size, header_size);
    if rc != 0 || size == 0 {
        DBG_REG_FAILED.fetch_add(1, Ordering::Relaxed); // ici : erreur GetRawInputData
        return;
    }
    let mut buf = vec![0u8; size as usize];
    GetRawInputData(
        hraw, RID_INPUT,
        Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
        &mut size, header_size,
    );
    let ri = &*(buf.as_ptr() as *const RAWINPUT);

    let ts_ns = {
        let t = ticks_now();
        let f = state.freq;
        (t / f).saturating_mul(1_000_000_000) + (t % f) * 1_000_000_000 / f
    };

    match ri.header.dwType {
        RIM_TYPEKEYBOARD => {
            let kb = unsafe { &ri.data.keyboard };
            if kb.ExtraInformation as usize == state.config.injection_tag as u32 as usize {
                DBG_FILTERED_TAG.fetch_add(1, Ordering::Relaxed);
                return; // injection de l'agent : ignoree
            }
            // Raw Input donne Ctrl, Alt et Maj sans leur côté. La droite se
            // reconnaît au préfixe E0 (Ctrl, Alt) ou au code matériel 0x36 (Maj).
            // Alt droit = AltGr sur un clavier AZERTY.
            let extended = kb.Flags & RI_KEY_E0 != 0;
            let vkey = match kb.VKey {
                0x11 => if extended { VK_RCONTROL } else { 0xA2 },
                0x12 => if extended { 0xA5 } else { 0xA4 },
                0x10 => if kb.MakeCode == 0x36 { 0xA1 } else { 0xA0 },
                v => v,
            };
            // Liste vide : toutes les touches sont transmises.
            if !state.config.keyboard_vkeys.is_empty() && !state.config.keyboard_vkeys.contains(&vkey) {
                DBG_VKEY_REJ.fetch_add(1, Ordering::Relaxed);
                return;
            }
            DBG_VKEY_OK.fetch_add(1, Ordering::Relaxed);
            let ev = if kb.Flags & RI_KEY_BREAK != 0 {
                PtEvent::KeyUp { vkey, ts_ns }
            } else {
                PtEvent::KeyDown { vkey, ts_ns }
            };
            let _ = state.tx.send(ev);
        }
        RIM_TYPEMOUSE => {
            let m = unsafe { &ri.data.mouse };
            if m.ulExtraInformation as usize == state.config.injection_tag as u32 as usize {
                return;
            }
            let flags = unsafe { m.Anonymous.ulButtons } & 0xFFFF; // usButtonFlags
            if flags == 0 {
                return; // simple deplacement : non suivi
            }
            for (bit, button, down) in [
                (RI_MOUSE_LEFT_BUTTON_DOWN, MouseButton::Left, true),
                (RI_MOUSE_LEFT_BUTTON_UP, MouseButton::Left, false),
                (RI_MOUSE_RIGHT_BUTTON_DOWN, MouseButton::Right, true),
                (RI_MOUSE_RIGHT_BUTTON_UP, MouseButton::Right, false),
                (RI_MOUSE_MIDDLE_BUTTON_DOWN, MouseButton::Middle, true),
                (RI_MOUSE_MIDDLE_BUTTON_UP, MouseButton::Middle, false),
                (RI_MOUSE_BUTTON_4_DOWN, MouseButton::X1, true),
                (RI_MOUSE_BUTTON_4_UP, MouseButton::X1, false),
                (RI_MOUSE_BUTTON_5_DOWN, MouseButton::X2, true),
                (RI_MOUSE_BUTTON_5_UP, MouseButton::X2, false),
            ] {
                if flags & bit != 0 {
                    if !state.config.mouse_buttons.contains(&button) {
                        continue;
                    }
                    DBG_MOUSE_OK.fetch_add(1, Ordering::Relaxed);
                    let ev = if down {
                        PtEvent::MouseDown { button, ts_ns }
                    } else {
                        PtEvent::MouseUp { button, ts_ns }
                    };
                    let _ = state.tx.send(ev);
                }
            }
        }
        _ => {}
    }
}}

fn ticks_now() -> u64 {
    use windows::Win32::System::Performance::QueryPerformanceCounter;
    let mut c: i64 = 0;
    unsafe { QueryPerformanceCounter(&mut c) }.expect("QueryPerformanceCounter");
    c as u64
}
