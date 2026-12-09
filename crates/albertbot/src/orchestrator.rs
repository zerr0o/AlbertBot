//! Orchestrateur : relie le push-to-talk, le micro, la transcription, l'agent
//! et la voix.
//!
//! Prêt → Écoute (touche enfoncée) → Travail (transcription, agent, parole) → Prêt.
//! Appuyer pendant le travail coupe le tour en cours et écoute la nouvelle
//! demande. Échap arrête tout. Si l'agent attend un oui ou un non, l'appui
//! enregistre la réponse sans couper le tour.
use albertbot_io::ptt::{self, MouseButton, PtEvent, PttConfig};
use anyhow::Result;
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::agent::Agent;
use crate::audio::{self, AudioState};
use crate::confirm::Confirm;
use crate::desktop::Desktop;
use crate::hud;
use crate::latency::LatencyLog;
use crate::speech;
use crate::stt::Stt;
use crate::voice::Voice;

const VK_F13: u16 = 0x7C;
const VK_ESCAPE: u16 = 0x1B;
/// Un appui plus court est ignoré (touche effleurée).
const MIN_SPEECH_S: f64 = 0.25;
/// Port local d'injection de texte : un datagramme UDP = une demande, sans
/// micro ni transcription. Sert aux tests et à l'app de paramétrage.
pub const INJECT_PORT: u16 = 39017;
const READY_HINT: &str = "F13 ou bouton latéral : parler · Échap : arrêter";

pub struct Deps {
    pub audio_state: Arc<Mutex<AudioState>>,
    pub native_rate: u32,
    pub stt: Arc<Stt>,
    pub agent: Arc<Agent>,
    pub voice: Arc<Voice>,
    pub confirm: Arc<Confirm>,
    pub desktop: Arc<Desktop>,
    pub hud: hud::Handle,
    pub lat: Arc<LatencyLog>,
}

#[derive(PartialEq, Clone, Copy)]
enum State {
    Ready,
    Listening,
    /// Un tour est en cours ; `speaking` dès que le premier son est sorti.
    Working { speaking: bool },
}

enum Input {
    Speech(Vec<f32>),
    Text(String),
}

struct Turn {
    task: JoinHandle<()>,
    cancel: Arc<AtomicBool>,
}

struct Orchestrator {
    deps: Deps,
    state: State,
    turn: Option<Turn>,
    /// Début de l'appui ou du tour en cours, pour les mesures de latence.
    t0: Instant,
    /// Touches et boutons push-to-talk tenus (plusieurs à la fois possibles).
    held: HashSet<Held>,
}

#[derive(PartialEq, Eq, Hash)]
enum Held {
    Key(u16),
    Button(MouseButton),
}

impl Orchestrator {
    fn set_ready(&mut self, detail: &str) {
        self.state = State::Ready;
        self.deps.hud.status(hud::State::Ready, detail);
    }

    /// Coupe le tour en cours : parole, outils, question de confirmation.
    fn cancel_turn(&mut self, why: &str) {
        let Some(turn) = self.turn.take() else { return };
        turn.cancel.store(true, Ordering::Relaxed);
        turn.task.abort();
        self.deps.voice.silence();
        self.deps.confirm.clear();
        self.deps.desktop.release();
        self.deps.lat.event(why, json!({ "ms": self.t0.elapsed().as_millis() }));
    }

    fn start_listening(&mut self) {
        // Le pré-roll n'est gardé qu'au repos : pendant un tour, le micro a pu
        // capter la voix de l'assistant.
        let keep_preroll = self.state == State::Ready && !self.deps.voice.playing();
        if self.deps.confirm.is_pending() {
            // L'utilisateur répond à une question : le tour continue.
            self.deps.voice.silence();
        } else {
            self.cancel_turn("barge_in");
        }
        self.t0 = Instant::now();
        let mut audio = self.deps.audio_state.lock().expect("audio");
        audio.recording = true;
        audio.capture.clear();
        if !keep_preroll {
            audio.preroll.clear();
        }
        drop(audio);
        self.state = State::Listening;
        self.deps.lat.event("ptt_down", json!({}));
        self.deps.hud.status(hud::State::Listening, "enregistrement");
    }

