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
    // La version compressée d'abord : même précision mesurée, 1,7 Go de mémoire en moins.
    let Some(pack) = ["parakeet-int8", "parakeet"].into_iter().find(|id| crate::models::installed(id)) else {
        bail!("modèle de transcription absent : installez-le dans les réglages, page Installation");
    };
    let started = std::time::Instant::now();
    let dir = crate::config::root().join("models").join(pack);
    let mut model = ParakeetTDT::from_pretrained(dir, Some(ExecutionConfig::new().with_environment(onnx()?)))?;
    // Premier passage lent (initialisations) : fait ici, hors conversation.
    let _ = model.transcribe_samples(vec![0.0f32; 8000], 16000, 1, Some(TimestampMode::Sentences));
    crate::note!("[transcription] {pack} chargé en {} ms", started.elapsed().as_millis());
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Distance d'édition en mots, après minuscules et sans ponctuation.
    fn word_errors(expected: &str, heard: &str) -> (usize, usize) {
        let words = |t: &str| -> Vec<String> {
            t.to_lowercase().split(|c: char| !(c.is_alphanumeric() || c == '\'')).filter(|w| !w.is_empty()).map(str::to_string).collect()
        };
        let (a, b) = (words(expected), words(heard));
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, wa) in a.iter().enumerate() {
            let mut prev = row[0];
            row[0] = i + 1;
            for (j, wb) in b.iter().enumerate() {
                let cur = row[j + 1];
                row[j + 1] = (prev + (wa != wb) as usize).min(row[j] + 1).min(cur + 1);
                prev = cur;
            }
        }
        (row[b.len()], a.len())
    }

    #[test]
    fn word_errors_count_substitutions_insertions_and_deletions() {
        assert_eq!(word_errors("Ouvre le calculateur.", "ouvre le calculateur"), (0, 3));
        assert_eq!(word_errors("ouvre le calculateur", "ouvre la calculatrice"), (2, 3));
        assert_eq!(word_errors("lance Spotify", "lance"), (1, 2));
    }

    /// Mémoire, latence et taux d'erreur d'un modèle sur 30 phrases françaises :
    /// `ALBERTBOT_STT_DIR=<dossier> cargo test -p albertbot --release --lib stt_bench -- --ignored --nocapture`.
    #[test]
    #[ignore = "charge un modèle de transcription et lit target/fr30"]
    fn stt_bench() {
        use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
        use windows::Win32::System::Threading::GetCurrentProcess;
        let private_mb = || {
            let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
            unsafe {
                let _ = GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut _, std::mem::size_of_val(&c) as u32);
            }
            c.PrivateUsage / (1024 * 1024)
        };
        let dir = std::path::PathBuf::from(std::env::var("ALBERTBOT_STT_DIR").expect("ALBERTBOT_STT_DIR"));
        let audio = crate::config::root().join("target").join("fr30");
        let before = private_mb();
        let mut model = ParakeetTDT::from_pretrained(&dir, Some(ExecutionConfig::new().with_environment(onnx().unwrap()))).unwrap();
        let _ = model.transcribe_samples(vec![0.0f32; 8000], 16000, 1, Some(TimestampMode::Sentences));
        let memory = private_mb() - before;
        let sentences: Vec<String> = serde_json::from_str(&std::fs::read_to_string(audio.join("sentences.json")).unwrap()).unwrap();
        let (mut errors, mut words, mut ms) = (0, 0, Vec::new());
        for (i, expected) in sentences.iter().enumerate().take(30) {
            let bytes = std::fs::read(audio.join(format!("{i:02}.wav"))).unwrap();
            // WAV PCM 16 bits mono 16 kHz : en-tête de 44 octets.
            let samples: Vec<f32> = bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            let started = std::time::Instant::now();
            let heard = model.transcribe_samples(samples, 16000, 1, Some(TimestampMode::Sentences)).unwrap().text;
            ms.push(started.elapsed().as_millis());
            let (e, n) = word_errors(expected, &heard);
            if e > 0 {
                println!("  {i:02} attendu « {expected} » · entendu « {} »", heard.trim());
            }
            errors += e;
            words += n;
        }
        ms.sort();
        println!(
            "{} · mémoire +{memory} Mo · WER {:.1} % · latence moyenne {} ms, médiane {} ms, max {} ms",
            dir.display(),
            100.0 * errors as f64 / words as f64,
            ms.iter().sum::<u128>() / ms.len() as u128,
            ms[ms.len() / 2],
            ms[ms.len() - 1]
        );
    }
}
