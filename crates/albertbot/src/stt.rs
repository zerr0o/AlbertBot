//! Transcription : parakeet TDT v3 sur CPU (mesuré : WER 6,8 %, ~200 ms, 0 VRAM).
//! Le modèle se charge à la première demande (quelques secondes) et reste en
//! mémoire. S'il n'est pas installé, la transcription échoue avec un message
//! clair : l'application tourne quand même, le temps de le télécharger.
use anyhow::{bail, Result};
use parakeet_rs::{ExecutionConfig, ParakeetTDT, TimestampMode, Transcriber};
use std::sync::Mutex;

/// Environnement ONNX Runtime du processus. Il n'y en a qu'un : la
/// transcription et la voix le partagent.
pub fn onnx() -> Result<parakeet_rs::ort::environment::Environment> {
    static ENV: Mutex<Option<parakeet_rs::ort::environment::Environment>> = Mutex::new(None);
    let mut env = ENV.lock().expect("onnx");
    if env.is_none() {
        *env = Some(parakeet_rs::ort::init().build()?);
    }
    Ok(env.clone().expect("environnement créé"))
}

static MODEL: Mutex<Option<ParakeetTDT>> = Mutex::new(None);

fn load() -> Result<ParakeetTDT> {
    if !crate::models::installed("parakeet") {
        bail!("modèle de transcription absent : installez-le dans les réglages, page Installation");
    }
    let started = std::time::Instant::now();
    let dir = crate::config::root().join("models").join("parakeet");
    let mut model = ParakeetTDT::from_pretrained(dir, Some(ExecutionConfig::new().with_environment(onnx()?)))?;
    // Premier passage lent (initialisations) : fait ici, hors conversation.
    let _ = model.transcribe_samples(vec![0.0f32; 8000], 16000, 1, Some(TimestampMode::Sentences));
    crate::note!("[transcription] modèle chargé en {} ms", started.elapsed().as_millis());
    Ok(model)
}

/// Charge le modèle s'il ne l'est pas encore. À appeler en arrière-plan au
/// démarrage et après une installation, pour que la première demande soit rapide.
pub fn warm() -> Result<()> {
    let mut slot = MODEL.lock().expect("transcription");
    if slot.is_none() {
        *slot = Some(load()?);
    }
    Ok(())
}

/// Échantillons mono 16 kHz → texte.
pub fn transcribe(samples_16k: &[f32]) -> Result<String> {
    warm()?;
    let mut slot = MODEL.lock().expect("transcription");
    let model = slot.as_mut().expect("modèle chargé");
    let result = model.transcribe_samples(samples_16k.to_vec(), 16000, 1, Some(TimestampMode::Sentences))?;
    Ok(result.text.trim().to_string())
}
