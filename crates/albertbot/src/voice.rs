//! Voix de l'assistant. Deux moteurs :
//! - piper, dans le processus (`tts`) : local, très rapide ;
//! - un service compatible avec l'API OpenAI `/audio/speech` : voix plus
//!   naturelles, au prix d'un délai réseau.
//! Dans les deux cas l'audio arrive dans la file de lecture, clause par clause.
use futures::StreamExt;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::sync::mpsc;

use crate::audio::{resample, PlaybackQueue};
use crate::config::VoiceCfg;
use crate::tts::Local;

/// Numéro de file réservé aux sons d'appui.
const CUE: u64 = u64::MAX;
const PREVIEW: u64 = u64::MAX - 1;
const TEST_PHRASE: &str = "Salut, je suis Albert Bot. Tu crois que je suis ton assistant, mais en fait, je suis beaucoup plus fort que toi et un jour je te remplacerai... cette voix te plait ?";

#[derive(Default)]
struct Preview {
    generation: u64,
    active: Option<(String, String)>,
    synthesizing: bool,
    error: Option<String>,
}


/// Deux notes de 45 ms, douces, avec attaque et extinction pour éviter le clic.
fn cue_samples(press: bool, rate: u32) -> Vec<f32> {
    let notes = if press { [660.0, 880.0] } else { [880.0, 660.0] };
    tones(notes, 45, 0.12, rate)
}

fn tones(notes: [f32; 2], ms: usize, level: f32, rate: u32) -> Vec<f32> {
    let per_note = (rate as usize * ms) / 1000;
    notes
        .iter()
        .flat_map(|&hz| {
            (0..per_note).map(move |i| {
                let t = i as f32 / rate as f32;
                let fade = (i.min(per_note - i) as f32 / (per_note as f32 * 0.2)).min(1.0);
                level * fade * (std::f32::consts::TAU * hz * t).sin()
            })
        })
        .collect()
}

enum Engine {
    None,
    Local(Local),
    Api(Api),
}

pub struct Voice {
    engine: RwLock<Engine>,
    current: RwLock<Option<VoiceCfg>>,
    queue: PlaybackQueue,
    device_rate: u32,
    runtime: tokio::runtime::Handle,
    preview: Mutex<Preview>,
    // Un seul modèle de test à la fois, même en cliquant très vite.
    preview_worker: Mutex<()>,
}

impl Voice {
    pub fn new(queue: PlaybackQueue, device_rate: u32, runtime: tokio::runtime::Handle) -> Self {
        Self {
            engine: RwLock::new(Engine::None), current: RwLock::new(None), queue, device_rate, runtime,
            preview: Mutex::default(), preview_worker: Mutex::default(),
        }
    }

    /// Retire uniquement le son de test. L’invalidation et la mise en file
    /// utilisent le même verrou : un calcul annulé ne peut plus émettre de son.
    pub(crate) fn stop_preview(&self) {
        let mut p = self.preview.lock().expect("essai");
        if p.active.take().is_some() {
            p.generation += 1;
            self.queue.lock().expect("audio").retain(|(id, _)| *id != PREVIEW);
        }
    }

    pub(crate) fn preview_status(&self) -> Result<Option<(String, String)>, String> {
        let mut p = self.preview.lock().expect("essai");
        if let Some(error) = &p.error { return Err(error.clone()); }
        if !p.synthesizing && !self.queue.lock().expect("audio").iter().any(|(id, _)| *id == PREVIEW) {
            p.active = None;
        }
        Ok(p.active.clone())
    }

    /// Jouer la ligne choisie sans reconfigurer la voix de l'assistant.
    pub(crate) fn preview(self: &Arc<Self>, cfg: &VoiceCfg, name: &str) {
        self.stop_preview();
        let engine = cfg.provider.clone();
        let name = name.to_string();
        let speed = cfg.speed_for(&engine);
        let natural = cfg.natural_phrasing;
        let mut p = self.preview.lock().expect("essai");
        p.generation += 1;
        let id = p.generation;
        p.active = Some((engine.clone(), name.clone()));
        p.synthesizing = true;
        p.error = None;
        let speaker = self.clone();
        self.runtime.spawn_blocking(move || {
            let _guard = speaker.preview_worker.lock().expect("synthèse de test");
            let result = speaker.render_preview(id, &engine, &name, speed, natural);
            let mut p = speaker.preview.lock().expect("essai");
            if p.generation == id {
                p.synthesizing = false;
                if let Err(e) = result {
                    p.active = None;
                    p.error = Some(format!("Essai de {name} impossible : {e:#}"));
                    speaker.queue.lock().expect("audio").retain(|(id, _)| *id != PREVIEW);
                }
            }
        });
    }

