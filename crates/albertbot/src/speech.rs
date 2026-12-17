//! Texte destiné à la voix : découpe en clauses, nettoyage, lecture d'un oui/non.

mod french;
pub(crate) mod pronunciation;

/// Dernière étape avant la voix uniquement. Ne change ni le fil ni les commandes.
pub(crate) fn for_voice(text: &str, language: crate::i18n::Language) -> std::borrow::Cow<'_, str> {
    if language != crate::i18n::Language::Fr { return text.into(); }
    let mut out = if text.bytes().any(|b| b.is_ascii_digit()) {
        std::borrow::Cow::Owned(french::spoken(text))
    } else { std::borrow::Cow::Borrowed(text) };
    // Marques de pause des listes et incises. Garder les questions et les signes moins.
    if out.contains(" — ") || out.contains(" • ") {
        out = std::borrow::Cow::Owned(out.replace(" — ", ", ").replace(" • ", "; "));
    }
    out
}

/// Découpe un flux de tokens en clauses prononçables. Chaque clause est
/// synthétisée à part : une coupe mal placée s'entend (intonation de fin de
/// phrase, pause). Règles :
/// - fin de phrase (`. ! ? …`) seulement si une espace suit, donc pas dans
///   « 3.14 », « exemple.com » ni après une initiale (« M. ») ;
/// - virgule, point-virgule ou deux-points seulement après assez de mots :
///   peu pour la toute première clause (le premier mot audible doit partir
///   vite), beaucoup ensuite (une phrase entière sonne mieux) ;
/// - coupe de force à 260 octets.
///
/// Mode « phrasé naturel » (`Chunker::new(true)`) : on ne coupe qu'en fin de
/// phrase complète, pour laisser au moteur tout le contexte prosodique (une
/// virgule ou deux-points garde son intonation suspensive). Au-delà de 260
/// octets sans fin de phrase, on coupe après la dernière virgule,
/// point-virgule ou deux-points avant la limite, sinon à la dernière espace.
/// La ponctuation reste toujours dans la clause qu'elle termine.
#[derive(Default)]
pub struct Chunker {
    buf: String,
    /// La première clause est déjà partie.
    started: bool,
    /// Phrases complètes plutôt que découpe réactive aux virgules.
    natural: bool,
}

pub(crate) const HARD_CUT: usize = 260;
/// Mots avant une virgule pour couper : première clause, puis les suivantes.
const SOFT_WORDS_FIRST: usize = 3;
const SOFT_WORDS_NEXT: usize = 12;

impl Chunker {
    /// `false` (= `Default`) : découpe réactive, premier mot audible au plus vite.
    /// `true` : phrasé naturel, phrases complètes (voir le type).
    pub fn new(natural_phrasing: bool) -> Self {
        Self { natural: natural_phrasing, ..Self::default() }
    }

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
            let soft = !self.natural
                && matches!(ch, ',' | ';' | ':')
                && before.split_whitespace().count() >= soft_words;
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
        if self.natural {
            // Phrase trop longue : coupe après la dernière ponctuation faible
            // suivie d'une espace (donc pas dans « 3,14 » ni « 10:30 »).
            let head = &self.buf[..limit];
            let soft_end = head
                .char_indices()
                .filter(|&(i, ch)| {
                    matches!(ch, ',' | ';' | ':')
                        && self.buf[i + ch.len_utf8()..].starts_with(char::is_whitespace)
                })
                .map(|(i, ch)| i + ch.len_utf8())
                .last();
            if let Some(end) = soft_end {
                return Some(end);
            }
        }
        // Ne pas séparer l'heure, les milliers et l'unité au bord de la fenêtre.
        let head = &self.buf[..limit];
        let safe = head.match_indices(char::is_whitespace).filter_map(|(i, _)| {
            let left = self.buf[..i].trim_end();
            let right = self.buf[i..].trim_start();
            let numeric = left.ends_with(|c: char| c.is_ascii_digit());
            let unit = right.starts_with(['€', '%', '°', 'h', 'H']);
            let digit = right.starts_with(|c: char| c.is_ascii_digit());
            let hour = left.ends_with(['h', 'H']);
            (!left.is_empty() && !(numeric && (digit || unit) || hour && digit)
                && !right.starts_with(['?', '!', ';', ':'])).then_some(i)
        }).last();
        Some(safe.or_else(|| head.rfind(' ').filter(|&i| i > 0)).unwrap_or(limit))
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
    // Une phrase contenant « oui » ou « yes » peut aussi exprimer une réserve.
    // N'accepter qu'une réponse complète : « oui, mais… » ne vaut pas accord.
    let words = text.to_lowercase().split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    match words.as_str() {
        "oui" | "ouais" | "ok" | "okay" | "confirme" | "confirmé" | "vas y" | "ok vas y"
        | "d accord" | "oui vas y" | "oui je confirme" | "je confirme" | "yes" | "yes please"
        | "yes go ahead" | "go ahead" | "i confirm" | "confirm" => Some(true),
        "non" | "annule" | "non annule" | "annuler" | "stop" | "arrête" | "surtout pas"
        | "no" | "no thanks" | "cancel" | "no cancel" | "cancel it" | "don t" | "do not" => Some(false),
        _ => None,
    }
}

