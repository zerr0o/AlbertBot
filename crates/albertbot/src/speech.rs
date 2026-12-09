//! Texte destiné à la voix : découpe en clauses, nettoyage, lecture d'un oui/non.

/// Découpe un flux de tokens en clauses prononçables. Coupe sur `. ! ? …`, sur
/// `, ; :` dès 8 mots, ou de force à 260 octets. La première clause part vers
/// la synthèse au plus tôt : c'est elle qui fixe le délai du premier mot audible.
#[derive(Default)]
pub struct Chunker {
    buf: String,
}

const HARD_CUT: usize = 260;

impl Chunker {
    pub fn push(&mut self, token: &str) -> Vec<String> {
        self.buf.push_str(token);
        let mut out = Vec::new();
        while let Some(cut) = self.next_cut() {
            let clause = self.buf[..cut].trim().to_string();
            self.buf.drain(..cut);
            if !clause.is_empty() {
                out.push(clause);
            }
        }
        out
    }

    fn next_cut(&self) -> Option<usize> {
        let words = self.buf.split_whitespace().count();
        for (i, ch) in self.buf.char_indices() {
            let strong = matches!(ch, '.' | '!' | '?' | '…');
            let soft = matches!(ch, ',' | ';' | ':');
            if strong || (soft && words >= 8) {
                return Some(i + ch.len_utf8());
            }
        }
        if self.buf.len() <= HARD_CUT {
            return None;
        }
        // Coupe de force : dernière espace avant la limite, sur une frontière de caractère.
        let mut limit = HARD_CUT;
        while !self.buf.is_char_boundary(limit) {
            limit -= 1;
        }
        Some(self.buf[..limit].rfind(' ').filter(|&i| i > 0).unwrap_or(limit))
    }

    pub fn flush(&mut self) -> Option<String> {
        let rest = std::mem::take(&mut self.buf).trim().to_string();
        (!rest.is_empty()).then_some(rest)
    }
}

/// Retire le markdown et compacte les espaces avant la synthèse.
pub fn clean_for_tts(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '*' | '#' | '`' | '|' | '_' | '~' | '>' | '[' | ']'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Lit une réponse orale à une demande de confirmation. `None` = ni oui ni non
/// clair, ou les deux. Dans le doute on ne confirme pas.
pub fn yes_no(text: &str) -> Option<bool> {
    const YES: &[&str] = &["oui", "ouais", "ok", "okay", "confirme", "confirmé", "vas-y", "d'accord", "yes"];
    const NO: &[&str] = &["non", "annule", "annuler", "stop", "arrête", "surtout pas", "no"];
    let t = text.to_lowercase();
    let has = |list: &[&str]| {
        list.iter().any(|w| {
            t.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '-'))
                .any(|tok| tok == *w)
                || (w.contains(' ') && t.contains(w))
        })
    };
    match (has(YES), has(NO)) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

const FRAME_MS: usize = 20;
/// Sous ce niveau (RMS), une trame est du silence quel que soit le micro.
const NOISE_FLOOR: f32 = 0.003;

fn frame_levels(samples: &[f32], rate: u32) -> Vec<f32> {
    let frame = (rate as usize * FRAME_MS / 1000).max(1);
    samples
        .chunks(frame)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect()
}

/// Vrai si l'enregistrement contient autre chose que du silence.
pub fn has_speech(samples: &[f32], rate: u32) -> bool {
    frame_levels(samples, rate).into_iter().any(|l| l > NOISE_FLOOR)
}

/// Vrai si l'enregistrement finit par au moins `silence_ms` de silence : la
/// phrase en cours est terminée. Le seuil suit le niveau de la voix (12 % de
/// la trame la plus forte), donc il ne dépend pas du gain du micro.
pub fn phrase_ended(samples: &[f32], rate: u32, silence_ms: u64) -> bool {
    let levels = frame_levels(samples, rate);
    let needed = (silence_ms as usize / FRAME_MS).max(1);
    if levels.len() < needed {
        return false;
    }
    let peak = levels.iter().copied().fold(0.0f32, f32::max);
    let quiet = NOISE_FLOOR.max(peak * 0.12);
    levels[levels.len() - needed..].iter().all(|&l| l < quiet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_clause_leaves_at_strong_punctuation() {
        let mut c = Chunker::default();
        assert!(c.push("Bonjour").is_empty());
        assert_eq!(c.push(" à tous. Ensuite"), vec!["Bonjour à tous."]);
        assert_eq!(c.flush().as_deref(), Some("Ensuite"));
        assert_eq!(c.flush(), None);
    }

    #[test]
    fn comma_cuts_only_after_eight_words() {
        let mut c = Chunker::default();
        assert!(c.push("Oui, bien sûr").is_empty());
        let out = c.push(" je peux le faire tout de suite, sans problème");
        assert_eq!(out, vec!["Oui,", "bien sûr je peux le faire tout de suite,"]);
    }

    #[test]
    fn long_text_without_punctuation_is_cut_on_a_char_boundary() {
        let mut c = Chunker::default();
        let out = c.push(&"éé ".repeat(120));
        assert!(!out.is_empty());
        assert!(out.iter().all(|s| s.len() <= HARD_CUT));
    }

    #[test]
    fn markdown_is_removed() {
        assert_eq!(clean_for_tts("**Voici**  `le` # titre"), "Voici le titre");
    }

    #[test]
    fn yes_no_is_strict() {
        assert_eq!(yes_no("Oui."), Some(true));
        assert_eq!(yes_no("ok vas-y"), Some(true));
        assert_eq!(yes_no("Non, annule."), Some(false));
        assert_eq!(yes_no("oui euh non"), None);
        assert_eq!(yes_no("peut-être"), None);
        assert_eq!(yes_no("nonobstant"), None);
    }

    fn tone(ms: usize, level: f32) -> Vec<f32> {
        (0..16 * ms).map(|i| level * (i as f32 * 0.3).sin()).collect()
    }

    #[test]
    fn phrase_ends_after_enough_silence_whatever_the_mic_gain() {
        for gain in [0.02f32, 0.5] {
            let mut rec = tone(600, gain);
            assert!(has_speech(&rec, 16000));
            assert!(!phrase_ended(&rec, 16000, 400));
            rec.extend(tone(200, gain * 0.02));
            assert!(!phrase_ended(&rec, 16000, 400));
            rec.extend(tone(300, gain * 0.02));
            assert!(phrase_ended(&rec, 16000, 400));
        }
        assert!(!has_speech(&tone(500, 0.001), 16000));
    }
}
