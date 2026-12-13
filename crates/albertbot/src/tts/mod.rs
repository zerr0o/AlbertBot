//! Voix locales, dans le processus. Chaque moteur charge un modèle ONNX depuis
//! `models/<moteur>` et sait dire une clause. Un thread dédié garde le modèle
//! et traite les clauses dans l'ordre ; le son arrive dans la file de lecture.
pub mod kokoro;
pub mod piper;
pub mod supertonic;

use anyhow::{bail, Result};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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

/// `speed` : multiplicateur absolu de vitesse, appliqué par le contrôle de
/// durée propre au moteur (la hauteur de la voix ne change pas).
pub(crate) fn load(engine: &str, voice: &str, speed: f32) -> Result<Box<dyn Synth>> {
    Ok(match engine {
        "piper" => Box::new(piper::Piper::load(voice, speed)?),
        "kokoro" => Box::new(kokoro::Kokoro::load(voice, speed)?),
        "supertonic" => Box::new(supertonic::Supertonic::load(voice, speed)?),
        other => bail!("moteur de voix inconnu : {other}"),
    })
}

pub struct Local {
    tx: Sender<(u64, String)>,
    /// Augmente à chaque annulation : les clauses d'une génération passée sont jetées.
    generation: Arc<AtomicU64>,
    pending: Arc<AtomicUsize>,
    failed: Arc<AtomicBool>,
}

impl Local {
    /// Charge la voix à la vitesse `speed` et démarre son thread.
    pub fn start(engine: &str, voice: &str, speed: f32, queue: PlaybackQueue, device_rate: u32) -> Result<Self> {
        let mut synth = load(engine, voice, speed)?;
        let (tx, rx) = mpsc::channel::<(u64, String)>();
        let generation = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let (current, left, error) = (generation.clone(), pending.clone(), failed.clone());
        std::thread::Builder::new().name("voix".into()).spawn(move || {
            // Premier appel lent (initialisations) : fait hors conversation.
            let _ = synth.speak("bonjour");
            for (generation, text) in rx {
                if generation == current.load(Ordering::Relaxed) {
                    match synth.speak(&text) {
                        // Une annulation a pu arriver pendant la synthèse.
                        Ok((samples, rate)) if generation == current.load(Ordering::Relaxed) => {
                            let out = resample(&samples, rate, device_rate);
                            let mut audio = queue.lock().expect("file de lecture");
                            if generation == current.load(Ordering::Acquire) {
                                if out.is_empty() { error.store(true, Ordering::Release); }
                                else { audio.push_back((generation, VecDeque::from(out))); }
                            }
                        }
                        Ok(_) => {}
                        Err(e) => {
                            if generation == current.load(Ordering::Acquire) { error.store(true, Ordering::Release); }
                            crate::note!("[voix] synthèse impossible : {e:#}");
                        }
                    }
                }
                left.fetch_sub(1, Ordering::Release);
            }
        })?;
        Ok(Self { tx, generation, pending, failed })
    }

    pub fn say(&self, text: &str) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self.tx.send((self.generation.load(Ordering::Relaxed), text.to_string())).is_err() {
            self.failed.store(true, Ordering::Release);
            self.pending.fetch_sub(1, Ordering::Release);
        }
    }

    /// Un seul accusé pour tout le lot, même si plusieurs phrases sont
    /// nécessaires pour respecter la taille d'entrée des voix locales.
    pub(crate) fn say_reading(&self, text: &str, natural: bool) {
        self.failed.store(false, Ordering::Release);
        let mut chunker = crate::speech::Chunker::new(natural);
        for clause in chunker.push(text).into_iter().chain(chunker.flush()) {
            self.say(&clause);
        }
    }

    pub(crate) fn delivery_ok(&self) -> bool {
        !self.failed.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }
}

#[cfg(test)]
#[test]
fn a_long_reading_preserves_the_end_and_detects_a_missing_clause() {
    let (tx, rx) = mpsc::channel();
    let local = Local { tx, generation: Arc::new(AtomicU64::new(0)), pending: Arc::new(AtomicUsize::new(0)), failed: Arc::new(AtomicBool::new(false)) };
    let text = format!("{}Je peux prendre le relais.", "Le logiciel a été vérifié. ".repeat(25));
    local.say_reading(&text, true);
    let clauses: Vec<_> = rx.try_iter().map(|(_, phrase)| phrase).collect();
    assert!(clauses.len() > 1 && clauses.join(" ") == text);
    drop(rx);
    local.say_reading("Bilan indisponible.", true);
    assert!(!local.delivery_ok());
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

/// Vérifie la vitesse native sans jouer de son. La durée des phonèmes
/// n'est pas linéaire et Piper introduit du bruit : comparer des médianes.
#[test]
#[ignore = "charge les modèles de voix de la machine"]
fn local_speed_bench() {
    const SENTENCE: &str = "Bonjour, je vérifie que la vitesse de la voix se règle correctement aujourd'hui.";
    for (engine, name) in ENGINES {
        let installed = voices(engine);
        let voice = installed.iter().find(|v| v.as_str() == "F4").or_else(|| installed.first()).expect("voix installée");
        let mut seconds = [0f32; 3];
        for (slot, speed) in [0.85f32, 1.0, 1.20].into_iter().enumerate() {
            let mut synth = load(engine, voice, speed).unwrap();
            let mut times = [0f32; 5];
            for time in &mut times {
                let (samples, rate) = synth.speak(SENTENCE).unwrap();
                *time = samples.len() as f32 / rate as f32;
            }
            times.sort_by(f32::total_cmp);
            seconds[slot] = times[2];
            println!("{name} {voice} ×{speed:.2} : médiane {:.2} s de son", seconds[slot]);
        }
        assert!(seconds[0] > seconds[1] && seconds[1] > seconds[2] && seconds[2] > 0., "{name} : {seconds:?}");
    }
}

#[cfg(test)]
mod memory {
    /// Mémoire privée du processus, en Mo.
    fn private_mb() -> u64 {
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
        unsafe {
            let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut _, std::mem::size_of_val(&c) as u32);
        }
        (c.PrivateUsage / (1024 * 1024)) as u64
    }

    /// Mémoire de chaque modèle chargé :
    /// `cargo test -p albertbot --lib memory_live -- --ignored --nocapture`.
    #[test]
    #[ignore = "charge tous les modèles de la machine"]
    fn memory_live() {
        let mut last = private_mb();
        let mut step = |name: &str| {
            let now = private_mb();
            println!("{name:<24} +{:>5} Mo  (total {now} Mo)", now - last);
            last = now;
        };
        step("départ");
        crate::stt::warm().unwrap();
        step("transcription parakeet");
        let mut piper = super::piper::Piper::load("fr_FR-siwis-medium", 1.0).unwrap();
        let _ = super::Synth::speak(&mut piper, "bonjour").unwrap();
        step("voix piper");
        let mut kokoro = super::kokoro::Kokoro::load("ff_siwis", 1.0).unwrap();
        let _ = super::Synth::speak(&mut kokoro, "bonjour").unwrap();
        step("voix kokoro");
        let mut supertonic = super::supertonic::Supertonic::load("F4", super::supertonic::DEFAULT_SPEED).unwrap();
        let _ = super::Synth::speak(&mut supertonic, "bonjour").unwrap();
        step("voix supertonic");
    }
}
