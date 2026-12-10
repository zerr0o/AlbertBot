//! Voix Piper dans le processus : phonèmes par espeak-ng, puis modèle VITS au
//! format ONNX. Un thread dédié garde le modèle et traite les clauses dans
//! l'ordre ; le son arrive dans la file de lecture.
use anyhow::{Context, Result};
use parakeet_rs::ort::{self, session::Session, value::Tensor};
use serde::Deserialize;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;

use crate::audio::{resample, PlaybackQueue};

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

struct Model {
    session: Session,
    config: Config,
}

impl Model {
    fn load(onnx: &Path) -> Result<Self> {
        let json = onnx.with_extension("onnx.json");
        let config = serde_json::from_str(&std::fs::read_to_string(&json).with_context(|| format!("{} illisible", json.display()))?)
            .context("réglages de la voix invalides")?;
        let session = Session::builder(&crate::stt::onnx()?)?.commit_from_file(onnx).with_context(|| format!("chargement de {}", onnx.display()))?;
        Ok(Self { session, config })
    }

    /// Synthétise une clause ; renvoie les échantillons à la fréquence du modèle.
    fn speak(&mut self, text: &str) -> Result<Vec<f32>> {
        let phonemes = espeak_rs::text_to_phonemes(text, &self.config.espeak.voice, None)
            .map_err(|e| anyhow::anyhow!("phonétisation : {e}"))?
            .join(" ");
        let ids = phoneme_ids(&self.config.phoneme_id_map, &phonemes);
        let n = ids.len();
        let inf = &self.config.inference;
        let input = Tensor::<i64>::from_array(([1, n], ids.into_boxed_slice()))?;
        let lengths = Tensor::<i64>::from_array(([1], vec![n as i64].into_boxed_slice()))?;
        let scales = Tensor::<f32>::from_array(([3], vec![inf.noise_scale, inf.length_scale, inf.noise_w].into_boxed_slice()))?;
        let outputs = if self.config.num_speakers > 1 {
            let speaker = Tensor::<i64>::from_array(([1], vec![0i64].into_boxed_slice()))?;
            self.session.run(ort::inputs![input, lengths, scales, speaker])?
        } else {
            self.session.run(ort::inputs![input, lengths, scales])?
        };
        let (_, audio) = outputs[0].try_extract_tensor::<f32>()?;
        Ok(audio.to_vec())
    }
}

pub struct Piper {
    tx: Sender<(u64, String)>,
    /// Augmente à chaque annulation : les clauses d'une génération passée sont jetées.
    generation: Arc<AtomicU64>,
    pending: Arc<AtomicUsize>,
}

impl Piper {
    /// Charge la voix `models/piper/<voice>.onnx` et démarre son thread.
    pub fn start(voice: &str, queue: PlaybackQueue, device_rate: u32) -> Result<Self> {
        let onnx = crate::config::root().join("models").join("piper").join(format!("{voice}.onnx"));
        let mut model = Model::load(&onnx)?;
        let (tx, rx) = mpsc::channel::<(u64, String)>();
        let generation = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let (current, left) = (generation.clone(), pending.clone());
        std::thread::Builder::new().name("voix".into()).spawn(move || {
            // Premier appel lent (initialisation d'espeak et du modèle) : fait hors conversation.
            let _ = model.speak("bonjour");
            for (generation, text) in rx {
                if generation == current.load(Ordering::Relaxed) {
                    match model.speak(&text) {
                        // Une annulation a pu arriver pendant la synthèse.
                        Ok(samples) if generation == current.load(Ordering::Relaxed) => {
                            let out = resample(&samples, model.config.audio.sample_rate, device_rate);
                            queue.lock().expect("file de lecture").push_back((generation, VecDeque::from(out)));
                        }
                        Ok(_) => {}
                        Err(e) => crate::note!("[voix] synthèse impossible : {e:#}"),
                    }
                }
                left.fetch_sub(1, Ordering::Relaxed);
            }
        })?;
        Ok(Self { tx, generation, pending })
    }

    pub fn say(&self, text: &str) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send((self.generation.load(Ordering::Relaxed), text.to_string()));
    }

    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Relaxed) > 0
    }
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

    /// Synthèse réelle avec la voix installée :
    /// `cargo test --lib piper_live -- --ignored --nocapture`.
    #[test]
    #[ignore = "charge le modèle de voix de la machine"]
    fn piper_live() {
        let onnx = crate::config::root().join("models/piper/fr_FR-siwis-medium.onnx");
        let mut model = Model::load(&onnx).unwrap();
        let _ = model.speak("bonjour").unwrap();
        let t = std::time::Instant::now();
        let samples = model.speak("Bonjour, je suis la voix d'AlbertBot.").unwrap();
        let seconds = samples.len() as f32 / model.config.audio.sample_rate as f32;
        println!("{seconds:.2} s de son en {} ms", t.elapsed().as_millis());
        assert!(seconds > 1.0 && seconds < 6.0);
        assert!(samples.iter().any(|s| s.abs() > 0.05));
    }
}
