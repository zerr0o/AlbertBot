//! Transcription locale mono 16 kHz. Un seul moteur résident, commun à
//! la dictée, aux commandes vocales et aux confirmations.
use anyhow::Result;
use parakeet_rs::{ExecutionConfig, ParakeetTDT, TimestampMode, Transcriber};
use std::path::Path;
use std::sync::Mutex;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState};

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

enum Engine {
    Parakeet(Box<ParakeetTDT>),
    Whisper(WhisperState),
}

impl Engine {
    /// Fichier GGML pour Whisper, dossier ONNX pour Parakeet.
    fn load(path: &Path) -> Result<Self> {
        if path.extension().is_some_and(|ext| ext == "bin") {
            let mut cfg = WhisperContextParameters::default();
            cfg.use_gpu(cfg!(feature = "cuda")).flash_attn(cfg!(feature = "cuda"));
            let ctx = WhisperContext::new_with_params(path, cfg)?;
            // WhisperState détient aussi le contexte. Ne pas recréer les buffers GPU à chaque phrase.
            Ok(Self::Whisper(ctx.create_state()?))
        } else {
            let cfg = ExecutionConfig::new().with_environment(onnx()?);
            Ok(Self::Parakeet(Box::new(ParakeetTDT::from_pretrained(path, Some(cfg))?)))
        }
    }

    fn transcribe(&mut self, audio: &[f32]) -> Result<String> {
        if audio.is_empty() || audio.iter().all(|s| s.abs() < 0.0001) {
            return Ok(String::new());
        }
        match self {
            Self::Parakeet(model) => {
                let result = model.transcribe_samples(audio.to_vec(), 16000, 1, Some(TimestampMode::Sentences))?;
                Ok(result.text.trim().to_owned())
            }
            Self::Whisper(state) => {
                let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
                params.set_language(Some("fr"));
                params.set_translate(false);
                params.set_no_context(true);
                params.set_no_timestamps(true);
                params.set_print_progress(false);
                params.set_print_realtime(false);
                params.set_print_timestamps(false);
                params.set_temperature_inc(0.0);
                params.set_suppress_nst(true);
                state.full(params, audio)?;
                let mut text = String::new();
                for segment in state.as_iter() {
                    let piece = segment.to_str_lossy()?;
                    // Indicateurs du décodage déjà fait : aucun calcul de modèle en plus.
                    let no_speech = segment.no_speech_probability();
                    let logprobs: Vec<f32> = (0..segment.n_tokens())
                        .filter_map(|i| segment.get_token(i))
                        .filter(|t| t.to_str_lossy().is_ok_and(|s| !is_special_token(&s)))
                        .map(|t| t.token_probability().max(1e-6).ln())
                        .collect();
                    let avg_logprob = (!logprobs.is_empty()).then(|| logprobs.iter().sum::<f32>() / logprobs.len() as f32);
                    if !is_speech_segment(no_speech, avg_logprob) {
                        crate::note!("[transcription] segment écarté (non-parole {no_speech:.2}, confiance {avg_logprob:?})");
                        continue;
                    }
                    let kept = drop_credit_sentences(&piece);
                    if kept.trim() != piece.trim() {
                        crate::note!("[transcription] générique parasite écarté");
                    }
                    text.push_str(&kept);
                    text.push(' ');
                }
                Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
            }
        }
    }
}

/// Jeton spécial de whisper.cpp (« [_BEG_] », « [_TT_42] », « <|endoftext|> ») :
/// hors moyenne de confiance.
fn is_special_token(text: &str) -> bool {
    text.starts_with("[_") || text.starts_with("<|")
}

/// Règle de Whisper (OpenAI) pour les fenêtres sans parole : forte probabilité
/// de non-parole ET texte peu sûr (log-probabilité moyenne des jetons
/// < -1). Les deux à la fois : une parole brève mais nette (« oui ») reste.
fn is_speech_segment(no_speech: f32, avg_logprob: Option<f32>) -> bool {
    const NO_SPEECH: f32 = 0.6;
    const LOGPROB: f32 = -1.0;
    !(no_speech > NO_SPEECH && avg_logprob.is_some_and(|l| l < LOGPROB))
}

/// Génériques de sous-titres appris par Whisper et ressortis sur un silence
/// ou un bruit bref. Forme normalisée (voir `normalize`).
const CREDITS: &[&str] = &[
    "sous titrage societe radio canada",
    "sous titres societe radio canada",
    "sous titrage st 501",
    "sous titres realises par la communaute d amara org",
    "sous titres realises para la communaute d amara org",
    "sous titres par la communaute d amara org",
];

