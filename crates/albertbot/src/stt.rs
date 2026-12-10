//! Transcription : parakeet TDT v3 sur CPU (mesuré : WER 6,8 %, ~200 ms, 0 VRAM).
//! Chargé une fois au démarrage (4,8 s), partagé via Mutex entre les tours.
use anyhow::Result;
use parakeet_rs::{ExecutionConfig, ParakeetTDT, TimestampMode, Transcriber};
use std::path::Path;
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

pub struct Stt {
    inner: Mutex<ParakeetTDT>,
}

impl Stt {
    /// `model_dir` = dossier models/parakeet (onnx encoder + decoder_joint + vocab.txt).
    pub fn load(model_dir: &Path) -> Result<Self> {
        let t = std::time::Instant::now();
        let config = ExecutionConfig::new().with_environment(onnx()?);
        let mut p = ParakeetTDT::from_pretrained(model_dir, Some(config))?;
        // Warmup : init paresseuse (premiers appels lents sinon).
        let _ = p.transcribe_samples(vec![0.0f32; 8000], 16000, 1, Some(TimestampMode::Sentences));
        crate::note!("[stt] parakeet chargé + warmup en {} ms", t.elapsed().as_millis());
        Ok(Self { inner: Mutex::new(p) })
    }

    /// samples 16 kHz mono f32 -> texte (trimmé).
    pub fn transcribe(&self, samples_16k: &[f32]) -> Result<String> {
        let mut p = self.inner.lock().expect("stt mutex");
        let r = p.transcribe_samples(
            samples_16k.to_vec(),
            16000,
            1,
            Some(TimestampMode::Sentences),
        )?;
        Ok(r.text.trim().to_string())
    }
}
