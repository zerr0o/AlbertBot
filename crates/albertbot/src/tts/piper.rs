//! Voix Piper : phonèmes par espeak-ng, puis modèle VITS au format ONNX.
//! Très rapide et légère ; timbre plus synthétique que les autres moteurs.
use anyhow::{Context, Result};
use parakeet_rs::ort::{self, session::Session, value::Tensor};
use serde::Deserialize;
use std::collections::HashMap;

use super::Synth;
use crate::i18n::Language;

#[derive(Deserialize)]
struct Config {
    audio: Audio,
    espeak: Espeak,
    inference: Inference,
    #[serde(default)]
    num_speakers: u32,
    /// Phonème → identifiants. Les clés de plusieurs caractères (diphtongues
    /// d'autres langues) ne servent pas : la phonétisation est lue caractère par caractère.
    phoneme_id_map: HashMap<String, Vec<i64>>,
}
#[derive(Deserialize)]
struct Audio {
    sample_rate: u32,
}
#[derive(Deserialize)]
struct Espeak {
    voice: String,
}
#[derive(Deserialize)]
struct Inference {
    noise_scale: f32,
    length_scale: f32,
    noise_w: f32,
}

/// Suite d'identifiants attendue par le modèle : début, puis chaque phonème
/// suivi d'un blanc, puis fin.
fn phoneme_ids(map: &HashMap<String, Vec<i64>>, phonemes: &str) -> Vec<i64> {
    let id = |key: &str| map.get(key).and_then(|v| v.first()).copied();
    let pad = id("_").unwrap_or(0);
    let mut ids = vec![id("^").unwrap_or(0)];
    let mut buf = [0u8; 4];
    for ch in phonemes.chars() {
        if let Some(i) = id(ch.encode_utf8(&mut buf)) {
            ids.extend([i, pad]);
        }
    }
    ids.push(id("$").unwrap_or(0));
    ids
}

/// Code de langue du nom de voix Piper (`fr_FR-siwis-medium`).
fn code(lang: Language) -> &'static str {
    match lang {
        Language::Fr => "fr",
        Language::En => "en",
    }
}

pub(super) fn speaks(voice: &str, lang: Language) -> bool {
    voice.to_ascii_lowercase().starts_with(code(lang))
}

/// Phonétisation de la langue active : celle du modèle s'il la parle, sinon la
/// langue active (lecture avec accent plutôt qu'un texte anglais lu en phonèmes français).
fn espeak_voice(model: &str, lang: Language) -> String {
    if speaks(model, lang) { model.to_string() } else if lang == Language::En { "en-us".into() } else { "fr".into() }
}

pub struct Piper {
    session: Session,
    config: Config,
    /// Voix espeak-ng retenue pour la langue active.
    espeak: String,
    /// Multiplicateur de vitesse : divise `length_scale` (durée des phonèmes).
    speed: f32,
}

impl Piper {
    /// Charge `models/piper/<voice>.onnx` et son fichier `.onnx.json`.
    /// `speed` : 1,0 = vitesse de la voix ; 1,2 = 20 % plus rapide.
    pub fn load(voice: &str, speed: f32) -> Result<Self> {
        let onnx = &super::dir("piper").join(format!("{voice}.onnx"));
        let json = onnx.with_extension("onnx.json");
        let config: Config = serde_json::from_str(
            &std::fs::read_to_string(&json).with_context(|| crate::tr_fmt!("{} illisible", "{} unreadable", json.display()))?,
        )
        .context(crate::i18n::tr("réglages de la voix invalides", "invalid voice settings"))?;
        let session = Session::builder(&crate::stt::onnx()?)?
            .commit_from_file(onnx)
            .with_context(|| crate::tr_fmt!("chargement de {}", "loading {}", onnx.display()))?;
        let espeak = espeak_voice(&config.espeak.voice, crate::i18n::language());
        Ok(Self { session, config, espeak, speed })
    }
}

impl Synth for Piper {
    fn speak(&mut self, text: &str) -> Result<(Vec<f32>, u32)> {
        let phonemes = espeak_rs::text_to_phonemes(text, &self.espeak, None)
            .map_err(|e| anyhow::anyhow!(crate::tr_fmt!("phonétisation : {e}", "phonemization: {e}")))?
            .join(" ");
        let ids = phoneme_ids(&self.config.phoneme_id_map, &phonemes);
        let n = ids.len();
        let inf = &self.config.inference;
        let input = Tensor::<i64>::from_array(([1, n], ids.into_boxed_slice()))?;
        let lengths = Tensor::<i64>::from_array(([1], vec![n as i64].into_boxed_slice()))?;
        let scales = Tensor::<f32>::from_array(([3], vec![inf.noise_scale, inf.length_scale / self.speed, inf.noise_w].into_boxed_slice()))?;
        let outputs = if self.config.num_speakers > 1 {
            let speaker = Tensor::<i64>::from_array(([1], vec![0i64].into_boxed_slice()))?;
            self.session.run(ort::inputs![input, lengths, scales, speaker])?
        } else {
            self.session.run(ort::inputs![input, lengths, scales])?
        };
        let (_, audio) = outputs[0].try_extract_tensor::<f32>()?;
        Ok((audio.to_vec(), self.config.audio.sample_rate))
    }
}

/// Voix installées : modèles `.onnx` de `models/piper` accompagnés de leur `.onnx.json`.
pub fn voices() -> Vec<String> {
    voices_in(&super::dir("piper"))
}

pub(super) fn voices_in(dir: &std::path::Path) -> Vec<String> {
    let names = super::files(dir);
    names.iter().filter_map(|f| f.strip_suffix(".onnx")).filter(|v| names.contains(&format!("{v}.onnx.json"))).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phonemes_are_framed_and_padded_and_unknown_ones_skipped() {
        let map: HashMap<String, Vec<i64>> =
            [("^", 1), ("$", 2), ("_", 0), ("b", 10), ("ɔ̃", 99), ("ɔ", 11)].into_iter().map(|(k, v)| (k.to_string(), vec![v])).collect();
        assert_eq!(phoneme_ids(&map, "bɔ?"), [1, 10, 0, 11, 0, 2]);
    }

    #[test]
    fn phonemes_follow_the_active_language() {
        for (lang, fr_model, en_model) in [(Language::Fr, "fr", "fr"), (Language::En, "en-us", "en-gb")] {
            assert_eq!(espeak_voice("fr", lang), fr_model);
            assert_eq!(espeak_voice("en-gb", lang), en_model);
        }
        assert!(speaks("en_US-lessac-medium", Language::En) && !speaks("en_US-lessac-medium", Language::Fr));
        assert!(speaks("fr_FR-siwis-medium", Language::Fr));
    }

    #[test]
    #[ignore = "charge le modèle de voix de la machine"]
    fn piper_live() {
        super::super::round_trip(&mut Piper::load("fr_FR-siwis-medium", 1.0).unwrap());
    }
}
