//! Voix locales, dans le processus. Chaque moteur charge un modèle ONNX depuis
//! `models/<moteur>` et sait dire une clause. Un thread dédié garde le modèle
//! et traite les clauses dans l'ordre ; le son arrive dans la file de lecture.
pub mod kokoro;
pub mod piper;
pub mod supertonic;

use anyhow::{bail, Result};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Arc;

use crate::audio::{resample, PlaybackQueue};
use crate::i18n::Language;

/// Un moteur de synthèse : texte → échantillons mono et leur fréquence.
pub trait Synth: Send {
    fn speak(&mut self, text: &str) -> Result<(Vec<f32>, u32)>;
}

/// Moteurs locaux : (identifiant des réglages, nom affiché).
pub const ENGINES: [(&str, &str); 3] = [("piper", "Piper"), ("kokoro", "Kokoro"), ("supertonic", "Supertonic 3")];

fn dir(engine: &str) -> PathBuf {
    crate::config::root().join("models").join(engine)
}

/// Ne pas compter les répertoires ou fichiers de taille nulle comme des voix.
fn present(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Noms des fichiers d'un dossier, triés.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| present(&e.path()))
        .map(|e| e.file_name().to_string_lossy().to_string()).collect();
    names.sort();
    names
}

/// Contrôle rapide sans hachage, compatible avec les dossiers manuels.
fn complete(dir: &Path, names: &[&str]) -> bool {
    names.iter().all(|n| present(&dir.join(n)))
}

/// Nom affiché d'un moteur.
pub fn engine_name(engine: &str) -> &str {
    ENGINES.iter().find(|e| e.0 == engine).map_or(engine, |e| e.1)
}

/// Voix installées et utilisables d'un moteur.
pub fn voices(engine: &str) -> Vec<String> {
    match engine {
        "piper" => piper::voices(),
        "kokoro" => kokoro::voices(),
        "supertonic" => supertonic::voices(),
        _ => Vec::new(),
    }
}

/// La voix lit-elle la langue sans accent ? Supertonic 3 est multilingue.
pub fn speaks(engine: &str, voice: &str, lang: Language) -> bool {
    match engine {
        "supertonic" => true,
        "kokoro" => kokoro::speaks(voice, lang),
        "piper" => piper::speaks(voice, lang),
        _ => false,
    }
}

/// Voix de la langue active : le choix enregistré s'il convient, sinon la
/// première installée de cette langue. Le choix enregistré n'est pas modifié,
/// il revient au retour à sa langue.
pub fn pick(engine: &str, chosen: &str, installed: &[String], lang: Language) -> Option<String> {
    if installed.iter().any(|v| v == chosen) && speaks(engine, chosen, lang) {
        return Some(chosen.to_string());
    }
    installed.iter().find(|v| speaks(engine, v, lang)).cloned()
}

/// Explication et action quand un moteur n'a aucune voix de la langue active.
pub fn missing_voice(engine: &str, lang: Language) -> String {
    let name = engine_name(engine);
    let fix = match (engine, lang) {
        ("kokoro", Language::Fr) => "téléchargez ff_siwis dans Réglages › Installation",
        ("kokoro", Language::En) => "download af_heart in Settings › Installation",
        (_, Language::Fr) => "ajoutez une voix fr_FR (.onnx et .onnx.json) dans models/piper",
        (_, Language::En) => "add an en_US or en_GB voice (.onnx and .onnx.json) to models/piper",
    };
    match lang {
        Language::Fr => format!("Aucune voix {name} française installée : lecture avec un accent. Pour corriger, {fix}, ou choisissez Supertonic 3."),
        Language::En => format!("No English {name} voice installed: reading with an accent. To fix it, {fix}, or choose Supertonic 3."),
    }
}

/// Voix à utiliser dans la langue active : (moteur, voix, avertissement).
/// Jamais de remplacement silencieux du service en ligne : `None`, comme sans voix.
pub(crate) fn local_choice(cfg: &crate::config::VoiceCfg, lang: Language) -> Option<(&'static str, String, Option<String>)> {
    if cfg.provider == "api" {
        return None;
    }
    choose(&cfg.provider, &cfg.voice, &ENGINES.map(|e| (e.0, voices(e.0))), lang)
}

