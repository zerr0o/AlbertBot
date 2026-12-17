//! Voix Supertonic 3 (Supertone, ONNX, 31 langues) : le texte est lu
//! caractère par caractère (pas de phonétisation), puis quatre modèles
//! s'enchaînent : durée, encodage du texte, débruitage itératif (flow
//! matching) d'un bruit gaussien, vocodeur. Sortie à 44,1 kHz.
//! Portage de `py/helper.py` de https://github.com/supertone-inc/supertonic.
//! Fichiers dans `models/supertonic` : les quatre `.onnx`, `tts.json`,
//! `unicode_indexer.json`, `voice_styles/<voix>.json`.
use anyhow::{Context, Result};
use parakeet_rs::ort::{self, session::Session, value::Tensor};
use serde_json::Value;

use super::Synth;
use crate::i18n::Language;

/// Pas de débruitage : 8 par défaut chez Supertone ; plus = plus net mais plus lent.
const STEPS: usize = 8;
/// Vitesse de parole par défaut chez Supertone.
pub const DEFAULT_SPEED: f32 = 1.05;

/// Balise de langue attendue par le modèle.
fn tag(lang: Language) -> &'static str {
    match lang {
        Language::Fr => "fr",
        Language::En => "en",
    }
}

pub struct Supertonic {
    duration: Session,
    encoder: Session,
    estimator: Session,
    vocoder: Session,
    /// Point de code unicode → identifiant (-1 : caractère inconnu).
    indexer: Vec<i64>,
    /// Styles de la voix : (forme, valeurs) pour le texte et pour la durée.
    style_ttl: (Vec<usize>, Vec<f32>),
    style_dp: (Vec<usize>, Vec<f32>),
    sample_rate: u32,
    /// Échantillons par trame latente (base_chunk_size × chunk_compress_factor).
    chunk: usize,
    /// Canaux latents (latent_dim × chunk_compress_factor).
    channels: usize,
    rng: u64,
    /// Vitesse de parole : divise la durée prédite (1,05 par défaut).
    speed: f32,
    /// Langue active au chargement ; un changement de langue recharge la voix.
    lang: Language,
}

