//! Transcription locale mono 16 kHz. Un seul moteur résident, commun à
//! la dictée, aux commandes vocales et aux confirmations.
use anyhow::Result;
use parakeet_rs::{ExecutionConfig, ParakeetTDT, TimestampMode, Transcriber};
use std::path::Path;
use std::sync::Mutex;
use tokio::sync::oneshot;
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
            // WhisperState détient aussi le contexte. Ne pas recréer les buffers GPU à chaque phrase.
            let whisper = |gpu: bool| -> Result<WhisperState> {
                let mut cfg = WhisperContextParameters::default();
                cfg.use_gpu(gpu).flash_attn(gpu);
                Ok(WhisperContext::new_with_params(path, cfg)?.create_state()?)
            };
            // Échec d'init GPU (mémoire, pilote) : repli CPU.
            let state = if crate::cuda::available() {
                whisper(true).or_else(|_| {
                    crate::cuda::fallback();
                    whisper(false)
                })
            } else { whisper(false) }?;
            Ok(Self::Whisper(state))
        } else {
            let cfg = ExecutionConfig::new().with_environment(onnx()?);
            Ok(Self::Parakeet(Box::new(ParakeetTDT::from_pretrained(path, Some(cfg))?)))
        }
    }

    fn transcribe(&mut self, audio: &[f32]) -> Result<String> {
        self.decode(audio, None)
    }

    fn decode(&mut self, audio: &[f32], live: Option<&oneshot::Sender<String>>) -> Result<String> {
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
                params.set_language(Some(crate::i18n::language().code()));
                params.set_translate(false);
                params.set_no_context(true);
                params.set_no_timestamps(true);
                params.set_print_progress(false);
                params.set_print_realtime(false);
                params.set_print_timestamps(false);
                params.set_temperature_inc(0.0);
                params.set_suppress_nst(true);
                if let Some(tx) = live {
                    // 384 trames de 20 ms suffisent aux six dernières secondes.
                    // Ne pas calculer les 30 s de contexte de la passe finale.
                    params.set_audio_ctx(384);
                    params.set_single_segment(true);
                    // `full` appelle le rappel de façon synchrone et n'en garde
                    // pas le pointeur. Le Sender reste emprunté jusqu'au retour.
                    unsafe {
                        params.set_abort_callback(Some(preview_cancelled));
                        params.set_abort_callback_user_data(std::ptr::from_ref(tx).cast_mut().cast());
                    }
                }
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
                        if live.is_none() {
                            crate::note!("[transcription] segment écarté (non-parole {no_speech:.2}, confiance {avg_logprob:?})");
                        }
                        continue;
                    }
                    let kept = drop_credit_sentences(&piece);
                    if live.is_none() && kept.trim() != piece.trim() {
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

fn with_engine<T>(requested: Option<&'static crate::models::Pack>, run: impl FnOnce(&mut Engine) -> Result<T>) -> Result<T> {
    let mut slot = MODEL.lock().expect("transcription");
    let pack = match requested {
        Some(p) => {
            // La sélection a pu changer pendant l'attente de MODEL. Ne jamais
            // déloger un moteur récent, ni résoudre « auto » une seconde fois.
            anyhow::ensure!(matches!(status(p.id), Some(Load::Preparing | Load::Slow)), load_error());
            p
        }
        None => crate::models::transcription_pack(&crate::config::get().audio.transcription)?,
    };
    let id = pack.id;
    if slot.as_ref().is_none_or(|(current, _)| *current != id) {
        *slot = None; // libérer la mémoire du précédent avant de charger le suivant
        let path = if id.starts_with("whisper-") {
            crate::models::local_path(&pack.files[0])
        } else {
            crate::models::pack_dir(id)
        };
        let mut engine = Engine::load(&path)?;
        // Whisper sur CPU décode une fenêtre complète même sur une seconde de
        // silence. Ne pas faire attendre la première vraie demande derrière ce calcul.
        if !matches!(engine, Engine::Whisper(_)) || crate::cuda::available() {
            engine.transcribe(&[0.0002; 16000])?;
        }
        *slot = Some((id, engine));
    }
    run(&mut slot.as_mut().expect("moteur chargé").1)
}

pub fn warm() -> Result<()> {
    with_engine(None, |_| Ok(()))
}

pub fn transcribe(samples_16k: &[f32]) -> Result<String> {
    with_engine(None, |engine| engine.transcribe(samples_16k))
}

/// Le bandeau et les réglages ne prennent jamais le verrou du moteur natif.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Load { Preparing, Slow, Loaded, Failed }

struct Preparation {
    id: &'static str,
    started: std::time::Instant,
    result: tokio::sync::oneshot::Receiver<bool>,
    state: Load,
}

impl Preparation {
    fn start(pack: &'static crate::models::Pack, load: impl FnOnce(&'static crate::models::Pack) -> Result<()> + Send + 'static) -> Self {
        let (tx, result) = tokio::sync::oneshot::channel();
        tokio::task::spawn_blocking(move || {
            if !tx.is_closed() { let _ = tx.send(load(pack).is_ok()); }
        });
        Self { id: pack.id, started: std::time::Instant::now(), result, state: Load::Preparing }
    }

    /// Un signal de lenteur n'annule pas un appel natif déjà en cours.
    fn advance(&mut self, elapsed: std::time::Duration) -> Option<Load> {
        use tokio::sync::oneshot::error::TryRecvError;
        if matches!(self.state, Load::Loaded | Load::Failed) { return None; }
        self.state = match self.result.try_recv() {
            Ok(true) => Load::Loaded,
            Ok(false) | Err(TryRecvError::Closed) => Load::Failed,
            Err(TryRecvError::Empty) if self.state == Load::Preparing && elapsed.as_secs() >= 30 => Load::Slow,
            _ => return None,
        };
        Some(self.state)
    }
}