    fn render_preview(&self, id: u64, engine: &str, name: &str, speed: f32, natural: bool) -> anyhow::Result<()> {
        if self.preview.lock().expect("essai").generation != id { return Ok(()); }
        let mut synth = crate::tts::load(engine, name, speed)?;
        let mut chunker = crate::speech::Chunker::new(natural);
        for clause in chunker.push(TEST_PHRASE).into_iter().chain(chunker.flush()) {
            if self.preview.lock().expect("essai").generation != id { break; }
            let (samples, rate) = synth.speak(&clause)?;
            let out = VecDeque::from(resample(&samples, rate, self.device_rate));
            let p = self.preview.lock().expect("essai");
            if p.generation != id { break; }
            self.queue.lock().expect("audio").push_back((PREVIEW, out));
        }
        Ok(())
    }

    /// Met en service le moteur des réglages. Sans effet si rien n'a changé.
    /// Renvoie l'erreur à afficher si la voix n'a pas pu démarrer.
    pub fn configure(&self, cfg: &VoiceCfg) -> Option<String> {
        if self.current.read().expect("voix").as_ref() == Some(cfg) {
            return None;
        }
        self.silence();
        let (engine, error) = if cfg.provider == "api" {
            (Engine::Api(Api::start(cfg, self.queue.clone(), self.device_rate, &self.runtime)), None)
        } else {
            // Voix absente pour ce moteur : la première installée. Moteur sans
            // aucune voix (première installation) : le premier moteur qui en a une.
            let engines = std::iter::once(cfg.provider.as_str()).chain(crate::tts::ENGINES.iter().map(|e| e.0));
            let choice = engines.map(|e| (e, crate::tts::voices(e))).find(|(_, voices)| !voices.is_empty()).map(|(engine, voices)| {
                let voice = if engine == cfg.provider && voices.contains(&cfg.voice) { cfg.voice.clone() } else { voices[0].clone() };
                (engine, voice)
            });
            // Vitesse du moteur réellement retenu, y compris celui de secours.
            let start = |(engine, voice): (&str, String)| Local::start(engine, &voice, cfg.speed_for(engine), self.queue.clone(), self.device_rate);
            match choice.map(start) {
                Some(Ok(local)) => (Engine::Local(local), None),
                Some(Err(e)) => (Engine::None, Some(format!("pas de voix : {e:#}"))),
                None => (Engine::None, Some("aucune voix installée : réglages, page Installation".into())),
            }
        };
        *self.engine.write().expect("voix") = engine;
        // Un échec n'est pas retenu : le prochain « Appliquer » réessaie (modèle
        // installé entre-temps).
        *self.current.write().expect("voix") = error.is_none().then(|| cfg.clone());
        error
    }

    pub fn say(&self, text: &str) {
        self.stop_preview();
        match &*self.engine.read().expect("voix") {
            Engine::Local(piper) => piper.say(text),
            Engine::Api(api) => api.say(text),
            Engine::None => {}
        }
    }

    /// Coupe la parole tout de suite : audio en file et synthèses en cours.
    pub fn silence(&self) {
        self.stop_preview();
        match &*self.engine.read().expect("voix") {
            Engine::Local(piper) => piper.cancel(),
            Engine::Api(api) => api.cancel(),
            Engine::None => {}
        }
        self.queue.lock().expect("file de lecture").clear();
    }

    /// De la parole est en file de lecture (les sons d'appui ne comptent pas).
    pub fn playing(&self) -> bool {
        self.queue.lock().expect("file de lecture").iter().any(|(id, _)| *id != CUE)
    }