fn json(path: &std::path::Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).with_context(|| crate::tr_fmt!("{} illisible", "{} unreadable", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

/// Style d'une voix : `{"dims": [...], "data": [[[...]]]}` aplati.
fn style(v: &Value) -> Result<(Vec<usize>, Vec<f32>)> {
    fn flatten(v: &Value, out: &mut Vec<f32>) {
        match v {
            Value::Array(items) => items.iter().for_each(|i| flatten(i, out)),
            other => out.extend(other.as_f64().map(|x| x as f32)),
        }
    }
    let dims = v["dims"].as_array().context(crate::i18n::tr("style sans dimensions", "style without dimensions"))?.iter().filter_map(|d| d.as_u64().map(|d| d as usize)).collect();
    let mut data = Vec::new();
    flatten(&v["data"], &mut data);
    Ok((dims, data))
}

/// Décomposition NFKD (API Windows) : les accents deviennent des caractères
/// combinants, seuls connus de l'index du modèle.
fn nfkd(text: &str) -> String {
    use windows::Win32::Globalization::{NormalizationKD, NormalizeString};
    let src: Vec<u16> = text.encode_utf16().collect();
    if src.is_empty() {
        return String::new();
    }
    // La décomposition peut allonger le texte : on réessaie avec la taille demandée.
    let mut size = src.len() * 3;
    for _ in 0..3 {
        let mut dst = vec![0u16; size];
        let n = unsafe { NormalizeString(NormalizationKD, &src, Some(&mut dst)) };
        if n > 0 {
            return String::from_utf16_lossy(&dst[..n as usize]);
        }
        size = unsafe { NormalizeString(NormalizationKD, &src, None) }.max(0) as usize * 2 + 16;
    }
    text.to_string()
}

/// Nettoyage du texte, comme `_preprocess_text` de la référence, puis balise de langue.
fn preprocess(text: &str, lang: Language) -> String {
    let emoji = |c: char| {
        matches!(c as u32, 0x1F600..=0x1F64F | 0x1F300..=0x1F5FF | 0x1F680..=0x1F6FF | 0x1F700..=0x1FAFF | 0x2600..=0x27BF | 0x1F1E6..=0x1F1FF)
    };
    let mut text: String = nfkd(text)
        .chars()
        .filter(|&c| !emoji(c) && !matches!(c, '♥' | '☆' | '♡' | '©' | '\\'))
        .map(|c| match c {
            '–' | '‑' | '—' => '-',
            '_' | '[' | ']' | '|' | '/' | '#' | '→' | '←' => ' ',
            '\u{201C}' | '\u{201D}' => '"',
            '\u{2018}' | '\u{2019}' | '´' | '`' => '\'',
            c => c,
        })
        .collect();
    for (from, to) in [("@", " at "), ("e.g.,", "for example, "), ("i.e.,", "that is, ")] {
        text = text.replace(from, to);
    }
    for p in [",", ".", "!", "?", ";", ":", "'"] {
        text = text.replace(&format!(" {p}"), p);
    }
    for q in ["\"", "'"] {
        while text.contains(&q.repeat(2)) {
            text = text.replace(&q.repeat(2), q);
        }
    }
    let mut text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.ends_with(|c| ".!?;:,'\")]}…。」』】〉》›»".contains(c)) {
        text.push('.');
    }
    let tag = tag(lang);
    format!("<{tag}>{text}</{tag}>")
}

/// Ralentissement maximal du débit adaptatif (8 %) : modéré, jamais d'accélération.
const MAX_SLOWDOWN: f32 = 0.08;

/// Débit effectif : vitesse utilisateur (défaut si invalide) un peu ralentie
/// quand la phrase est dense en heures, prix, nombres ou énumérations. Seule la
/// durée prédite change : texte, ponctuation et phonèmes restent intacts, et
/// l'audio ne peut que s'allonger, donc rien n'est tronqué en plus.
fn effective_speed(speed: f32, text: &str) -> f32 {
    let speed = if speed.is_finite() && speed > 0.0 { speed } else { DEFAULT_SPEED };
    speed * (1.0 - MAX_SLOWDOWN * density(text))
}

/// Densité d'information de 0 à 1 : part des mots portant un chiffre, une unité
/// d'heure ou de prix, plus les séparateurs d'une énumération (dès deux).
fn density(text: &str) -> f32 {
    // Pas de « am »/« pm » : « I am » ralentirait ; « 3 pm » est déjà compté par le chiffre.
    const UNITS: [&str; 20] = [
        "h", "heure", "heures", "min", "minute", "minutes", "€", "euro", "euros", "centime", "centimes", "$", "£", "dollar", "dollars", "cent", "cents",
        "%", "pourcent", "percent",
    ];
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return 0.0;
    }
    let dense = words
        .iter()
        .filter(|w| {
            let w = w.trim_matches(|c: char| !c.is_alphanumeric() && !"€$£%".contains(c)).to_lowercase();
            w.chars().any(|c| c.is_ascii_digit() || "€$£%".contains(c)) || UNITS.contains(&w.as_str()) || w == "o'clock"
        })
        .count();
    let separators = words.iter().filter(|w| w.ends_with([',', ';'])).count();
    let list = if separators >= 2 { separators } else { 0 };
    // Une phrase à moitié dense atteint déjà le ralentissement maximal.
    ((dense + list) as f32 * 2.0 / words.len() as f32).min(1.0)
}

/// Identifiants des caractères ; les inconnus de l'index sont omis.
fn text_ids(indexer: &[i64], text: &str) -> Vec<i64> {
    text.chars().filter_map(|c| indexer.get(c as usize).copied()).filter(|&i| i >= 0).collect()
}

impl Supertonic {
    pub fn load(voice: &str, speed: f32) -> Result<Self> {
        let dir = super::dir("supertonic");
        let cfg = json(&dir.join("tts.json"))?;
        let get = |a: &str, b: &str| cfg[a][b].as_u64().map(|v| v as usize).with_context(|| crate::tr_fmt!("tts.json : {a}.{b} absent", "tts.json: {a}.{b} missing"));
        let compress = get("ttl", "chunk_compress_factor")?;
        let indexer = json(&dir.join("unicode_indexer.json"))?
            .as_array()
            .context(crate::i18n::tr("unicode_indexer.json invalide", "invalid unicode_indexer.json"))?
            .iter()
            .map(|v| v.as_i64().unwrap_or(-1))
            .collect();
        let voice_style = json(&dir.join("voice_styles").join(format!("{voice}.json"))).with_context(|| crate::tr_fmt!("voix Supertonic {voice} introuvable", "Supertonic voice {voice} not found"))?;
        let session = |name: &str| -> Result<Session> {
            Ok(Session::builder(&crate::stt::onnx()?)?.commit_from_file(dir.join(name)).with_context(|| crate::tr_fmt!("chargement de models/supertonic/{name}", "loading models/supertonic/{name}"))?)
        };
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        Ok(Self {
            duration: session("duration_predictor.onnx")?,
            encoder: session("text_encoder.onnx")?,
            estimator: session("vector_estimator.onnx")?,
            vocoder: session("vocoder.onnx")?,
            indexer,
            style_ttl: style(&voice_style["style_ttl"])?,
            style_dp: style(&voice_style["style_dp"])?,
            sample_rate: get("ae", "sample_rate")? as u32,
            chunk: get("ae", "base_chunk_size")? * compress,
            channels: get("ttl", "latent_dim")? * compress,
            rng: seed | 1,
            speed,
            lang: crate::i18n::language(),
        })
    }

    /// Tirage gaussien (xorshift + Box-Muller) : le bruit de départ du débruitage.
    fn gauss(&mut self) -> f32 {
        let mut uniform = || {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            ((self.rng >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        };
        let (u, v) = (uniform(), uniform());
        ((-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()) as f32
    }
}

fn tensor(t: &(Vec<usize>, Vec<f32>)) -> Result<Tensor<f32>> {
    Ok(Tensor::<f32>::from_array((t.0.clone(), t.1.clone().into_boxed_slice()))?)
}

impl Synth for Supertonic {
    fn speak(&mut self, text: &str) -> Result<(Vec<f32>, u32)> {
        let ids = text_ids(&self.indexer, &preprocess(text, self.lang));
        let n = ids.len();
        let ids = || Tensor::<i64>::from_array(([1, n], ids.clone().into_boxed_slice()));
        let text_mask = || Tensor::<f32>::from_array(([1, 1, n], vec![1.0f32; n].into_boxed_slice()));

        let outputs = self.duration.run(ort::inputs![
            "text_ids" => ids()?,
            "style_dp" => tensor(&self.style_dp)?,
            "text_mask" => text_mask()?,
        ])?;
        let seconds = outputs[0].try_extract_tensor::<f32>()?.1[0] / effective_speed(self.speed, text);
        drop(outputs);

        let outputs = self.encoder.run(ort::inputs![
            "text_ids" => ids()?,
            "style_ttl" => tensor(&self.style_ttl)?,
            "text_mask" => text_mask()?,
        ])?;
        let (shape, emb) = outputs[0].try_extract_tensor::<f32>()?;
        let text_emb = Tensor::<f32>::from_array((shape.to_vec(), emb.to_vec().into_boxed_slice()))?;
        drop(outputs);

        // Une seule phrase : le masque latent est plein, le bruit couvre toute la durée.
        let wav_len = (seconds * self.sample_rate as f32) as usize;
        let frames = wav_len.div_ceil(self.chunk).max(1);
        let mut latent: Vec<f32> = (0..self.channels * frames).map(|_| self.gauss()).collect();
        let shape = [1, self.channels, frames];
        for step in 0..STEPS {
            let outputs = self.estimator.run(ort::inputs![
                "noisy_latent" => Tensor::<f32>::from_array((shape, latent.into_boxed_slice()))?,
                "text_emb" => &text_emb,
                "style_ttl" => tensor(&self.style_ttl)?,
                "text_mask" => text_mask()?,
                "latent_mask" => Tensor::<f32>::from_array(([1, 1, frames], vec![1.0f32; frames].into_boxed_slice()))?,
                "current_step" => Tensor::<f32>::from_array(([1], vec![step as f32].into_boxed_slice()))?,
                "total_step" => Tensor::<f32>::from_array(([1], vec![STEPS as f32].into_boxed_slice()))?,
            ])?;
            latent = outputs[0].try_extract_tensor::<f32>()?.1.to_vec();
        }

        let outputs = self.vocoder.run(ort::inputs!["latent" => Tensor::<f32>::from_array((shape, latent.into_boxed_slice()))?])?;
        let (_, wav) = outputs[0].try_extract_tensor::<f32>()?;
        Ok((tail(wav.to_vec(), wav_len, self.sample_rate), self.sample_rate))
    }
}

/// Seuil audible (-60 dBFS), le même que le jalon de lecture.
const AUDIBLE: f32 = 0.001;

/// Le vocodeur rend des trames entières et la durée prédite peut tomber avant
/// la fin de la dernière syllabe, surtout sur une phrase courte. On garde la
/// durée prédite, prolongée jusqu'au dernier son audible de la trame, puis
/// une extinction de 10 ms au lieu d'une coupure nette.
fn tail(mut wav: Vec<f32>, predicted: usize, rate: u32) -> Vec<f32> {
    let fade = rate as usize / 100;
    let heard = wav.iter().rposition(|s| s.abs() >= AUDIBLE).map_or(0, |i| i + 1);
    let end = heard.saturating_add(fade).max(predicted).min(wav.len());
    wav.truncate(end);
    let n = fade.min(end);
    for (i, s) in wav[end - n..].iter_mut().enumerate() {
        *s *= (n - 1 - i) as f32 / n as f32;
    }
    wav
}

/// Voix installées : fichiers `.json` de `models/supertonic/voice_styles`, si les réseaux et réglages sont là.
pub fn voices() -> Vec<String> {
    voices_in(&super::dir("supertonic"))
}

pub(super) fn voices_in(dir: &std::path::Path) -> Vec<String> {
    const FILES: [&str; 6] = ["tts.json", "unicode_indexer.json", "duration_predictor.onnx", "text_encoder.onnx", "vector_estimator.onnx", "vocoder.onnx"];
    if !super::complete(dir, &FILES) {
        return Vec::new();
    }
    super::files(&dir.join("voice_styles")).into_iter().filter_map(|f| f.strip_suffix(".json").map(str::to_string)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_decomposed_cleaned_and_tagged() {
        assert_eq!(preprocess("  Ça  va — bien ?", Language::Fr), "<fr>C\u{327}a va - bien?</fr>");
        assert_eq!(preprocess("l’été", Language::Fr), "<fr>l'e\u{301}te\u{301}.</fr>");
        assert_eq!(preprocess("It’s  fine — e.g., now", Language::En), "<en>It's fine - for example, now.</en>");
    }

    #[test]
    fn unknown_characters_are_skipped() {
        let mut indexer = vec![-1i64; 128];
        indexer['a' as usize] = 5;
        indexer['b' as usize] = 6;
        assert_eq!(text_ids(&indexer, "a?b\u{1F600}"), [5, 6]);
    }

    #[test]
    fn plain_sentences_keep_user_speed() {
        assert_eq!(effective_speed(1.3, "Bonjour, comment vas-tu aujourd'hui ?"), 1.3);
        assert_eq!(effective_speed(0.8, "What a lovely day!"), 0.8);
        assert_eq!(effective_speed(1.0, ""), 1.0);
    }

    #[test]
    fn dense_sentences_slow_down_moderately() {
        for (speed, text) in [
            (1.05, "Le train part à 14h30 et coûte 12,50 €."),
            (1.05, "Rendez-vous à dix-huit heures trente, pour vingt euros ?"),
            (1.2, "Il faut du pain, du lait, des œufs et du beurre !"),
            (0.9, "It costs $12.50 at 3 pm."),
            (1.0, "14h30"),
        ] {
            let s = effective_speed(speed, text);
            assert!(s < speed && s >= speed * (1.0 - MAX_SLOWDOWN), "{text} : {s}");
        }
        // Plus c'est dense, plus c'est posé ; la vitesse utilisateur reste proportionnelle.
        assert!(effective_speed(1.0, "À 9h, 12h, 15h et 18h.") < effective_speed(1.0, "Je passe vers 9h demain matin avec toi."));
        assert_eq!(effective_speed(2.0, "À 9h.") / effective_speed(1.0, "À 9h."), 2.0);
    }

    #[test]
    fn decimal_comma_and_single_comma_are_not_lists() {
        assert_eq!(density("Oui, je viens."), 0.0);
        assert_eq!(density("I am sure it is fine."), 0.0);
        // « 12,50 » est un seul nombre, pas une énumération.
        assert_eq!(density("Il reste 12,50 en caisse ce soir."), 2.0 / 7.0);
    }

    #[test]
    fn invalid_user_speed_falls_back_to_default() {
        for speed in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(effective_speed(speed, "Bonjour."), DEFAULT_SPEED);
        }
    }

    #[test]
    fn question_and_exclamation_marks_are_kept() {
        assert_eq!(preprocess("Il est 14h30 ?", Language::Fr), "<fr>Il est 14h30?</fr>");
        assert_eq!(preprocess("Ça coûte 12,50 € !", Language::Fr), "<fr>C\u{327}a cou\u{302}te 12,50 €!</fr>");
        assert_eq!(preprocess("Vraiment ?!", Language::Fr), "<fr>Vraiment?!</fr>");
        assert_eq!(preprocess("du pain, du lait, des œufs", Language::Fr), "<fr>du pain, du lait, des œufs.</fr>");
    }

    #[test]
    fn the_last_syllable_survives_the_predicted_duration() {
        let rate = 1000;
        // Durée prédite 50, voix audible jusqu'à 70, trame rendue jusqu'à 100.
        let wav: Vec<f32> = (0..100).map(|i| if i < 70 { 0.5 } else { 0.0 }).collect();
        let out = tail(wav.clone(), 50, rate);
        assert_eq!(out.len(), 80);
        assert!(out[..70].iter().all(|s| *s == 0.5));
        assert_eq!(*out.last().unwrap(), 0.0);
        // Silence après la durée prédite : rien n'est ajouté, la fin s'éteint quand même.
        let short: Vec<f32> = (0..100).map(|i| if i < 20 { 0.5 } else { 0.0 }).collect();
        assert_eq!(tail(short, 50, rate).len(), 50);
        // Voix jusqu'au bout de la trame : tout est gardé, extinction sans clic.
        let full = tail(vec![0.5; 100], 50, rate);
        assert_eq!(full.len(), 100);
        assert!(full[..90].iter().all(|s| *s == 0.5) && full[99] == 0.0);
        assert!(full[90..].windows(2).all(|w| w[1] <= w[0]));
        assert!(tail(Vec::new(), 50, rate).is_empty());
    }

    #[test]
    #[ignore = "charge le modèle de voix de la machine"]
    fn supertonic_live() {
        super::super::round_trip(&mut Supertonic::load("F1", DEFAULT_SPEED).unwrap());
    }
}