    fn stop_listening(&mut self) {
        let samples: Vec<f32> = {
            let mut audio = self.deps.audio_state.lock().expect("audio");
            audio.recording = false;
            // Le pré-roll précède l'appui : il garde le début du premier mot.
            let mut all: Vec<f32> = audio.preroll.drain(..).collect();
            all.append(&mut audio.capture);
            all
        };
        let dur_s = samples.len() as f64 / self.deps.native_rate as f64;
        self.deps.lat.event("ptt_up", json!({ "dur_s": dur_s }));
        let answering = self.deps.confirm.is_pending();
        if dur_s < MIN_SPEECH_S {
            if answering {
                self.state = State::Working { speaking: true };
            } else {
                self.set_ready("trop court, réessayez");
            }
            return;
        }
        let samples = audio::resample(&samples, self.deps.native_rate, 16000);
        if answering {
            self.state = State::Working { speaking: true };
            self.answer_confirmation(samples);
        } else {
            self.start_turn(Input::Speech(samples));
        }
    }

    /// Transcrit la réponse à une question de confirmation et la transmet.
    fn answer_confirmation(&self, samples: Vec<f32>) {
        let (stt, confirm, lat) = (self.deps.stt.clone(), self.deps.confirm.clone(), self.deps.lat.clone());
        tokio::spawn(async move {
            let text = tokio::task::spawn_blocking(move || stt.transcribe(&samples)).await;
            let text = text.ok().and_then(Result::ok).unwrap_or_default();
            let answer = speech::yes_no(&text);
            lat.event("confirm_answer", json!({ "text": text, "answer": answer }));
            confirm.answer(answer);
        });
    }

    fn start_turn(&mut self, input: Input) {
        self.cancel_turn("barge_in");
        self.t0 = Instant::now();
        self.state = State::Working { speaking: false };
        self.deps.hud.status(hud::State::Thinking, "");
        let cancel = Arc::new(AtomicBool::new(false));
        let (stt, agent, hud, lat) =
            (self.deps.stt.clone(), self.deps.agent.clone(), self.deps.hud.clone(), self.deps.lat.clone());
        let turn_cancel = cancel.clone();
        let t0 = self.t0;
        let task = tokio::spawn(async move {
            let text = match input {
                Input::Text(text) => {
                    lat.event("inject", json!({ "text": text }));
                    text
                }
                Input::Speech(samples) => {
                    match tokio::task::spawn_blocking(move || stt.transcribe(&samples)).await {
                        Ok(Ok(text)) => {
                            lat.event("stt_end", json!({ "ms": t0.elapsed().as_millis(), "text": text }));
                            text
                        }
                        Ok(Err(e)) => {
                            lat.event("stt_error", json!({ "err": format!("{e:#}") }));
                            return hud.status(hud::State::Error, &format!("transcription : {e:#}"));
                        }
                        Err(_) => return,
                    }
                }
            };
            if text.trim().is_empty() {
                return hud.status(hud::State::Error, "parole non détectée");
            }
            hud.status(hud::State::Thinking, &format!("« {text} »"));
            agent.turn(text, turn_cancel).await;
        });
        self.turn = Some(Turn { task, cancel });
    }

