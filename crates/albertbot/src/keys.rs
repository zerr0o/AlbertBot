//! Déclencheurs : une touche, un bouton de souris ou une combinaison tenue
//! (« Ctrl gauche+Maj gauche »). Noms lisibles ↔ touches surveillées.
use albertbot_io::ptt::MouseButton;
use std::collections::HashSet;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Trigger {
    Key(u16),
    Button(u8),
}

impl From<MouseButton> for Trigger {
    fn from(b: MouseButton) -> Self {
        Trigger::Button(match b {
            MouseButton::Left => 1,
            MouseButton::Right => 2,
            MouseButton::Middle => 4,
            MouseButton::X1 => 5,
            MouseButton::X2 => 6,
        })
    }
}

/// Noms des touches qui en ont un ; les modificateurs d'abord, c'est aussi
/// l'ordre d'écriture d'une combinaison.
const NAMED: &[(&str, Trigger)] = &[
    ("Ctrl gauche", Trigger::Key(0xA2)),
    ("Ctrl droit", Trigger::Key(0xA3)),
    ("Maj gauche", Trigger::Key(0xA0)),
    ("Maj droite", Trigger::Key(0xA1)),
    ("Alt gauche", Trigger::Key(0xA4)),
    ("Alt droit", Trigger::Key(0xA5)),
    ("Win gauche", Trigger::Key(0x5B)),
    ("Win droit", Trigger::Key(0x5C)),
    ("Souris précédent", Trigger::Button(5)),
    ("Souris suivant", Trigger::Button(6)),
    ("Clic molette", Trigger::Button(4)),
    ("Espace", Trigger::Key(0x20)),
    ("Tab", Trigger::Key(0x09)),
    ("Entrée", Trigger::Key(0x0D)),
    ("Verr maj", Trigger::Key(0x14)),
    ("Pause", Trigger::Key(0x13)),
    ("Arrêt défil", Trigger::Key(0x91)),
    ("Insert", Trigger::Key(0x2D)),
    ("Suppr", Trigger::Key(0x2E)),
];

/// Nom d'une touche : nom propre, F1 à F24, lettre, chiffre, sinon son code.
pub fn name(t: Trigger) -> String {
    if let Some((n, _)) = NAMED.iter().find(|(_, x)| *x == t) {
        return n.to_string();
    }
    match t {
        Trigger::Key(vk @ 0x70..=0x87) => format!("F{}", vk - 0x6F),
        Trigger::Key(vk @ (0x30..=0x39 | 0x41..=0x5A)) => (vk as u8 as char).to_string(),
        Trigger::Key(vk) => format!("Touche {vk}"),
        Trigger::Button(b) => format!("Bouton {b}"),
    }
}

pub fn parse(text: &str) -> Option<Trigger> {
    let text = text.trim();
    if let Some((_, t)) = NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(text)) {
        return Some(*t);
    }
    let upper = text.to_ascii_uppercase();
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(Trigger::Key(0x6F + n));
    }
    if let Some(n) = upper.strip_prefix("TOUCHE ").and_then(|n| n.parse().ok()) {
        return Some(Trigger::Key(n));
    }
    match upper.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(Trigger::Key(*c as u16)),
        _ => None,
    }
}

/// Combinaison écrite « A+B » ; `None` si une touche est inconnue.
pub fn parse_chord(text: &str) -> Option<Vec<Trigger>> {
    let keys: Option<Vec<Trigger>> = text.split('+').map(parse).collect();
    keys.filter(|k| !k.is_empty())
}

/// Écrit une combinaison, modificateurs d'abord.
pub fn chord_name(keys: &HashSet<Trigger>) -> String {
    let rank = |t: &Trigger| NAMED.iter().position(|(_, x)| x == t).unwrap_or(usize::MAX);
    let mut sorted: Vec<Trigger> = keys.iter().copied().collect();
    sorted.sort_by_key(|t| (rank(t), *t));
    sorted.into_iter().map(name).collect::<Vec<_>>().join("+")
}

/// Vrai si une des combinaisons de `chords` est entièrement tenue.
pub fn active(chords: &[String], down: &HashSet<Trigger>) -> bool {
    chords.iter().filter_map(|c| parse_chord(c)).any(|keys| keys.iter().all(|k| down.contains(k)))
}

/// Vrai si la touche est physiquement enfoncée. Sert à écarter une touche dont
/// le relâchement n'a pas été vu (écran verrouillé, invite d'élévation).
pub fn is_pressed(t: Trigger) -> bool {
    let vk = match t {
        Trigger::Key(vk) => vk as i32,
        Trigger::Button(b) => b as i32,
    };
    unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk) < 0 }
}

