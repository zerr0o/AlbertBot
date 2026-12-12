//! Voix Kokoro (82 M de paramètres, ONNX) : phonèmes par espeak-ng, puis un
//! modèle qui prend aussi un vecteur de style propre à la voix. Sortie à 24 kHz.
//! Fichiers dans `models/kokoro` : `model.onnx`, `tokenizer.json`, `voices/<voix>.bin`.
use anyhow::{Context, Result};
use parakeet_rs::ort::{self, session::Session, value::Tensor};
use std::collections::HashMap;

use super::Synth;

const SAMPLE_RATE: u32 = 24000;
const STYLE_DIM: usize = 256;
/// Le modèle accepte 512 symboles, dont un blanc au début et un à la fin.
const MAX_TOKENS: usize = 510;

pub struct Kokoro {
    session: Session,
    /// Symbole phonétique → identifiant.
    vocab: HashMap<char, i64>,
    /// Un vecteur de style par longueur de phrase (en symboles).
    styles: Vec<f32>,
    /// Voix espeak-ng de la langue, déduite du nom de la voix.
    language: &'static str,
    /// Entrée `speed` du modèle : 1,0 = vitesse de la voix.
    speed: f32,
}

/// Langue d'une voix Kokoro, donnée par sa première lettre (`ff_siwis` = français).
fn language(voice: &str) -> &'static str {
    match voice.chars().next() {
        Some('f') => "fr",
        Some('e') => "es",
        Some('i') => "it",
        Some('p') => "pt-br",
        Some('b') => "en-gb",
        _ => "en-us",
    }
}

fn token_ids(vocab: &HashMap<char, i64>, phonemes: &str) -> Vec<i64> {
    phonemes.chars().filter_map(|c| vocab.get(&c).copied()).take(MAX_TOKENS).collect()
}

impl Kokoro {
    pub fn load(voice: &str, speed: f32) -> Result<Self> {
        let dir = super::dir("kokoro");
        let tokenizer: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("tokenizer.json")).context("models/kokoro/tokenizer.json illisible")?,
        )?;
        let vocab = tokenizer["model"]["vocab"]
            .as_object()
            .context("vocabulaire de Kokoro introuvable")?
            .iter()
            .filter_map(|(k, v)| Some((k.chars().next()?, v.as_i64()?)))
            .collect();
        let bytes = std::fs::read(dir.join("voices").join(format!("{voice}.bin"))).with_context(|| format!("voix Kokoro {voice} introuvable"))?;
        let styles = bytes.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let session = Session::builder(&crate::stt::onnx()?)?.commit_from_file(dir.join("model.onnx")).context("chargement de models/kokoro/model.onnx")?;
        Ok(Self { session, vocab, styles, language: language(voice), speed })
    }
}

impl Synth for Kokoro {
    fn speak(&mut self, text: &str) -> Result<(Vec<f32>, u32)> {
        let phonemes = espeak_rs::text_to_phonemes(text, self.language, None)
            .map_err(|e| anyhow::anyhow!("phonétisation : {e}"))?
            .join(" ");
        let tokens = token_ids(&self.vocab, &phonemes);
        let last = self.styles.len() / STYLE_DIM - 1;
        let row = tokens.len().min(last) * STYLE_DIM;
        let style = self.styles[row..row + STYLE_DIM].to_vec();
        let ids: Vec<i64> = std::iter::once(0).chain(tokens).chain([0]).collect();
        let n = ids.len();
        let outputs = self.session.run(ort::inputs![
            "input_ids" => Tensor::<i64>::from_array(([1, n], ids.into_boxed_slice()))?,
            "style" => Tensor::<f32>::from_array(([1, STYLE_DIM], style.into_boxed_slice()))?,
            "speed" => Tensor::<f32>::from_array(([1], vec![self.speed].into_boxed_slice()))?,
        ])?;
        let (_, audio) = outputs[0].try_extract_tensor::<f32>()?;
        Ok((audio.to_vec(), SAMPLE_RATE))
    }
}

/// Voix installées : fichiers `.bin` de `models/kokoro/voices`.
pub fn voices() -> Vec<String> {
    super::files("kokoro/voices").into_iter().filter_map(|f| f.strip_suffix(".bin").map(str::to_string)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_skip_unknown_symbols_and_language_follows_the_voice_name() {
        let vocab: HashMap<char, i64> = [('b', 44), ('ɔ', 76), (' ', 16)].into_iter().collect();
        assert_eq!(token_ids(&vocab, "bɔ? b"), [44, 76, 16, 44]);
        assert_eq!(language("ff_siwis"), "fr");
        assert_eq!(language("af_heart"), "en-us");
    }

    #[test]
    #[ignore = "charge le modèle de voix de la machine"]
    fn kokoro_live() {
        super::super::round_trip(&mut Kokoro::load("ff_siwis", 1.0).unwrap());
    }
}