/// Minuscules, sans accents, tout ce qui n'est ni lettre ni chiffre devient une espace.
fn normalize(text: &str) -> String {
    let folded: String = text
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Vrai si la phrase n'est qu'un ou plusieurs génériques, sans autre mot.
fn is_credit(sentence: &str) -> bool {
    let mut rest = normalize(sentence);
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let Some(credit) = CREDITS.iter().find(|c| rest == **c || rest.starts_with(&format!("{c} "))) else {
            return false;
        };
        rest = rest[credit.len()..].trim_start().to_owned();
    }
    true
}

/// Retire les phrases entières qui ne sont qu'un générique (segment isolé ou
/// phrase finale ajoutée sur le silence). Une mention dans une phrase reste :
/// « on a des sous-titres Société Radio-Canada qui apparaissent ».
fn drop_credit_sentences(text: &str) -> String {
    let mut out = String::new();
    let mut start = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (k, &(i, c)) in chars.iter().enumerate() {
        let end = i + c.len_utf8();
        let boundary = matches!(c, '.' | '!' | '?' | '…') && chars.get(k + 1).is_none_or(|&(_, n)| n.is_whitespace());
        if boundary || end == text.len() {
            let sentence = &text[start..end];
            if !is_credit(sentence) {
                out.push_str(sentence);
            }
            start = end;
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

static MODEL: Mutex<Option<(&'static str, Engine)>> = Mutex::new(None);

fn with_engine<T>(run: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let mut slot = MODEL.lock().expect("transcription");
    let pack = crate::models::transcription_pack(&crate::config::get().audio.transcription)?;
    let id = pack.id;
    if slot.as_ref().is_none_or(|(current, _)| *current != id) {
        *slot = None; // libérer la mémoire du précédent avant de charger le suivant
        let started = std::time::Instant::now();
        let path = if id.starts_with("whisper-") {
            crate::models::local_path(&pack.files[0])
        } else {
            crate::models::pack_dir(id)
        };
        let mut engine = Engine::load(&path)?;
        // Premier calcul (allocation des buffers) hors conversation.
        engine.transcribe(&[0.0002; 16000])?;
        crate::note!("[transcription] {id} chargé en {} ms", started.elapsed().as_millis());
        *slot = Some((id, engine));
    }
    run(&mut slot.as_mut().expect("moteur chargé").1)
}

pub fn warm() -> Result<()> {
    with_engine(|_| Ok(()))
}

pub fn transcribe(samples_16k: &[f32]) -> Result<String> {
    with_engine(|engine| engine.transcribe(samples_16k))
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
    fn isolated_subtitle_credits_are_dropped() {
        // Segments entiers vus dans les journaux, avec variantes de casse et ponctuation.
        for heard in [
            " Sous-titrage Société Radio-Canada",
            "Sous-titrage Société Radio-Canada.",
            "SOUS-TITRAGE SOCIETE RADIO-CANADA !",
            "Sous-titrage Société Radio-Canada Sous-titrage Société Radio-Canada",
            "Sous-titres réalisés par la communauté d'Amara.org",
            "Sous-titrage ST' 501",
        ] {
            assert_eq!(drop_credit_sentences(heard), "", "{heard}");
        }
        // Phrase finale ajoutée sur le silence après une vraie dictée.
        assert_eq!(drop_credit_sentences(" Envoie le rapport. Sous-titrage Société Radio-Canada."), "Envoie le rapport.");
    }

    #[test]
    fn legitimate_mentions_and_short_answers_are_kept() {
        for heard in [
            "on a des sous-titres Société Radio-Canada qui apparaissent",
            "On a des sous-titres Société Radio-Canada qui apparaissent.",
            "Sous-titrage Société Radio-Canada qui apparaît en bas.",
            "Appelle la Société Radio-Canada.",
            "Les sous-titres sont faits par Amara.org, c'est ça ?",
            "Oui.",
            "Non",
            "OK.",
            "Ouvre le fichier de M. Dupont. Merci !",
            "Ça coûte 3.14 euros…",
        ] {
            assert_eq!(drop_credit_sentences(heard), heard.split_whitespace().collect::<Vec<_>>().join(" "), "{heard}");
        }
        assert!(!is_credit(""));
        assert!(!is_credit("..."));
    }

    #[test]
    fn whisper_confidence_rule_needs_both_signals() {
        // Silence probable et texte peu sûr : écarté.
        assert!(!is_speech_segment(0.9, Some(-1.5)));
        // Parole brève mais nette, ou confiance faible sans indice de silence : gardé.
        assert!(is_speech_segment(0.9, Some(-0.2)));
        assert!(is_speech_segment(0.1, Some(-2.0)));
        assert!(is_speech_segment(0.95, None));
        assert!(is_special_token("[_BEG_]") && is_special_token("<|endoftext|>") && !is_special_token(" oui"));
    }

    #[test]
    fn word_errors_count_substitutions_insertions_and_deletions() {
        assert_eq!(word_errors("Ouvre le calculateur.", "ouvre le calculateur"), (0, 3));
        assert_eq!(word_errors("ouvre le calculateur", "ouvre la calculatrice"), (2, 3));
        assert_eq!(word_errors("lance Spotify", "lance"), (1, 2));
    }

    /// Mémoire, latence et taux d'erreur d'un modèle sur 30 phrases françaises :
    /// `ALBERTBOT_STT_DIR=<chemin absolu : fichier .bin GGML ou dossier Parakeet> cargo test -p albertbot --release --features cuda --lib stt_bench -- --ignored --nocapture`.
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
        // Mémoire GPU dédiée du seul processus de test (compteurs Windows, somme des adaptateurs).
        // Requête ponctuelle hors chronométrage ; None si les compteurs sont absents.
        let vram_mb = || -> Option<u64> {
            let pid = std::process::id();
            let script = format!(
                "(Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory | \
                 Where-Object {{ $_.Name -like 'pid_{pid}_*' }} | Measure-Object DedicatedUsage -Sum).Sum"
            );
            let out = std::process::Command::new("powershell")
                .args(["-NoProfile", "-NonInteractive", "-Command", &script])
                .output()
                .ok()?;
            let bytes: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
            Some(bytes / (1024 * 1024))
        };
        let show = |mb: Option<u64>| mb.map_or("indisponible".to_string(), |mb| format!("{mb} Mo"));
        // Chemin absolu : fichier GGML (.bin, ex. ggml-large-v3-q5_0.bin, ggml-large-v3-turbo-q5_0.bin)
        // ou dossier ONNX Parakeet.
        let path = std::path::PathBuf::from(std::env::var("ALBERTBOT_STT_DIR").expect("ALBERTBOT_STT_DIR"));
        assert!(path.is_absolute(), "ALBERTBOT_STT_DIR doit être un chemin absolu : {}", path.display());
        let is_whisper = path.extension().is_some_and(|ext| ext == "bin");
        assert!(
            if is_whisper { path.is_file() } else { path.is_dir() },
            "fichier .bin ou dossier Parakeet introuvable : {}",
            path.display()
        );
        let audio = crate::config::root().join("target").join("fr30");
        let before = private_mb();
        let mut model = Engine::load(&path).unwrap();
        model.transcribe(&[0.0002; 16000]).unwrap();
        let memory = private_mb().saturating_sub(before);
        let vram_loaded = vram_mb();
        let sentences: Vec<String> = serde_json::from_str(&std::fs::read_to_string(audio.join("sentences.json")).unwrap()).unwrap();
        let (mut errors, mut words, mut ms) = (0, 0, Vec::new());
        for (i, expected) in sentences.iter().enumerate().take(30) {
            let bytes = std::fs::read(audio.join(format!("{i:02}.wav"))).unwrap();
            // WAV PCM 16 bits mono 16 kHz : en-tête de 44 octets.
            let samples: Vec<f32> = bytes[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            let started = std::time::Instant::now();
            let heard = model.transcribe(&samples).unwrap();
            ms.push(started.elapsed().as_millis());
            let (e, n) = word_errors(expected, &heard);
            if e > 0 {
                println!("  {i:02} attendu « {expected} » · entendu « {} »", heard.trim());
            }
            errors += e;
            words += n;
        }
        // Modèle encore en mémoire après les 30 transcriptions.
        let vram_after = vram_mb();
        ms.sort();
        println!(
            "{} · RAM privée +{memory} Mo · VRAM dédiée du processus {} après chargement, {} après transcription · WER {:.1} % · latence moyenne {} ms, médiane {} ms, max {} ms",
            path.display(),
            show(vram_loaded),
            show(vram_after),
            100.0 * errors as f64 / words as f64,
            ms.iter().sum::<u128>() / ms.len() as u128,
            ms[ms.len() / 2],
            ms[ms.len() - 1]
        );
    }
}