// ------------------------------------------------------------ état physique

const MODIFIERS: [u16; 8] = [0xA2, 0xA3, 0xA0, 0xA1, 0xA4, 0xA5, 0x5B, 0x5C];

/// Touches réellement tenues par l'utilisateur, d'après Raw Input. Les
/// touches injectées par AlbertBot n'y figurent pas.
static PHYSICAL: Mutex<Vec<Trigger>> = Mutex::new(Vec::new());
/// AlbertBot tape du texte et a levé des modificateurs : l'état que Windows
/// rapporte ne reflète plus les doigts de l'utilisateur.
pub static TYPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_physical(down: &HashSet<Trigger>) {
    *PHYSICAL.lock().expect("touches") = down.iter().copied().collect();
}

pub fn is_physical(vk: u16) -> bool {
    PHYSICAL.lock().expect("touches").contains(&Trigger::Key(vk))
}

/// Ctrl, Maj, Alt et Win tenus par l'utilisateur.
pub fn physical_modifiers() -> Vec<u16> {
    MODIFIERS.into_iter().filter(|vk| is_physical(*vk)).collect()
}

// ------------------------------------------------- enregistrement d'une combinaison

struct Capture {
    tx: Sender<String>,
    /// Plus grand ensemble de touches tenues ensemble depuis le début.
    peak: HashSet<Trigger>,
}

static CAPTURE: Mutex<Option<Capture>> = Mutex::new(None);

/// Enregistre la prochaine combinaison tapée : son nom arrive quand toutes les
/// touches sont relâchées. Pendant ce temps, aucune touche ne déclenche rien.
/// Échap annule (le récepteur se ferme sans rien recevoir).
pub fn capture() -> Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    *CAPTURE.lock().expect("capture") = Some(Capture { tx, peak: HashSet::new() });
    rx
}

pub fn capture_cancel() {
    CAPTURE.lock().expect("capture").take();
}

/// Reçoit l'état des touches pendant un enregistrement. Renvoie `true` si un
/// enregistrement est en cours (les touches ne doivent alors rien déclencher).
pub fn capture_feed(down: &HashSet<Trigger>) -> bool {
    let mut slot = CAPTURE.lock().expect("capture");
    let Some(cap) = slot.as_mut() else { return false };
    if down.len() > cap.peak.len() {
        cap.peak = down.clone();
    }
    if down.is_empty() && !cap.peak.is_empty() {
        let _ = cap.tx.send(chord_name(&cap.peak));
        *slot = None;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> HashSet<Trigger> {
        names.iter().map(|n| parse(n).unwrap()).collect()
    }

    #[test]
    fn names_round_trip() {
        for text in ["F13", "Ctrl gauche", "Souris suivant", "A", "7", "Touche 222", "Win gauche"] {
            assert_eq!(name(parse(text).unwrap()), text);
        }
        assert_eq!(parse("f13"), Some(Trigger::Key(0x7C)));
        assert_eq!(parse("inconnue"), None);
        assert_eq!(parse_chord("Ctrl gauche+inconnue"), None);
    }

    #[test]
    fn chord_is_active_only_when_all_its_keys_are_held() {
        let chords = vec!["Ctrl gauche+Maj gauche".to_string(), "F13".to_string()];
        assert!(!active(&chords, &set(&["Ctrl gauche"])));
        assert!(active(&chords, &set(&["Ctrl gauche", "Maj gauche"])));
        assert!(active(&chords, &set(&["Maj gauche", "Ctrl gauche", "A"])));
        assert!(active(&chords, &set(&["F13"])));
        assert!(!active(&chords, &HashSet::new()));
    }

    #[test]
    fn chord_names_put_modifiers_first() {
        assert_eq!(chord_name(&set(&["D", "Maj gauche", "Ctrl gauche"])), "Ctrl gauche+Maj gauche+D");
    }

    #[test]
    fn capture_reports_the_largest_combination_on_release() {
        let rx = capture();
        assert!(capture_feed(&set(&["Win gauche"])));
        assert!(capture_feed(&set(&["Win gauche", "Ctrl gauche"])));
        assert!(capture_feed(&set(&["Ctrl gauche"])));
        assert!(rx.try_recv().is_err());
        assert!(capture_feed(&HashSet::new()));
        assert_eq!(rx.try_recv().unwrap(), "Ctrl gauche+Win gauche");
        assert!(!capture_feed(&HashSet::new()));
    }
}