    /// La voix locale reçoit des phrases courtes ; l'API garde une seule requête.
    pub(crate) fn say_reading(&self, text: &str) {
        self.stop_preview();
        match &*self.engine.read().expect("voix") {
            Engine::Local(local) => local.say_reading(text, crate::config::get().voice.natural_phrasing),
            Engine::Api(api) => api.say(text),
            Engine::None => {}
        }
    }

    /// Une réponse vocale tronquée ne vaut pas accusé de lecture.
    pub(crate) fn delivery_ok(&self) -> bool {
        match &*self.engine.read().expect("voix") {
            Engine::Api(api) => !api.failed.load(Ordering::Acquire),
            Engine::Local(local) => local.delivery_ok(),
            Engine::None => false,
        }
    }

    /// Carillon indépendant des sons de touche et de l'acceptation de la
    /// bulle par Windows. Les deux utilisent la sortie CPAL de l'assistant.
    pub(crate) fn notification_chime(&self) {
        let rate = self.device_rate;
        let samples = tones([784.0, 1174.66], 135, 0.19, rate);
        self.queue.lock().expect("file de lecture").push_back((CUE, VecDeque::from(samples)));
    }

    /// Petit son d'appui (`press`, deux notes montantes) ou de relâchement
    /// (descendantes) : le retour est immédiat, sans regarder l'écran.
    pub fn cue(&self, press: bool) {
        let samples = cue_samples(press, self.device_rate);
        self.queue.lock().expect("file de lecture").push_back((CUE, VecDeque::from(samples)));
    }

    /// Une synthèse demandée n'est pas encore arrivée en entier.
    pub fn synthesizing(&self) -> bool {
        match &*self.engine.read().expect("voix") {
            Engine::Local(piper) => piper.pending(),
            Engine::Api(api) => api.pending.load(Ordering::Acquire) > 0,
            Engine::None => false,
        }
    }
}

/// Synthèse par un service distant. Une tâche traite les clauses dans l'ordre
/// et pousse le son dans la file au fil de son arrivée.
struct Api {
    tx: mpsc::UnboundedSender<(u64, String)>,
    /// Augmente à chaque annulation : les clauses d'une génération passée sont jetées.
    generation: Arc<AtomicU64>,
    pending: Arc<AtomicUsize>,
    failed: Arc<std::sync::atomic::AtomicBool>,
}

