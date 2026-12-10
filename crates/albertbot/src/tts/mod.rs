//! Voix locales, dans le processus. Chaque moteur charge un modèle ONNX depuis
//! `models/<moteur>` et sait dire une clause. Un thread dédié garde le modèle
//! et traite les clauses dans l'ordre ; le son arrive dans la file de lecture.
pub mod kokoro;
pub mod piper;
pub mod supertonic;

use anyhow::{bail, Result};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;

use crate::audio::{resample, PlaybackQueue};

/// Un moteur de synthèse : texte → échantillons mono et leur fréquence.
pub trait Synth: Send {
    fn speak(&mut self, text: &str) -> Result<(Vec<f32>, u32)>;
}

/// Moteurs locaux : (identifiant des réglages, nom affiché).
pub const ENGINES: [(&str, &str); 3] = [("piper", "Piper"), ("kokoro", "Kokoro"), ("supertonic", "Supertonic 3")];

fn dir(engine: &str) -> PathBuf {
    crate::config::root().join("models").join(engine)
}

/// Noms des fichiers d'un dossier de `models/<engine>`, triés.
fn files(sub: &str) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir(sub)).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
    names.sort();
    names
}

/// Voix installées d'un moteur.
pub fn voices(engine: &str) -> Vec<String> {
    match engine {
        "piper" => piper::voices(),
        "kokoro" => kokoro::voices(),
        "supertonic" => supertonic::voices(),
        _ => Vec::new(),
    }
}

fn load(engine: &str, voice: &str) -> Result<Box<dyn Synth>> {
    Ok(match engine {
        "piper" => Box::new(piper::Piper::load(voice)?),
        "kokoro" => Box::new(kokoro::Kokoro::load(voice)?),
        "supertonic" => Box::new(supertonic::Supertonic::load(voice)?),
        other => bail!("moteur de voix inconnu : {other}"),
    })
}

pub struct Local {
    tx: Sender<(u64, String)>,
    /// Augmente à chaque annulation : les clauses d'une génération passée sont jetées.
    generation: Arc<AtomicU64>,
    pending: Arc<AtomicUsize>,
}

impl Local {
    /// Charge la voix et démarre son thread.
    pub fn start(engine: &str, voice: &str, queue: PlaybackQueue, device_rate: u32) -> Result<Self> {
        let mut synth = load(engine, voice)?;
        let (tx, rx) = mpsc::channel::<(u64, String)>();
        let generation = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let (current, left) = (generation.clone(), pending.clone());
        std::thread::Builder::new().name("voix".into()).spawn(move || {
            // Premier appel lent (initialisations) : fait hors conversation.
            let _ = synth.speak("bonjour");
            for (generation, text) in rx {
                if generation == current.load(Ordering::Relaxed) {
                    match synth.speak(&text) {
                        // Une annulation a pu arriver pendant la synthèse.
                        Ok((samples, rate)) if generation == current.load(Ordering::Relaxed) => {
                            let out = resample(&samples, rate, device_rate);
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

/// Contrôle réel d'un moteur, sans oreille : il dit une phrase, la
/// transcription la relit, et les mots doivent se retrouver. Affiche la
/// durée de synthèse. Demande les modèles installés (tests `#[ignore]`).
#[cfg(test)]
pub(crate) fn round_trip(synth: &mut dyn Synth) {
    const SENTENCE: &str = "Bonjour, je vérifie que la voix fonctionne correctement aujourd'hui.";
    let _ = synth.speak("bonjour").unwrap();
    let started = std::time::Instant::now();
    let (samples, rate) = synth.speak(SENTENCE).unwrap();
    let ms = started.elapsed().as_millis();
    let seconds = samples.len() as f32 / rate as f32;
    let heard = crate::stt::transcribe(&resample(&samples, rate, 16000)).unwrap().to_lowercase();
    println!("{seconds:.2} s de son en {ms} ms · relu : {heard}");
    assert!(seconds > 1.5 && seconds < 10.0, "durée anormale");
    for word in ["bonjour", "voix", "fonctionne", "correctement"] {
        assert!(heard.contains(word), "« {word} » absent de la relecture");
    }
}