// Remplacer le récepteur écarte les résultats d'un choix précédent, même si
// le chargement précédent est encore dans le code natif sous le verrou MODEL.
static PREPARATION: Mutex<Option<Preparation>> = Mutex::new(None);

pub(crate) fn prepare(pack: Option<&'static crate::models::Pack>) {
    let mut current = PREPARATION.lock().expect("préparation");
    if current.as_ref().is_some_and(|p| Some(p.id) == pack.map(|p| p.id) && p.state != Load::Failed) { return; }
    *current = pack.map(|p| Preparation::start(p, |requested| with_engine(Some(requested), |_| Ok(()))));
}

pub(crate) fn status(id: &str) -> Option<Load> {
    PREPARATION.lock().expect("préparation").as_ref().filter(|p| p.id == id).map(|p| p.state)
}

/// Les enregistrements interactifs utilisent uniquement le moteur préparé.
/// Une vérification de fichier ou un transfert en cours ne doit pas provoquer
/// le chargement d'un autre modèle au milieu d'une phrase.
pub(crate) fn loaded() -> Option<&'static str> {
    PREPARATION.lock().expect("préparation").as_ref().filter(|p| p.state == Load::Loaded).map(|p| p.id)
}

/// Le relâchement, l’annulation ou la fin de phrase ferme le récepteur.
unsafe extern "C" fn preview_cancelled(data: *mut std::ffi::c_void) -> bool {
    // Voir Engine::decode : lecture seule, sans rappel de Whisper.
    unsafe { &*data.cast::<oneshot::Sender<String>>() }.is_closed()
}

fn usable(id: &str) -> bool {
    loaded() == Some(id) && !matches!(crate::models::state(id), crate::models::State::Failed(_) | crate::models::State::Missing)
}

/// Facultatif : ni chargement ni attente derrière une transcription prioritaire.
/// Parakeet ne permet pas d'interrompre un appel natif ; l'extrait est borné en amont.
pub(crate) fn try_preview(samples: &[f32], tx: &oneshot::Sender<String>) -> Option<String> {
    let mut slot = MODEL.try_lock().ok()?;
    let (id, engine) = slot.as_mut()?;
    if tx.is_closed() || !usable(id) { return None; }
    engine.decode(samples, Some(tx)).ok()
}

