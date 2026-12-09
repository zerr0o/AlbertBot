//! Touches de déclenchement : noms lisibles ↔ touches et boutons surveillés.
use albertbot_io::ptt::MouseButton;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Trigger {
    Key(u16),
    Button(MouseButton),
}

/// Touches proposées. Ce sont des touches sans effet dans les applications :
/// la touche de déclenchement n'est pas bloquée, elle arrive aussi à la fenêtre active.
pub const NAMES: &[(&str, Trigger)] = &[
    ("Souris précédent", Trigger::Button(MouseButton::X1)),
    ("Souris suivant", Trigger::Button(MouseButton::X2)),
    ("Clic molette", Trigger::Button(MouseButton::Middle)),
    ("F13", Trigger::Key(0x7C)),
    ("F14", Trigger::Key(0x7D)),
    ("F15", Trigger::Key(0x7E)),
    ("F16", Trigger::Key(0x7F)),
    ("F17", Trigger::Key(0x80)),
    ("F18", Trigger::Key(0x81)),
    ("F19", Trigger::Key(0x82)),
    ("F20", Trigger::Key(0x83)),
    ("F21", Trigger::Key(0x84)),
    ("F22", Trigger::Key(0x85)),
    ("F23", Trigger::Key(0x86)),
    ("F24", Trigger::Key(0x87)),
    ("Ctrl droit", Trigger::Key(0xA3)),
    ("Alt droit", Trigger::Key(0xA5)),
    ("Pause", Trigger::Key(0x13)),
    ("Arrêt défil", Trigger::Key(0x91)),
    ("Insert", Trigger::Key(0x2D)),
];

pub fn parse(name: &str) -> Option<Trigger> {
    NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name.trim())).map(|(_, t)| *t)
}

/// Vrai si `trigger` fait partie des noms de `list`.
pub fn matches(trigger: Trigger, list: &[String]) -> bool {
    list.iter().filter_map(|n| parse(n)).any(|t| t == trigger)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_unknown_is_ignored() {
        assert_eq!(parse("f13"), Some(Trigger::Key(0x7C)));
        assert_eq!(parse(" Souris suivant "), Some(Trigger::Button(MouseButton::X2)));
        assert_eq!(parse("Entrée"), None);
        let list = vec!["F13".to_string(), "inconnue".to_string()];
        assert!(matches(Trigger::Key(0x7C), &list));
        assert!(!matches(Trigger::Key(0x7D), &list));
    }
}