    /// Suit l'avancement du tour : premier son, puis fin (tâche finie, plus rien
    /// à synthétiser ni à jouer).
    fn tick(&mut self) {
        let State::Working { speaking } = self.state else { return };
        let playing = self.deps.voice.playing();
        if !speaking && playing {
            self.state = State::Working { speaking: true };
            self.deps.lat.event("tts_first_audio", json!({ "ms": self.t0.elapsed().as_millis() }));
            if self.deps.hud.state() != hud::State::Confirm {
                self.deps.hud.status(hud::State::Speaking, "");
            }
        }
        let finished = self.turn.as_ref().is_none_or(|t| t.task.is_finished());
        if finished && !playing && !self.deps.voice.synthesizing() {
            self.turn = None;
            self.deps.lat.event("turn_done", json!({ "ms": self.t0.elapsed().as_millis(), "silent": !speaking }));
            self.state = State::Ready;
            // Une erreur reste affichée jusqu'à la demande suivante.
            if self.deps.hud.state() != hud::State::Error {
                self.deps.hud.status(hud::State::Ready, READY_HINT);
            }
        }
    }

    fn on_ptt(&mut self, ev: PtEvent) {
        let (held, down) = match ev {
            PtEvent::KeyDown { vkey: VK_ESCAPE, .. } => {
                if self.state != State::Ready {
                    self.cancel_turn("escape_stop");
                    self.held.clear();
                    self.deps.audio_state.lock().expect("audio").recording = false;
                    self.set_ready("arrêté");
                }
                return;
            }
            PtEvent::KeyUp { vkey: VK_ESCAPE, .. } => return,
            PtEvent::KeyDown { vkey, .. } => (Held::Key(vkey), true),
            PtEvent::KeyUp { vkey, .. } => (Held::Key(vkey), false),
            PtEvent::MouseDown { button, .. } => (Held::Button(button), true),
            PtEvent::MouseUp { button, .. } => (Held::Button(button), false),
        };
        if down {
            self.held.insert(held);
            if self.state != State::Listening {
                self.start_listening();
            }
        } else {
            self.held.remove(&held);
            if self.held.is_empty() && self.state == State::Listening {
                self.stop_listening();
            }
        }
    }
}

/// Écoute les demandes texte sur le port local d'injection.
fn spawn_inject_listener() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let sock = match std::net::UdpSocket::bind(("127.0.0.1", INJECT_PORT)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[orchestrateur] port d'injection {INJECT_PORT} indisponible : {e}");
                // Garde l'émetteur en vie : le récepteur ne doit pas se fermer.
                return std::thread::park();
            }
        };
        let mut buf = [0u8; 8192];
        while let Ok((n, _)) = sock.recv_from(&mut buf) {
            if tx.send(String::from_utf8_lossy(&buf[..n]).into_owned()).is_err() {
                break;
            }
        }
    });
    rx
}

pub async fn run(deps: Deps) -> Result<()> {
    let (ptt_std_rx, mut ptt_handle) = ptt::start(PttConfig {
        keyboard_vkeys: vec![VK_F13, VK_ESCAPE],
        mouse_buttons: vec![MouseButton::X1],
        // Les entrées injectées par l'agent ne déclenchent pas le push-to-talk.
        injection_tag: crate::desktop::input::INPUT_TAG,
    })?;
    let (ptt_tx, mut ptt_rx) = mpsc::unbounded_channel::<PtEvent>();
    std::thread::spawn(move || {
        for ev in ptt_std_rx {
            if ptt_tx.send(ev).is_err() {
                break;
            }
        }
    });
    let mut inject_rx = spawn_inject_listener();
    let mut tick = tokio::time::interval(Duration::from_millis(50));

    let mut orch = Orchestrator { deps, state: State::Ready, turn: None, t0: Instant::now(), held: HashSet::new() };
    orch.set_ready(READY_HINT);
    orch.deps.lat.event("app_ready", json!({}));

    loop {
        tokio::select! {
            _ = tick.tick() => orch.tick(),
            Some(text) = inject_rx.recv() => orch.start_turn(Input::Text(text)),
            ev = ptt_rx.recv() => match ev {
                Some(ev) => orch.on_ptt(ev),
                None => break,
            },
        }
    }
    ptt_handle.stop();
    orch.cancel_turn("orch_stop");
    Ok(())
}
