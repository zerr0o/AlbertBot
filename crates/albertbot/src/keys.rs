//! Déclencheurs : une touche, un bouton de souris ou une combinaison tenue
//! (« Ctrl gauche+Maj gauche »). Noms lisibles ↔ touches surveillées.
use crate::i18n::Language;
use crate::rawinput::MouseButton;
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

/// Nom enregistré (FR), libellé anglais et touche. Les modificateurs d'abord.
const NAMED: &[(&str, &str, Trigger)] = &[
    ("Ctrl gauche", "Left Ctrl", Trigger::Key(0xA2)),
    ("Ctrl droit", "Right Ctrl", Trigger::Key(0xA3)),
    ("Maj gauche", "Left Shift", Trigger::Key(0xA0)),
    ("Maj droite", "Right Shift", Trigger::Key(0xA1)),
    ("Alt gauche", "Left Alt", Trigger::Key(0xA4)),
    ("Alt droit", "Right Alt", Trigger::Key(0xA5)),
    ("Win gauche", "Left Win", Trigger::Key(0x5B)),
    ("Win droit", "Right Win", Trigger::Key(0x5C)),
    ("Souris précédent", "Mouse back", Trigger::Button(5)),
    ("Souris suivant", "Mouse forward", Trigger::Button(6)),
    ("Clic molette", "Middle click", Trigger::Button(4)),
    ("Espace", "Space", Trigger::Key(0x20)),
    ("Tab", "Tab", Trigger::Key(0x09)),
    ("Entrée", "Enter", Trigger::Key(0x0D)),
    ("Verr maj", "Caps Lock", Trigger::Key(0x14)),
    ("Pause", "Pause", Trigger::Key(0x13)),
    ("Arrêt défil", "Scroll Lock", Trigger::Key(0x91)),
    ("Insert", "Insert", Trigger::Key(0x2D)),
    ("Suppr", "Delete", Trigger::Key(0x2E)),
];

/// Nom stable pour le TOML, même quand la capture se fait en anglais.
pub fn name(t: Trigger) -> String {
    key_name(t, Language::Fr)
}

fn key_name(t: Trigger, lang: Language) -> String {
    if let Some(&(fr, en, _)) = NAMED.iter().find(|(_, _, x)| *x == t) {
        return match lang { Language::Fr => fr, Language::En => en }.into();
    }
    match t {
        Trigger::Key(vk @ 0x70..=0x87) => format!("F{}", vk - 0x6F),
        Trigger::Key(vk @ (0x30..=0x39 | 0x41..=0x5A)) => (vk as u8 as char).to_string(),
        Trigger::Key(vk) if lang == Language::En => format!("Key {vk}"),
        Trigger::Button(b) if lang == Language::En => format!("Button {b}"),
        Trigger::Key(vk) => format!("Touche {vk}"),
        Trigger::Button(b) => format!("Bouton {b}"),
    }
}

/// Affichage uniquement : ne jamais réécrire une combinaison inconnue.
pub fn label(chord: &str) -> String {
    let lang = crate::i18n::language();
    if lang == Language::En {
        if let Some(keys) = parse_chord(chord) {
            return keys.into_iter().map(|t| key_name(t, lang)).collect::<Vec<_>>().join("+");
        }
    }
    chord.to_string()
}

pub fn parse(text: &str) -> Option<Trigger> {
    let text = text.trim();
    if let Some((_, _, t)) = NAMED.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(text)) {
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
    let rank = |t: &Trigger| NAMED.iter().position(|(_, _, x)| x == t).unwrap_or(usize::MAX);
    let mut sorted: Vec<Trigger> = keys.iter().copied().collect();
    sorted.sort_by_key(|t| (rank(t), *t));
    sorted.into_iter().map(name).collect::<Vec<_>>().join("+")
}

/// Première combinaison de `chords` entièrement tenue.
pub fn active_chord(chords: &[String], down: &HashSet<Trigger>) -> Option<Vec<Trigger>> {
    chords.iter().filter_map(|c| parse_chord(c)).find(|keys| keys.iter().all(|k| down.contains(k)))
}

pub fn active(chords: &[String], down: &HashSet<Trigger>) -> bool {
    active_chord(chords, down).is_some()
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
    fn switching_shortcut_labels_preserves_saved_names() {
        use crate::config::{Config, TEST_CONFIG};
        let mut cfg = Config::default();
        let saved = "Ctrl gauche+Win gauche";
        let chord = set(&["Win gauche", "Ctrl gauche"]);
        assert_eq!(label(saved), saved);
        cfg.language = Language::En;
        TEST_CONFIG.sync_scope(cfg.into(), || {
            assert_eq!(label(saved), "Left Ctrl+Left Win");
            assert_eq!(label("Souris suivant"), "Mouse forward");
            assert_eq!(label("Maj droite+Touche 222+F8"), "Right Shift+Key 222+F8");
            assert_eq!(label("Ctrl gauche+custom"), "Ctrl gauche+custom");
            assert_eq!(chord_name(&chord), saved);
            assert!(active(&[saved.into()], &chord));
            for &(fr, en, t) in NAMED {
                assert_eq!(label(fr), en);
                assert_eq!(name(t), fr);
            }
        });
        assert_eq!(label(saved), saved);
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