/// Le moteur demandé s'il a une voix de la langue, sinon un autre moteur qui
/// en a une ; sinon une voix avec accent et l'explication. `installed` : voix par moteur.
pub(crate) fn choose(provider: &str, chosen: &str, installed: &[(&'static str, Vec<String>)], lang: Language) -> Option<(&'static str, String, Option<String>)> {
    let order: Vec<_> = installed.iter().filter(|e| e.0 == provider).chain(installed.iter().filter(|e| e.0 != provider)).collect();
    let saved = |engine: &str| if engine == provider { chosen } else { "" };
    order.iter().find_map(|(engine, voices)| pick(engine, saved(engine), voices, lang).map(|v| (*engine, v, None))).or_else(|| {
        let (engine, voices) = order.into_iter().find(|e| !e.1.is_empty())?;
        let voice = voices.iter().find(|v| *v == saved(engine)).unwrap_or(&voices[0]).clone();
        Some((*engine, voice, Some(missing_voice(engine, lang))))
    })
}

/// `speed` : multiplicateur absolu de vitesse, appliqué par le contrôle de
/// durée propre au moteur (la hauteur de la voix ne change pas).
pub(crate) fn load(engine: &str, voice: &str, speed: f32) -> Result<Box<dyn Synth>> {
    Ok(match engine {
        "piper" => Box::new(piper::Piper::load(voice, speed)?),
        "kokoro" => Box::new(kokoro::Kokoro::load(voice, speed)?),
        "supertonic" => Box::new(supertonic::Supertonic::load(voice, speed)?),
        other => bail!(crate::tr_fmt!("moteur de voix inconnu : {other}", "unknown voice engine: {other}")),
    })
}

/// Une clause reste à dire si sa génération est la génération en cours. Une
/// annonce d'attente survit à l'abandon de la narration : seule une annulation
/// complète (`floor`) la retire.
pub(crate) fn live(current: u64, floor: u64, generation: u64, thinking: bool) -> bool {
    if thinking { generation >= floor } else { generation == current }
}

pub struct Local {
    tx: Sender<(u64, String, bool)>,
    /// Augmente à chaque annulation : les clauses d'une génération passée sont jetées.
    generation: Arc<AtomicU64>,
    /// Plus petite génération d'annonce encore valable.
    floor: Arc<AtomicU64>,
    pending: Arc<AtomicUsize>,
    failed: Arc<AtomicBool>,
}

impl Local {
    /// Charge la voix à la vitesse `speed` et démarre son thread.
    pub fn start(engine: &str, voice: &str, speed: f32, queue: PlaybackQueue, device_rate: u32) -> Result<Self> {
        Self::spawn(load(engine, voice, speed)?, queue, device_rate)
    }

    fn spawn(mut synth: Box<dyn Synth>, queue: PlaybackQueue, device_rate: u32) -> Result<Self> {
        let (tx, rx) = mpsc::channel::<(u64, String, bool)>();
        let generation = Arc::new(AtomicU64::new(0));
        let floor = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(AtomicBool::new(false));
        let (current, lowest, left, error) = (generation.clone(), floor.clone(), pending.clone(), failed.clone());
        let alive = move |generation, thinking| live(current.load(Ordering::Acquire), lowest.load(Ordering::Acquire), generation, thinking);
        std::thread::Builder::new().name("voix".into()).spawn(move || {
            // Premier appel lent (initialisations) : fait hors conversation.
            let _ = synth.speak(crate::i18n::tr("bonjour", "hello"));
            for (generation, text, thinking) in rx {
                if alive(generation, thinking) {
                    match synth.speak(&text) {
                        // Une annulation a pu arriver pendant la synthèse.
                        Ok((samples, rate)) if alive(generation, thinking) => {
                            let out = resample(&samples, rate, device_rate);
                            let mut audio = queue.lock().expect("file de lecture");
                            if alive(generation, thinking) {
                                if out.is_empty() {
                                    if !thinking { error.store(true, Ordering::Release); }
                                } else {
                                    let id = if thinking { crate::audio::THINKING } else { generation };
                                    audio.push(id, VecDeque::from(out));
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            if !thinking && alive(generation, false) { error.store(true, Ordering::Release); }
                            crate::note!(TtsFailed);
                        }
                    }
                }
                left.fetch_sub(1, Ordering::Release);
            }
        })?;
        Ok(Self { tx, generation, floor, pending, failed })
    }

    pub fn say(&self, text: &str) { self.enqueue(text, false); }

    pub(crate) fn enqueue(&self, text: &str, thinking: bool) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self.tx.send((self.generation.load(Ordering::Relaxed), text.to_string(), thinking)).is_err() {
            if !thinking { self.failed.store(true, Ordering::Release); }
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

    pub(crate) fn reset_delivery(&self) {
        self.failed.store(false, Ordering::Release);
    }

    pub(crate) fn delivery_ok(&self) -> bool {
        !self.failed.load(Ordering::Acquire)
    }

    /// Annulation complète : annonce comprise.
    pub fn cancel(&self) {
        let next = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.floor.store(next, Ordering::Release);
    }

    /// Jette la narration demandée jusqu'ici ; l'annonce d'attente reste dite.
    pub(crate) fn drop_answer(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }

    pub fn pending(&self) -> bool {
        self.pending.load(Ordering::Acquire) > 0
    }
}

#[cfg(test)]
#[test]
fn a_long_reading_preserves_the_end_and_detects_a_missing_clause() {
    let (tx, rx) = mpsc::channel();
    let local = Local { tx, generation: Arc::new(AtomicU64::new(0)), floor: Arc::new(AtomicU64::new(0)), pending: Arc::new(AtomicUsize::new(0)), failed: Arc::new(AtomicBool::new(false)) };
    let text = format!("{}Je peux prendre le relais.", "Le logiciel a été vérifié. ".repeat(25));
    local.say_reading(&text, true);
    let clauses: Vec<_> = rx.try_iter().map(|(_, phrase, thinking)| { assert!(!thinking); phrase }).collect();
    assert!(clauses.len() > 1 && clauses.join(" ") == text);
    local.enqueue("Un instant.", true);
    assert!(rx.try_recv().unwrap().2);
    drop(rx);
    local.enqueue("Un instant.", true);
    assert!(local.delivery_ok());
    local.say_reading("Bilan indisponible.", true);
    assert!(!local.delivery_ok());
}

/// Voix simulée : chaque phrase attend le feu vert du test, comme une synthèse lente.
#[cfg(test)]
struct Gated { warm: bool, said: Sender<String>, gate: mpsc::Receiver<()> }

#[cfg(test)]
impl Synth for Gated {
    fn speak(&mut self, text: &str) -> Result<(Vec<f32>, u32)> {
        if std::mem::replace(&mut self.warm, false) { return Ok((Vec::new(), 16_000)); }
        self.said.send(text.into())?;
        self.gate.recv()?;
        Ok((vec![0.5; 4], 16_000))
    }
}

#[cfg(test)]
#[test]
fn a_quick_answer_drops_the_narration_but_never_the_announcement() {
    use crate::audio::THINKING;
    let (said, heard) = mpsc::channel();
    let (go, gate) = mpsc::channel();
    let queue = PlaybackQueue::default();
    let local = Local::spawn(Box::new(Gated { warm: true, said, gate }), queue.clone(), 16_000).unwrap();
    let settle = || {
        let start = std::time::Instant::now();
        while local.pending() { assert!(start.elapsed().as_secs() < 3, "voix bloquée"); std::thread::sleep(std::time::Duration::from_millis(2)); }
    };
    let wait = || heard.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
    local.enqueue("Je réfléchis.", true);
    local.say("Je vais regarder.");
    assert_eq!(wait(), "Je réfléchis.");
    // Narration abandonnée pendant la synthèse de l'annonce : l'annonce reste entière.
    local.drop_answer();
    go.send(()).unwrap();
    settle();
    let chunks: Vec<_> = queue.lock().unwrap().chunks.iter().map(|(id, pcm)| (*id, pcm.len())).collect();
    assert_eq!(chunks, [(THINKING, 4)]);
    assert!(local.delivery_ok());
    // La réponse suivante passe après l'annonce, dans l'ordre.
    local.say("Voici.");
    assert_eq!(wait(), "Voici.");
    go.send(()).unwrap();
    settle();
    assert_eq!(queue.lock().unwrap().chunks.len(), 2);
    // Une interruption volontaire retire aussi une annonce en cours.
    local.enqueue("Un instant.", true);
    assert_eq!(wait(), "Un instant.");
    local.cancel();
    go.send(()).unwrap();
    settle();
    assert_eq!(queue.lock().unwrap().chunks.len(), 2);
}

#[cfg(test)]
#[test]
fn only_a_full_cancel_removes_an_announcement() {
    assert!(live(3, 2, 2, true) && !live(3, 2, 2, false));
    assert!(live(3, 2, 3, false) && !live(3, 3, 2, true));
}

#[cfg(test)]
#[test]
fn the_voice_follows_the_language_without_losing_the_saved_choice() {
    let kokoro: Vec<String> = ["af_heart", "ff_siwis"].map(String::from).to_vec();
    assert_eq!(pick("kokoro", "ff_siwis", &kokoro, Language::Fr).as_deref(), Some("ff_siwis"));
    assert_eq!(pick("kokoro", "ff_siwis", &kokoro, Language::En).as_deref(), Some("af_heart"));
    assert_eq!(pick("kokoro", "af_heart", &kokoro, Language::Fr).as_deref(), Some("ff_siwis"));
    assert_eq!(pick("kokoro", "ff_siwis", &kokoro[1..], Language::En), None);
    let piper: Vec<String> = ["en_US-lessac-medium", "fr_FR-siwis-medium", "fr_FR-upmc-medium"].map(String::from).to_vec();
    assert_eq!(pick("piper", "fr_FR-upmc-medium", &piper, Language::Fr).as_deref(), Some("fr_FR-upmc-medium"));
    assert_eq!(pick("piper", "fr_FR-upmc-medium", &piper, Language::En).as_deref(), Some("en_US-lessac-medium"));
    assert_eq!(pick("supertonic", "F4", &["F1".to_string(), "F4".to_string()], Language::En).as_deref(), Some("F4"));
    for (lang, words) in [(Language::Fr, ["Kokoro française", "ff_siwis"]), (Language::En, ["English Kokoro", "af_heart"])] {
        let text = missing_voice("kokoro", lang);
        assert!(words.iter().all(|w| text.contains(w)), "{text}");
    }
    assert!(missing_voice("piper", Language::En).contains("en_US"));
}

#[cfg(test)]
#[test]
fn only_complete_voices_are_listed() {
    let root = std::env::temp_dir().join(format!("albertbot-tts-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
    std::fs::create_dir(&root).unwrap();
    let touch = |path: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"sample").unwrap();
    };
    for f in ["piper/fr_FR-a.onnx", "piper/fr_FR-a.onnx.json", "piper/fr_FR-b.onnx", "kokoro/voices/ff_siwis.bin", "kokoro/model.onnx", "supertonic/voice_styles/F1.json"] {
        touch(f);
    }
    std::fs::write(root.join("piper/fr_FR-b.onnx.json"), b"").unwrap();
    std::fs::create_dir(root.join("kokoro/voices/empty.bin")).unwrap();
    assert_eq!(piper::voices_in(&root.join("piper")), ["fr_FR-a"]);
    assert!(kokoro::voices_in(&root.join("kokoro")).is_empty() && supertonic::voices_in(&root.join("supertonic")).is_empty());
    touch("kokoro/tokenizer.json");
    for f in ["tts.json", "unicode_indexer.json", "duration_predictor.onnx", "text_encoder.onnx", "vector_estimator.onnx"] {
        touch(&format!("supertonic/{f}"));
    }
    assert_eq!(kokoro::voices_in(&root.join("kokoro")), ["ff_siwis"]);
    assert!(supertonic::voices_in(&root.join("supertonic")).is_empty());
    touch("supertonic/vocoder.onnx");
    assert_eq!(supertonic::voices_in(&root.join("supertonic")), ["F1"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(test)]
#[test]
fn the_choice_prefers_the_engine_then_the_language_then_an_accent() {
    let list = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let all = [("piper", list(&["en_US-lessac-medium"])), ("kokoro", list(&["af_heart", "ff_siwis"])), ("supertonic", list(&[]))];
    assert_eq!(choose("kokoro", "af_heart", &all, Language::En), Some(("kokoro", "af_heart".to_string(), None)));
    assert_eq!(choose("piper", "en_US-lessac-medium", &all, Language::Fr), Some(("kokoro", "ff_siwis".to_string(), None)));
    let english = [("piper", list(&["en_US-a", "en_US-b"])), ("kokoro", list(&["af_heart"])), ("supertonic", list(&[]))];
    let (engine, voice, note) = choose("piper", "en_US-b", &english, Language::Fr).unwrap();
    assert_eq!((engine, voice.as_str()), ("piper", "en_US-b"));
    assert_eq!(note, Some(missing_voice("piper", Language::Fr)));
    assert_eq!(choose("supertonic", "F1", &english, Language::Fr).unwrap().0, "piper");
    assert_eq!(choose("piper", "x", &[("piper", Vec::new())], Language::Fr), None);
    let api = crate::config::VoiceCfg { provider: "api".into(), ..Default::default() };
    assert_eq!(local_choice(&api, Language::Fr), None);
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
