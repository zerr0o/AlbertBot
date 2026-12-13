//! Une seule langue pour l’interface et la conversation. Les contenus personnels restent intacts.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Fr,
    En,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self { Self::Fr => "fr", Self::En => "en" }
    }
}

pub use crate::config::language;

pub fn tr<'a>(fr: &'a str, en: &'a str) -> &'a str {
    match language() {
        Language::Fr => fr,
        Language::En => en,
    }
}

/// Vérifier les deux formats à la compilation mais ne construire que la chaîne affichée.
#[macro_export]
macro_rules! tr_fmt {
    ($fr:literal, $en:literal $(, $($arg:tt)*)?) => {
        match $crate::i18n::language() {
            $crate::i18n::Language::Fr => format!($fr $(, $($arg)*)?),
            $crate::i18n::Language::En => format!($en $(, $($arg)*)?),
        }
    };
}
