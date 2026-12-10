//! Voix de l'assistant. Deux moteurs :
//! - piper, dans un processus voisin (`tts-sidecar.exe`) : local, très rapide ;
//! - un service compatible avec l'API OpenAI `/audio/speech` : voix plus
//!   naturelles, au prix d'un délai réseau.
//! Dans les deux cas l'audio arrive dans la file de lecture, clause par clause.
use futures::StreamExt;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use tokio::sync::mpsc;

use crate::audio::{resample, PlaybackQueue};
use crate::config::VoiceCfg;
use crate::sidecar::{self, SidecarClient};

/// Numéro de file réservé aux sons d'appui.
const CUE: u64 = u64::MAX;

/// Deux notes de 45 ms, douces, avec attaque et extinction pour éviter le clic.
fn cue_samples(press: bool, rate: u32) -> Vec<f32> {
    let notes = if press { [660.0, 880.0] } else { [880.0, 660.0] };
    let per_note = (rate as usize * 45) / 1000;
    notes
        .iter()
        .flat_map(|&hz| {
            (0..per_note).map(move |i| {
                let t = i as f32 / rate as f32;
                let fade = (i.min(per_note - i) as f32 / (per_note as f32 * 0.2)).min(1.0);
                0.12 * fade * (std::f32::consts::TAU * hz * t).sin()
            })
        })
        .collect()
}

enum Engine {
    None,
    Piper(Arc<SidecarClient>),
    Api(Api),
}

pub struct Voice {
    engine: RwLock<Engine>,
    current: RwLock<Option<VoiceCfg>>,
    queue: PlaybackQueue,
    device_rate: u32,
    runtime: tokio::runtime::Handle,
}

/// Voix piper installées : modèles `.onnx` de `models/piper`.
pub fn piper_voices() -> Vec<String> {
    let dir = crate::config::root().join("models").join("piper");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".onnx").map(str::to_string))
        .collect();
    names.sort();
    names
}

impl Voice {
    pub fn new(queue: PlaybackQueue, device_rate: u32, runtime: tokio::runtime::Handle) -> Self {
        Self { engine: RwLock::new(Engine::None), current: RwLock::new(None), queue, device_rate, runtime }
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
            let exe = std::env::current_exe().unwrap_or_default().with_file_name("tts-sidecar.exe");
            match sidecar::spawn(&exe, &cfg.piper_voice, self.queue.clone(), self.device_rate) {
                Some(sc) => (Engine::Piper(sc), None),
                None => (Engine::None, Some(format!("{} introuvable : pas de voix", exe.display()))),
            }
        };
        let old = std::mem::replace(&mut *self.engine.write().expect("voix"), engine);
        if let Engine::Piper(sc) = old {
            sc.shutdown();
        }
        *self.current.write().expect("voix") = Some(cfg.clone());
        error
    }

    pub fn say(&self, text: &str) {
        match &*self.engine.read().expect("voix") {
            Engine::Piper(sc) => sc.send(text),
            Engine::Api(api) => api.say(text),
            Engine::None => {}
        }
    }

    /// Coupe la parole tout de suite : audio en file et synthèses en cours.
    pub fn silence(&self) {
        match &*self.engine.read().expect("voix") {
            Engine::Piper(sc) => sc.cancel(),
            Engine::Api(api) => api.cancel(),
            Engine::None => {}
        }
        self.queue.lock().expect("file de lecture").clear();
    }

    /// De la parole est en file de lecture (les sons d'appui ne comptent pas).
    pub fn playing(&self) -> bool {
        self.queue.lock().expect("file de lecture").iter().any(|(id, _)| *id != CUE)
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
            Engine::Piper(sc) => sc.pending(),
            Engine::Api(api) => api.pending.load(Ordering::Relaxed) > 0,
            Engine::None => false,
        }
    }

    pub fn shutdown(&self) {
        if let Engine::Piper(sc) = std::mem::replace(&mut *self.engine.write().expect("voix"), Engine::None) {
            sc.shutdown();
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
}

impl Api {
    fn start(cfg: &VoiceCfg, queue: PlaybackQueue, device_rate: u32, runtime: &tokio::runtime::Handle) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<(u64, String)>();
        let generation = Arc::new(AtomicU64::new(0));
        let pending = Arc::new(AtomicUsize::new(0));
        let (current, left, cfg) = (generation.clone(), pending.clone(), cfg.clone());
        let key = crate::secrets::api_key("voice", &cfg.api_key_env);
        runtime.spawn(async move {
            let http = reqwest::Client::new();
            let url = format!("{}/audio/speech", cfg.api_base_url.trim_end_matches('/'));
            while let Some((generation, text)) = rx.recv().await {
                if generation == current.load(Ordering::Relaxed) {
                    let body = json!({ "model": cfg.api_model, "voice": cfg.api_voice, "input": text, "response_format": "pcm" });
                    let mut req = http.post(&url).json(&body);
                    if let Some(key) = &key {
                        req = req.bearer_auth(key);
                    }
                    match req.send().await.and_then(|r| r.error_for_status()) {
                        Ok(resp) => {
                            let mut stream = resp.bytes_stream();
                            // Un échantillon de 16 bits peut être coupé entre deux paquets.
                            let mut odd: Option<u8> = None;
                            while let Some(Ok(chunk)) = stream.next().await {
                                if generation != current.load(Ordering::Relaxed) {
                                    break;
                                }
                                let bytes: Vec<u8> = odd.take().into_iter().chain(chunk.iter().copied()).collect();
                                let pairs = bytes.chunks_exact(2);
                                odd = pairs.remainder().first().copied();
                                let samples: Vec<f32> =
                                    pairs.map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
                                let out = resample(&samples, cfg.api_sample_rate, device_rate);
                                queue.lock().expect("file de lecture").push_back((0, VecDeque::from(out)));
                            }
                        }
                        Err(e) => crate::note!("[voix] service de synthèse : {e}"),
                    }
                }
                left.fetch_sub(1, Ordering::Relaxed);
            }
        });
        Self { tx, generation, pending }
    }

    fn say(&self, text: &str) {
        self.pending.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send((self.generation.load(Ordering::Relaxed), text.to_string()));
    }

    fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn cue_is_short_quiet_and_starts_and_ends_at_zero() {
        let s = super::cue_samples(true, 48000);
        assert_eq!(s.len(), 4320);
        assert!(s.iter().all(|v| v.abs() <= 0.12));
        assert!(s[0].abs() < 0.001 && s[s.len() - 1].abs() < 0.01);
    }
}
