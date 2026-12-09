//! Texte destiné à la voix : découpe en clauses, nettoyage, lecture d'un oui/non.

/// Découpe un flux de tokens en clauses prononçables. Chaque clause est
/// synthétisée à part : une coupe mal placée s'entend (intonation de fin de
/// phrase, pause). Règles :
/// - fin de phrase (`. ! ? …`) seulement si une espace suit, donc pas dans
///   « 3.14 », « exemple.com » ni après une initiale (« M. ») ;
/// - virgule, point-virgule ou deux-points seulement après assez de mots :
///   peu pour la toute première clause (le premier mot audible doit partir
///   vite), beaucoup ensuite (une phrase entière sonne mieux) ;
/// - coupe de force à 260 octets.
#[derive(Default)]
pub struct Chunker {
    buf: String,
    /// La première clause est déjà partie.
    started: bool,
}

const HARD_CUT: usize = 260;
/// Mots avant une virgule pour couper : première clause, puis les suivantes.
const SOFT_WORDS_FIRST: usize = 3;
const SOFT_WORDS_NEXT: usize = 12;

impl Chunker {
    pub fn push(&mut self, token: &str) -> Vec<String> {
        self.buf.push_str(token);
        let mut out = Vec::new();
        while let Some(cut) = self.next_cut() {
            let clause = self.buf[..cut].trim().to_string();
            self.buf.drain(..cut);
            if !clause.is_empty() {
                self.started = true;
                out.push(clause);
            }
        }
        out
    }

    fn next_cut(&self) -> Option<usize> {
        let soft_words = if self.started { SOFT_WORDS_NEXT } else { SOFT_WORDS_FIRST };
        for (i, ch) in self.buf.char_indices() {
            let end = i + ch.len_utf8();
            // Il faut voir le caractère suivant : sans lui, « 3. » pourrait être « 3.14 ».
            if !self.buf[end..].starts_with(char::is_whitespace) {
                continue;
            }
            let before = &self.buf[..i];
            let last_word = before.split_whitespace().next_back().unwrap_or_default();
            let strong = matches!(ch, '.' | '!' | '?' | '…') && !(ch == '.' && last_word.chars().count() == 1);
            let soft = matches!(ch, ',' | ';' | ':') && before.split_whitespace().count() >= soft_words;
            if strong || soft {
                return Some(end);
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

    fn clauses(text: &str) -> Vec<String> {
        let mut c = Chunker::default();
        // Flux par petits fragments, comme un modèle en streaming.
        let chars: Vec<char> = text.chars().collect();
        let mut out: Vec<String> = chars.chunks(3).flat_map(|t| c.push(&t.iter().collect::<String>())).collect();
        out.extend(c.flush());
        out
    }

    #[test]
    fn sentences_are_cut_at_their_end_only() {
        assert_eq!(clauses("Bonjour à tous. Ensuite"), ["Bonjour à tous.", "Ensuite"]);
        assert_eq!(clauses("Ça fait 3.14 euros sur exemple.com. Voilà !"), ["Ça fait 3.14 euros sur exemple.com.", "Voilà !"]);
        assert_eq!(clauses("M. Dupont arrive. Bien"), ["M. Dupont arrive.", "Bien"]);
    }

    #[test]
    fn first_clause_leaves_early_then_whole_sentences() {
        // « Oui, » seul sonnerait comme une fin de phrase : on attend trois mots.
        assert_eq!(
            clauses("Oui, bien sûr, je peux le faire tout de suite, sans problème."),
            ["Oui, bien sûr,", "je peux le faire tout de suite, sans problème."]
        );
        // Après la première clause, une virgule ne coupe qu'une phrase longue.
        let long = "Voilà. Le fichier a été créé dans le dossier de travail avec les trois lignes demandées, puis renommé.";
        assert_eq!(clauses(long).len(), 3);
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
