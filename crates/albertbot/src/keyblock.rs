//! Retient des touches physiques avant qu'elles n'atteignent les applications
//! (crochet clavier bas niveau). Sert pendant une dictée déclenchée par une
//! combinaison : un clavier répète la dernière touche tenue, et cette
//! répétition ré-enfoncerait Ctrl ou Maj pour Windows au milieu du texte tapé.
//! Les touches injectées par AlbertBot passent toujours.
use std::sync::atomic::{AtomicU32, Ordering};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL,
    WM_KEYDOWN, WM_SYSKEYDOWN,
};

const MAX: usize = 8;
/// Codes de touches retenues ; 0 = case libre.
static BLOCKED: [AtomicU32; MAX] = [const { AtomicU32::new(0) }; MAX];

/// Retient les appuis (et répétitions) de ces touches jusqu'à `clear`.
pub fn block(vks: &[u16]) {
    for (slot, vk) in BLOCKED.iter().zip(vks.iter().map(|v| *v as u32).chain(std::iter::repeat(0))) {
        slot.store(vk, Ordering::Relaxed);
    }
}

pub fn clear() {
    if BLOCKED[0].load(Ordering::Relaxed) != 0 { block(&[]); }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let kb = unsafe { &*(lp.0 as *const KBDLLHOOKSTRUCT) };
        let ours = kb.dwExtraInfo == crate::desktop::input::INPUT_TAG;
        if !ours && BLOCKED.iter().any(|b| b.load(Ordering::Relaxed) == kb.vkCode) {
            return LRESULT(1);
        }
    }
    unsafe { CallNextHookEx(None, code, wp, lp) }
}

/// Installe le crochet sur un thread dédié (il lui faut une boucle de messages).
/// Sans effet tant que `block` n'a rien retenu.
pub fn spawn() {
    let _ = std::thread::Builder::new().name("keyblock".into()).spawn(|| unsafe {
        if SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0).is_err() {
            crate::note!("[keyblock] crochet clavier refusé : les combinaisons de dictée peuvent gêner la frappe");
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    });
}