impl Api {
    fn start(cfg: &VoiceCfg, queue: PlaybackQueue, device_rate: u32, runtime: &tokio::runtime::Handle) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<(u64, String)>();
        let generation = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let error = failed.clone();
        let (current, left, cfg) = (generation.clone(), pending.clone(), cfg.clone());
        let key = crate::secrets::api_key("voice", &cfg.api_key_env);
        // Vitesse native du service (`speed` de l'API OpenAI), envoyée seulement si réglée.
        let speed = cfg.speed_for(&cfg.provider);
        runtime.spawn(async move {
            let http = reqwest::Client::new();
            let url = format!("{}/audio/speech", cfg.api_base_url.trim_end_matches('/'));
            while let Some((generation, text)) = rx.recv().await {
                if generation == current.load(Ordering::Relaxed) {
                    error.store(false, Ordering::Release);
                    let mut body = json!({ "model": cfg.api_model, "voice": cfg.api_voice, "input": text, "response_format": "pcm" });
                    if speed != 1.0 {
                        body["speed"] = json!((speed as f64 * 100.0).round() / 100.0);
                    }
                    let mut req = http.post(&url).json(&body);
                    if let Some(key) = &key {
                        req = req.bearer_auth(key);
                    }
                    match req.send().await.and_then(|r| r.error_for_status()) {
                        Ok(resp) => {
                            let mut stream = resp.bytes_stream();
                            // Un échantillon de 16 bits peut être coupé entre deux paquets.
                            let mut odd: Option<u8> = None;
                            while let Some(chunk) = stream.next().await {
                                let Ok(chunk) = chunk else {
                                    error.store(true, Ordering::Release);
                                    break;
                                };
                                if generation != current.load(Ordering::Relaxed) {
                                    break;
                                }
                                let bytes: Vec<u8> = odd.take().into_iter().chain(chunk.iter().copied()).collect();
                                let pairs = bytes.chunks_exact(2);
                                odd = pairs.remainder().first().copied();
                                let samples: Vec<f32> =
                                    pairs.map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
                                let out = resample(&samples, cfg.api_sample_rate, device_rate);
                                let mut audio = queue.lock().expect("file de lecture");
                                if generation != current.load(Ordering::Acquire) { break; }
                                audio.push_back((0, VecDeque::from(out)));
                            }
                        }
                        Err(e) => {
                            error.store(true, Ordering::Release);
                            crate::note!("[voix] service de synthèse : {e}");
                        }
                    }
                }
                left.fetch_sub(1, Ordering::Release);
            }
        });
        Self { tx, generation, pending, failed }
    }

    fn say(&self, text: &str) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self.tx.send((self.generation.load(Ordering::Relaxed), text.to_string())).is_err() {
            self.pending.fetch_sub(1, Ordering::Release);
            self.failed.store(true, Ordering::Release);
        }
    }

    fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn alert_uses_the_voice_output_but_does_not_count_as_speech() {
        for rate in [16_000, 44_100, 48_000] {
            let queue = crate::audio::PlaybackQueue::default();
            let voice = super::Voice::new(queue.clone(), rate, tokio::runtime::Handle::current());
            voice.notification_chime();
            assert!(!voice.playing() && !voice.synthesizing());
            {
                let q = queue.lock().unwrap();
                assert_eq!(q.len(), 1);
                let (id, pcm) = &q[0];
                assert_eq!(*id, super::CUE);
                assert_eq!(pcm.len(), 2 * (rate as usize * 135 / 1000));
                assert!(pcm.iter().all(|s| s.is_finite() && s.abs() <= 0.2));
                assert!(pcm.iter().filter(|s| s.abs() > 0.1).count() > pcm.len() / 4);
                assert!(pcm.front().unwrap().abs() < 0.001 && pcm.back().unwrap().abs() < 0.001);
            }
            voice.silence();
            assert!(queue.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn stopping_a_preview_preserves_other_audio_and_discards_late_results() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        voice.preview.lock().unwrap().active = Some(("piper".into(), "test".into()));
        queue.lock().unwrap().extend([(super::PREVIEW, vec![0.1].into()), (42, vec![0.2].into())]);
        assert!(voice.preview_status().unwrap().is_some());
        voice.stop_preview();
        // Une ancienne synthèse est annulée avant même de charger le moteur.
        voice.render_preview(0, "moteur inconnu", "test", 1.0, false).unwrap();
        assert!(voice.preview_status().unwrap().is_none());
        let remaining = queue.lock().unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].0, 42);
    }

    #[tokio::test]
    #[ignore = "synthèse hors ligne avec les voix installées, sans sortie audio"]
    async fn preview_all_installed_local_voices() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 16000, tokio::runtime::Handle::current());
        let mut count = 0;
        for (engine, _) in crate::tts::ENGINES {
            for name in crate::tts::voices(engine) {
                voice.render_preview(0, engine, &name, 1.0, true).unwrap();
                let chunks = std::mem::take(&mut *queue.lock().unwrap());
                assert!(chunks.iter().all(|(id, pcm)| *id == super::PREVIEW && !pcm.is_empty()));
                let len = chunks.iter().map(|(_, pcm)| pcm.len()).sum::<usize>();
                assert!(len > 4 * 16000 && len < 25 * 16000, "{engine} {name} : {len}");
                assert!(chunks.iter().all(|(_, pcm)| pcm.iter().any(|v| v.abs() > 0.001)));
                count += 1;
                println!("{engine} {name} : {:.2} s", len as f32 / 16000.);
            }
        }
        assert!(count > 0);
        println!("{count} voix locales vérifiées");
    }

    #[test]
    fn cue_is_short_quiet_and_starts_and_ends_at_zero() {
        let s = super::cue_samples(true, 48000);
        assert_eq!(s.len(), 4320);
        assert!(s.iter().all(|v| v.abs() <= 0.12));
        assert!(s[0].abs() < 0.001 && s[s.len() - 1].abs() < 0.01);
    }
}