pub(crate) const FRAME_MS: usize = 20;
/// Sous ce niveau (RMS), une trame est du silence quel que soit le micro.
const NOISE_FLOOR: f32 = 0.003;

fn frame_levels(samples: &[f32], rate: u32) -> Vec<f32> {
    let frame = (rate as usize * FRAME_MS / 1000).max(1);
    samples
        .chunks(frame)
        .map(|c| (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt())
        .collect()
}

/// Trames au-dessus du plancher pour croire à de la voix : 60 ms en tout.
/// Un clic de clavier ou de souris n'en remplit qu'une ou deux ; le plus bref
/// « oui » en remplit bien plus.
const MIN_SPEECH_FRAMES: usize = 3;

/// Durée des trames audibles, sans compter le silence du pré-roll.
pub(crate) fn voiced_ms(samples: &[f32], rate: u32) -> usize {
    frame_levels(samples, rate).into_iter().filter(|&l| l > NOISE_FLOOR).count() * FRAME_MS
}

/// Le seuil anti-clic du mode manuel et du mot de réveil reste inchangé.
pub fn has_speech(samples: &[f32], rate: u32) -> bool {
    voiced_ms(samples, rate) >= MIN_SPEECH_FRAMES * FRAME_MS
}

/// Dictée et mot de réveil : seuil habituel à 12 % du pic.
pub fn phrase_ended(samples: &[f32], rate: u32, silence_ms: u64) -> bool {
    quiet_tail(samples, rate, silence_ms, 0.12)
}

/// Niveau de trame maximal (trames de 20 ms depuis le début de la tranche).
pub(crate) fn frame_peak(samples: &[f32], rate: u32) -> f32 {
    frame_levels(samples, rate).into_iter().fold(0.0, f32::max)
}

/// En mains libres un début fort ne doit pas masquer la suite dite plus bas.
/// Garder une dynamique de 28 dB (4 % du pic) et mesurer la durée complète
/// depuis la fin du bloc, même si sa taille n’est pas un multiple de 20 ms.
/// `peak` : niveau maximal déjà mesuré sur l’énoncé, tenu à jour par
/// l’appelant ; seule la fin est relue, sans recalcul sur un long tampon.
pub(crate) fn request_ended(samples: &[f32], rate: u32, silence_ms: u64, peak: f32) -> bool {
    let frame = (rate as usize * FRAME_MS / 1000).max(1);
    let tail = (silence_ms as usize / FRAME_MS).max(1) * frame;
    if samples.len() < tail.max(rate as usize * silence_ms as usize / 1000) { return false; }
    let levels = frame_levels(&samples[samples.len() - tail..], rate);
    let quiet = NOISE_FLOOR.max(levels.iter().copied().fold(peak, f32::max) * 0.04);
    levels.iter().all(|&l| l < quiet)
}

fn quiet_tail(samples: &[f32], rate: u32, silence_ms: u64, ratio: f32) -> bool {
    let levels = frame_levels(samples, rate);
    let needed = (silence_ms as usize / FRAME_MS).max(1);
    if levels.len() < needed { return false; }
    let peak = levels.iter().copied().fold(0.0f32, f32::max);
    let quiet = NOISE_FLOOR.max(peak * ratio);
    levels[levels.len() - needed..].iter().all(|&l| l < quiet)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clauses(text: &str) -> Vec<String> {
        clauses_with(Chunker::default(), text)
    }

    fn natural(text: &str) -> Vec<String> {
        clauses_with(Chunker::new(true), text)
    }

    fn clauses_with(mut c: Chunker, text: &str) -> Vec<String> {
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
    fn new_false_is_the_reactive_default() {
        let text = "Oui, bien sûr, je peux le faire tout de suite, sans problème.";
        assert_eq!(clauses_with(Chunker::new(false), text), clauses(text));
    }

    #[test]
    fn speech_only_french_and_natural_breaks() {
        use crate::i18n::Language::{Fr, En};
        let original = "Il est 14 h 05 — tu viens ?";
        assert_eq!(for_voice(original, Fr), "Il est quatorze heures cinq, tu viens ?");
        assert_eq!(for_voice(original, En), original);
        assert_eq!(for_voice("Thé • café • lait ?", Fr), "Thé; café; lait ?");
        for group in ["14 h 05", "1 250 €", "22,5 °C"] {
            let input = format!("{} {group} demain ?", "a".repeat(HARD_CUT - 6));
            for natural in [true, false] {
                let chunks = clauses_with(Chunker::new(natural), &input);
                assert!(chunks.iter().any(|s| s.contains(group)), "{chunks:?}");
            }
        }
    }

    #[test]
    fn natural_phrasing_keeps_whole_sentences() {
        let text = "Oui, bien sûr, je peux le faire tout de suite, sans problème. Voici le plan : d'abord, on lit; ensuite on écrit !";
        assert_eq!(
            clauses(text),
            ["Oui, bien sûr,", "je peux le faire tout de suite, sans problème.", "Voici le plan : d'abord, on lit; ensuite on écrit !"]
        );
        assert_eq!(
            natural(text),
            ["Oui, bien sûr, je peux le faire tout de suite, sans problème.", "Voici le plan : d'abord, on lit; ensuite on écrit !"]
        );
        // Mêmes protections que le mode réactif sur les points.
        assert_eq!(natural("Ça fait 3,14 € sur exemple.com. M. Dupont arrive à 10:30. Bien"),
            ["Ça fait 3,14 € sur exemple.com.", "M. Dupont arrive à 10:30.", "Bien"]);
        // Rien ne part avant la fin de phrase ; flush rend le reste intact.
        let mut c = Chunker::new(true);
        assert!(c.push("Alors, voyons : ").is_empty());
        assert_eq!(c.flush().as_deref(), Some("Alors, voyons :"));
        assert_eq!(c.flush(), None);
    }

    #[test]
    fn natural_phrasing_cuts_long_sentences_after_soft_punctuation() {
        let part = "le chat dort sur le canapé du salon depuis ce matin";
        let text = format!("{part}, {part}; {part}: {part}, {part}, {part} et voilà.");
        let out = natural(&text);
        assert!(out.len() >= 2, "{out:?}");
        assert!(out.iter().all(|s| s.len() <= HARD_CUT), "{out:?}");
        assert!(out[..out.len() - 1].iter().all(|s| s.ends_with([',', ';', ':'])), "{out:?}");
        // Aucun caractère perdu, ponctuation comprise.
        assert_eq!(out.join(" "), text);
        // Sans ponctuation faible : dernière espace, frontière de caractère.
        let mut c = Chunker::new(true);
        let out = c.push(&"éé ".repeat(120));
        assert!(!out.is_empty());
        assert!(out.iter().all(|s| s.len() <= HARD_CUT && !s.is_empty()));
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
        assert_eq!(yes_no("Yes, please!"), Some(true));
        assert_eq!(yes_no("No, cancel."), Some(false));
        for ambiguous in ["yes but wait", "yes no", "do not confirm", "oui, mais pas maintenant", "je n'ai pas dit oui"] {
            assert_eq!(yes_no(ambiguous), None, "{ambiguous}");
        }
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

    #[test]
    fn brief_noise_is_not_speech_but_a_short_word_is() {
        let silence = |ms| tone(ms, 0.0005);
        // Clic de 20 ou 40 ms, même fort, au milieu du silence.
        for click_ms in [20, 40] {
            let mut rec = silence(800);
            rec.extend(tone(click_ms, 0.4));
            rec.extend(silence(800));
            assert!(!has_speech(&rec, 16000), "clic de {click_ms} ms");
        }
        // « oui » bref et doux : 150 ms à faible gain.
        let mut rec = silence(500);
        rec.extend(tone(150, 0.01));
        rec.extend(silence(500));
        assert!(has_speech(&rec, 16000));
        // Au taux natif du micro aussi.
        let oui_48k: Vec<f32> = (0..48 * 150).map(|i| 0.01 * (i as f32 * 0.1).sin()).collect();
        assert!(has_speech(&oui_48k, 48000));
    }
}