pub(crate) fn transcribe_loaded(samples: &[f32], stopped: impl Fn() -> bool) -> Result<String> {
    // Ne pas faire la queue derrière un chargement potentiellement très long.
    let requested = loaded().ok_or_else(|| anyhow::anyhow!(load_error()))?;
    let mut slot = MODEL.lock().expect("transcription");
    // Le tour a pu être annulé pendant qu'une autre transcription occupait le moteur.
    if stopped() { return Ok(String::new()); }
    let (id, engine) = slot.as_mut().ok_or_else(|| anyhow::anyhow!(load_error()))?;
    anyhow::ensure!(*id == requested && usable(id), load_error());
    engine.transcribe(samples)
}

pub(crate) fn advance() -> Option<(&'static str, Load, u128)> {
    let mut current = PREPARATION.lock().expect("préparation");
    let p = current.as_mut()?;
    let elapsed = p.started.elapsed();
    Some((p.id, p.advance(elapsed)?, elapsed.as_millis()))
}

pub(crate) fn load_error() -> &'static str {
    crate::i18n::tr("Transcription indisponible. Vérifiez le lot dans Installation ou choisissez Parakeet, puis cliquez sur Appliquer.",
                    "Speech recognition unavailable. Check the pack in Installation or select Parakeet, then click Apply.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_decode_skips_a_busy_engine_and_observes_receiver_cancellation() {
        let (tx, rx) = oneshot::channel();
        let _busy = MODEL.lock().unwrap();
        assert!(try_preview(&[0.2], &tx).is_none());
        let ptr = std::ptr::from_ref(&tx).cast_mut().cast();
        assert!(!unsafe { preview_cancelled(ptr) });
        drop(rx);
        assert!(unsafe { preview_cancelled(ptr) });
    }

    #[test]
    fn speech_is_rejected_before_touching_an_unprepared_engine() {
        // Aucun modèle chargé dans les tests synthétiques. Ne pas attendre le
        // verrou de calcul ni lancer le décodeur si la préparation n'est pas finie.
        assert_eq!(loaded(), None);
        assert!(transcribe_loaded(&[0.2], || panic!("accessed native path")).is_err());
    }

    #[tokio::test]
    async fn prepare_loads_the_exact_pack_it_reports() {
        for id in ["whisper-large-v3-turbo-q5", "parakeet-int8"] {
            let pack = crate::models::pack(id).unwrap();
            let mut work = Preparation::start(pack, move |requested| {
                assert!(std::ptr::eq(pack, requested));
                Ok(())
            });
            assert_eq!(work.id, id);
            assert!((&mut work.result).await.unwrap());
        }
    }

    #[tokio::test]
    async fn pending_native_load_does_not_block_and_can_be_superseded() {
        use std::time::Duration;
        let (release, wait) = std::sync::mpsc::channel();
        let mut previous = Preparation::start(crate::models::pack("whisper-medium").unwrap(), move |_| {
            wait.recv()?;
            anyhow::bail!("late failure")
        });
        assert_eq!(previous.advance(Duration::ZERO), None);
        assert_eq!(previous.advance(Duration::from_secs(30)), Some(Load::Slow));
        assert_eq!(previous.advance(Duration::from_secs(31)), None);
        let mut current = Preparation::start(crate::models::pack("parakeet-int8").unwrap(), |_| Ok(()));
        drop(previous);
        let _ = release.send(());
        // La boucle réelle fait try_recv ; ici attendre seulement l'opération factice terminée.
        let ok = (&mut current.result).await.unwrap();
        assert!(ok);
        assert_eq!(current.id, "parakeet-int8");
    }

    #[test]
    fn delayed_native_load_reports_once_and_failure_can_be_retried() {
        use std::time::{Duration, Instant};
        for (result, expected) in [(Some(true), Load::Loaded), (Some(false), Load::Failed), (None, Load::Failed)] {
            let (send, receive) = tokio::sync::oneshot::channel();
            let mut p = Preparation { id: "whisper-medium", started: Instant::now(), result: receive, state: Load::Slow };
            if let Some(ok) = result { send.send(ok).unwrap(); } else { drop(send); }
            assert_eq!(p.advance(Duration::from_secs(40)), Some(expected));
            assert_eq!(p.advance(Duration::from_secs(41)), None);
        }
    }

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
