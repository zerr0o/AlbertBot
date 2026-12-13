//! Orchestrateur : relie les touches de déclenchement, le micro, la
//! transcription, l'agent, la dictée et la voix.
//!
//! Mode agent : Prêt → Écoute (touche tenue) → Travail (transcription, agent,
//! parole) → Prêt. Appuyer pendant le travail coupe le tour en cours et écoute
//! la nouvelle demande. Si l'agent attend un oui ou un non, l'appui enregistre
//! la réponse sans couper le tour.
//! Mode dictée : tant que la touche est tenue, chaque phrase terminée est
//! transcrite et tapée au clavier, sans passer par le modèle.
//! Échap arrête tout.
use crate::rawinput::{self, MouseButton, PtEvent, PttConfig};
use anyhow::Result;
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::agent::Agent;
use crate::audio::{self, AudioState};
use crate::config::{self, Config};
use crate::confirm::Confirm;
use crate::desktop::Desktop;
use crate::hud;
use crate::keys::{self, Trigger};
use crate::latency::LatencyLog;
use crate::speech;
use crate::voice::Voice;

const VK_ESCAPE: u16 = 0x1B;
const TAP: Duration = Duration::from_millis(250);

fn asks_for_notifications(text: &str) -> bool {
    let words = text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    let request = words.strip_prefix("albert ").unwrap_or(&words);
    let request = request.strip_suffix(" s il te plaît").or_else(||request.strip_suffix(" s il te plait")).unwrap_or(request);
    matches!(request, "notifications" | "mes notifications" | "lis mes notifications" | "lis les notifications" |
        "lis moi les notifications" | "lis moi mes notifications" | "quelles sont mes notifications" |
        "quelles sont les notifications" | "donne moi mes notifications" | "j ai des notifications" |
        "est ce que j ai des notifications" | "ai je des notifications" | "peux tu lire mes notifications")
}

/// Durée minimale du segment à transcrire (pré-roll compris).
const MIN_SPEECH_S: f64 = 0.25;
pub struct Deps {
    pub audio_state: Arc<Mutex<AudioState>>,
    pub native_rate: u32,
    pub agent: Arc<Agent>,
    pub voice: Arc<Voice>,
    pub confirm: Arc<Confirm>,
    pub desktop: Arc<Desktop>,
    pub hud: hud::Handle,
    pub lat: Arc<LatencyLog>,
}

static INJECT: OnceLock<mpsc::UnboundedSender<String>> = OnceLock::new();

/// Soumet une demande écrite, comme si elle avait été dite. Sert au champ
/// « Envoyer une demande » des réglages.
pub fn inject(text: String) -> bool {
    INJECT.get().is_some_and(|tx| tx.send(text).is_ok())
}

/// (réglages, attendre la fin du tour en cours)
static RELOAD: OnceLock<mpsc::UnboundedSender<(Config, bool)>> = OnceLock::new();

/// Applique de nouveaux réglages tout de suite, sans redémarrer ; le tour en
/// cours est coupé. Appelé par la fenêtre de réglages.
pub fn apply_config(cfg: Config) {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send((cfg, false));
    }
}

/// Applique de nouveaux réglages dès que le tour en cours est fini. Appelé par
/// l'agent lui-même : il ne doit pas couper sa propre réponse.
pub fn apply_config_after_turn(cfg: Config) {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send((cfg, true));
    }
}

/// Reconstruit l'agent avec les réglages courants : reconnecte les serveurs
/// MCP et relit leurs listes d'outils.
pub fn refresh() {
    apply_config((*config::get()).clone());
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
    Notifications,
}

struct Turn {
    task: JoinHandle<()>,
    cancel: Arc<AtomicBool>,
    reading: Arc<Mutex<Option<crate::inbox::Reading>>>,
}

struct Orchestrator {
    deps: Deps,
    state: State,
    turn: Option<Turn>,
    /// Début de l'appui ou du tour en cours, pour les mesures de latence.
    t0: Instant,
    /// Touches et boutons actuellement enfoncés.
    down: HashSet<Trigger>,
    /// Phrases dictées à transcrire et taper, dans l'ordre.
    dictation: mpsc::UnboundedSender<Vec<f32>>,
    /// La touche de dictée est tenue. Indépendant de `state` : dicter ne coupe
    /// pas un tour de l'agent en cours.
    dictating: bool,
    /// Réglages à appliquer quand le tour en cours sera fini.
    pending_reload: Option<Config>,
    interrupted: bool,
    agenda: Option<JoinHandle<()>>,
    last_check: i64,
    /// Sourdine du PC avant la dictée, à remettre au relâchement.
    muted_before: Option<bool>,
    /// La dictée en cours veut la sourdine (elle est posée avec un léger retard).
    mute_wanted: Arc<AtomicBool>,
}

fn ready_hint(cfg: &Config) -> String {
    let list = |names: &[String]| if names.is_empty() { "aucune touche".to_string() } else { names.join(" ou ") };
    if crate::models::transcription_pack(&config::get().audio.transcription).is_err() {
        return "transcription à installer · clic sur l'icône AlbertBot, page Installation".into();
    }
    let subs = match crate::subagents::running() {
        0 => String::new(),
        n => format!(" · {n} sous-agent(s) en cours"),
    };
    format!("{} : parler · {} : dicter · Échap : arrêter{subs}", list(&cfg.keys.agent), list(&cfg.keys.dictation))
}

impl Orchestrator {
    fn set_ready(&mut self, detail: &str) {
        self.state = State::Ready;
        self.deps.hud.status(hud::State::Ready, detail);
    }

    /// Coupe le tour en cours : parole, outils, question de confirmation.
    fn cancel_turn(&mut self, why: &str) {
        let Some(turn) = self.turn.take() else { return };
        turn.cancel.store(true, Ordering::Release);
        turn.task.abort();
        turn.reading.lock().expect("notification").take();
        self.deps.voice.silence();
        self.deps.confirm.clear();
        self.deps.desktop.release();
        self.deps.lat.event(why, json!({ "ms": self.t0.elapsed().as_millis() }));
    }

    /// Démarre l'enregistrement. Le pré-roll (ce que le micro a capté juste
    /// avant l'appui) garde le début du premier mot ; il n'est repris qu'au
    /// repos, car pendant un tour le micro a pu capter la voix de l'assistant.
    fn start_recording(&mut self) {
        let keep_preroll = self.state == State::Ready && !self.deps.voice.playing();
        self.deps.voice.stop_preview();
        self.t0 = Instant::now();
        let mut audio = self.deps.audio_state.lock().expect("audio");
        let preroll: Vec<f32> = audio.preroll.drain(..).collect();
        audio.capture = if keep_preroll { preroll } else { Vec::new() };
        audio.recording = true;
    }

    /// Retire de l'enregistrement tout ce qui a été capté, rééchantillonné en 16 kHz.
    /// `None` s'il n'y a pas assez de parole.
    fn take_recording(&self) -> Option<Vec<f32>> {
        let samples = std::mem::take(&mut self.deps.audio_state.lock().expect("audio").capture);
        let rate = self.deps.native_rate;
        let long_enough = samples.len() as f64 / rate as f64 >= MIN_SPEECH_S;
        (long_enough && speech::has_speech(&samples, rate)).then(|| audio::resample(&samples, rate, 16000))
    }

    fn cue(&self, press: bool) {
        if config::get().audio.cues {
            self.deps.voice.cue(press);
        }
    }

    /// Remet la sourdine du PC dans l'état qu'elle avait à l'appui de la dictée.
    fn restore_output(&mut self) {
        self.mute_wanted.store(false, Ordering::Relaxed);
        if let Some(before) = self.muted_before.take() {
            crate::sysaudio::set_muted(before);
        }
    }

    fn start_listening(&mut self) {
        let answering = self.deps.confirm.is_pending();
        self.interrupted = self.turn.is_some() || self.deps.voice.playing();
        self.start_recording();
        if answering {
            // L'utilisateur répond à une question : le tour continue.
            self.deps.voice.silence();
        } else {
            self.cancel_turn("barge_in");
        }
        self.state = State::Listening;
        // Même retour immédiat qu'en dictée. Seul le relâchement distingue
        // la lecture des notifications d'une demande vocale.
        self.cue(true);
        self.deps.lat.event("ptt_down", json!({}));
        self.deps.hud.status(hud::State::Listening, "enregistrement");
    }

    fn stop_listening(&mut self) {
        self.deps.audio_state.lock().expect("audio").recording = false;
        crate::keyblock::clear();
        let held = self.t0.elapsed();
        let tap = held < TAP && !self.deps.confirm.is_pending();
        if tap {
            // Le pré-roll contient parfois la fin de la phrase précédente. Ce
            // raccourci dépend uniquement de l'appui et ne lance jamais Whisper.
            self.deps.audio_state.lock().expect("audio").capture.clear();
            self.deps.lat.event("ptt_up", json!({"ms":held.as_millis(), "tap":true}));
            if !self.interrupted && crate::inbox::visible_count() > 0 {
                self.start_turn(Input::Notifications);
            } else {
                self.set_ready(&ready_hint(&config::get()));
            }
            return;
        }
        self.cue(false);
        let samples = self.take_recording();
        self.deps.lat.event("ptt_up", json!({ "ms": self.t0.elapsed().as_millis(), "speech": samples.is_some() }));
        if self.deps.confirm.is_pending() {
            self.state = State::Working { speaking: true };
            if let Some(samples) = samples {
                self.answer_confirmation(samples);
            }
        } else if let Some(samples) = samples {
            self.start_turn(Input::Speech(samples));
        } else {
            self.set_ready("rien entendu, réessayez");
        }
    }

    /// Transcrit la réponse à une question de confirmation et la transmet.
    fn answer_confirmation(&self, samples: Vec<f32>) {
        let (confirm, lat) = (self.deps.confirm.clone(), self.deps.lat.clone());
        tokio::spawn(async move {
            let text = tokio::task::spawn_blocking(move || crate::stt::transcribe(&samples)).await;
            let text = text.ok().and_then(Result::ok).unwrap_or_default();
            let answer = speech::yes_no(&text);
            lat.event("confirm_answer", json!({ "text": text, "answer": answer }));
            confirm.answer(answer);
        });
    }

    fn start_dictation(&mut self) {
        self.start_recording();
        self.dictating = true;
        self.cue(true);
        if config::get().dictation.mute_output {
            self.muted_before = crate::sysaudio::muted();
            // Après le son d'appui, sinon il serait coupé lui aussi.
            let still = self.mute_wanted.clone();
            still.store(true, Ordering::Relaxed);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(130)).await;
                if still.load(Ordering::Relaxed) {
                    crate::sysaudio::set_muted(true);
                }
            });
        }
        self.deps.lat.event("dictation_down", json!({}));
        self.deps.hud.status(hud::State::Dictation, "parlez, le texte est tapé à chaque pause");
    }

    /// Envoie à la frappe ce qui a été dit depuis la dernière phrase.
    fn flush_dictation(&mut self) {
        if let Some(samples) = self.take_recording() {
            let _ = self.dictation.send(samples);
        }
    }

    fn stop_dictation(&mut self) {
        self.deps.audio_state.lock().expect("audio").recording = false;
        self.flush_dictation();
        self.dictating = false;
        crate::keyblock::clear();
        self.restore_output();
        self.cue(false);
        match self.state {
            State::Ready => self.deps.hud.status(hud::State::Ready, &ready_hint(&config::get())),
            _ => self.deps.hud.status(hud::State::Thinking, ""),
        }
    }

    fn start_turn(&mut self, input: Input) {
        self.deps.voice.stop_preview();
        self.cancel_turn("barge_in");
        self.t0 = Instant::now();
        self.state = State::Working { speaking: false };
        self.deps.hud.status(hud::State::Thinking, "");
        let cancel = Arc::new(AtomicBool::new(false));
        let (agent, hud, lat) = (self.deps.agent.clone(), self.deps.hud.clone(), self.deps.lat.clone());
        let turn_cancel = cancel.clone();
        let t0 = self.t0;
        let reading = Arc::new(Mutex::new(None));
        let receipt = reading.clone();
        let voice = self.deps.voice.clone();
        let task = tokio::spawn(async move {
            let tap = matches!(input, Input::Notifications);
            let text = match input {
                Input::Notifications => String::new(),
                Input::Text(text) => {
                    lat.event("inject", json!({ "text": text }));
                    text
                }
                Input::Speech(samples) => {
                    match tokio::task::spawn_blocking(move || crate::stt::transcribe(&samples)).await {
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
            if tap || asks_for_notifications(&text) {
                let batch = crate::inbox::read();
                // Ce verrou ordonne la mise en file audio et l'annulation.
                let mut receipt = receipt.lock().expect("notification");
                if turn_cancel.load(Ordering::Acquire) { return; }
                if let Some(batch) = batch {
                    hud.status(hud::State::Thinking, "lecture des notifications");
                    voice.say_reading(&batch.text);
                    *receipt = Some(batch);
                } else if !text.is_empty() {
                    voice.say("Aucune notification disponible.");
                }
                return;
            }
            if text.trim().is_empty() {
                return hud.status(hud::State::Error, "parole non détectée");
            }
            hud.status(hud::State::Thinking, &format!("« {text} »"));
            agent.turn(text, turn_cancel).await;
        });
        self.turn = Some(Turn { task, cancel, reading });
    }

    fn start_agenda(&mut self) {
        if let Some(job) = self.agenda.take() { job.abort(); }
        let cfg = config::get();
        if cfg.notifications.enabled && cfg.notifications.agenda {
            self.agenda = Some(tokio::spawn(crate::agenda_watch::run(self.deps.agent.tools.clone())));
        }
    }

    fn check_alerts(&mut self) {
        let time = chrono::Utc::now().timestamp();
        let jumped = !(0..=3).contains(&(time - self.last_check));
        self.last_check = time;
        let busy = self.state != State::Ready || self.dictating || self.deps.confirm.is_pending()
            || self.deps.voice.playing() || self.deps.voice.synthesizing();
        if crate::inbox::tick(busy, jumped, &self.deps.voice) { self.start_agenda(); }
        let reading = self.turn.as_ref().is_some_and(|t| t.reading.lock().expect("notification").is_some());
        if reading && (crate::inbox::visible_count() == 0 || !crate::hud::session_unlocked()) {
            self.cancel_turn("notification_interrompue");
            self.set_ready(&ready_hint(&config::get()));
        }
    }

    fn tick(&mut self) {
        if self.dictating {
            let ended = {
                let audio = self.deps.audio_state.lock().expect("audio");
                speech::phrase_ended(&audio.capture, self.deps.native_rate, config::get().dictation.silence_ms)
            };
            if ended {
                self.flush_dictation();
            }
        }
        if let State::Working { speaking } = self.state {
            self.follow_turn(speaking);
        }
    }

    /// Suit l'avancement du tour : premier son, puis fin (tâche finie, plus rien
    /// à synthétiser ni à jouer).
    fn follow_turn(&mut self, speaking: bool) {
        let playing = self.deps.voice.playing();
        if !speaking && playing {
            self.state = State::Working { speaking: true };
            self.deps.lat.event("tts_first_audio", json!({ "ms": self.t0.elapsed().as_millis() }));
            if !matches!(self.deps.hud.state(), hud::State::Confirm | hud::State::Error) {
                self.deps.hud.status(hud::State::Speaking, "");
            }
        }
        let finished = self.turn.as_ref().is_none_or(|t| t.task.is_finished());
        if finished && !playing && !self.deps.voice.synthesizing() && !self.deps.voice.playing() {
            if let Some(turn) = self.turn.take() {
                if speaking && self.deps.voice.delivery_ok() {
                    if let Some(batch) = turn.reading.lock().expect("notification").take() {
                        crate::inbox::finish(batch);
                    }
                }
            }
            self.deps.desktop.release();
            self.deps.lat.event("turn_done", json!({ "ms": self.t0.elapsed().as_millis(), "silent": !speaking }));
            self.state = State::Ready;
            // Une erreur reste affichée jusqu'à la demande suivante.
            if self.deps.hud.state() != hud::State::Error {
                self.deps.hud.status(hud::State::Ready, &ready_hint(&config::get()));
            }
        }
    }

    fn on_ptt(&mut self, ev: PtEvent) {
        let (trigger, down) = match ev {
            PtEvent::KeyDown { vkey } => (Trigger::Key(vkey), true),
            PtEvent::KeyUp { vkey } => (Trigger::Key(vkey), false),
            PtEvent::MouseDown { button } => (button.into(), true),
            PtEvent::MouseUp { button } => (button.into(), false),
        };
        // Une touche tenue se répète : seul le premier appui change l'état.
        let changed = if down { self.down.insert(trigger) } else { self.down.remove(&trigger) };
        if trigger == Trigger::Key(VK_ESCAPE) {
            if down {
                self.escape();
            }
            return;
        }
        // La fenêtre de réglages enregistre une combinaison : rien ne se déclenche.
        if !changed || keys::capture_feed(&self.down) {
            return;
        }
        // Au repos, écarte une touche dont le relâchement n'a pas été vu. Pas
        // pendant un enregistrement : les touches de la combinaison sont alors
        // retenues ou relâchées pour Windows, alors que les doigts y sont encore.
        let recording = self.state == State::Listening || self.dictating;
        if !recording {
            self.down.retain(|t| keys::is_pressed(*t));
        }
        let cfg = config::get();
        let agent = keys::active_chord(&cfg.keys.agent, &self.down);
        let dictation = keys::active_chord(&cfg.keys.dictation, &self.down);
        // Un seul enregistrement à la fois : écoute ou dictée.
        if self.dictating && dictation.is_none() {
            self.stop_dictation();
        } else if self.state == State::Listening && agent.is_none() {
            self.stop_listening();
        } else if let (false, Some(chord)) = (recording, dictation) {
            self.hold_chord(&chord, true);
            self.start_dictation();
        } else if let (false, Some(chord)) = (recording, agent) {
            self.hold_chord(&chord, false);
            self.start_listening();
        }
    }

    /// La combinaison vient d'être reconnue. Ses touches sont retenues tant
    /// qu'elle dure : un clavier répète la dernière touche tenue, ce qui
    /// taperait des lettres ou ré-enfoncerait un modificateur. Pour la dictée
    /// (`lift`), elles sont aussi relâchées pour Windows, sinon chaque lettre
    /// tapée deviendrait un raccourci (Ctrl+A, Ctrl+T…).
    fn hold_chord(&self, chord: &[Trigger], lift: bool) {
        let vks: Vec<u16> = chord.iter().filter_map(|t| if let Trigger::Key(vk) = t { Some(*vk) } else { None }).collect();
        crate::keyblock::block(&vks);
        if lift {
            self.deps.desktop.lift_keys(&vks);
        }
    }

    /// Échap : arrête tout (tour, écoute, dictée, enregistrement de combinaison).
    fn escape(&mut self) {
        self.deps.voice.stop_preview();
        keys::capture_cancel();
        crate::keyblock::clear();
        if self.state == State::Ready && !self.dictating {
            return;
        }
        self.dictating = false;
        self.restore_output();
        self.cancel_turn("escape_stop");
        let mut audio = self.deps.audio_state.lock().expect("audio");
        audio.recording = false;
        audio.capture.clear();
        drop(audio);
        self.set_ready("arrêté");
    }

    /// Applique de nouveaux réglages : reconstruit l'agent (modèle, outils,
    /// serveurs MCP) en gardant la conversation.
    /// ponytail: la boucle attend la connexion des serveurs MCP (20 s au pire) ;
    /// passer la reconstruction en tâche de fond si cela gêne.
    async fn reload(&mut self, cfg: Config) {
        self.cancel_turn("reload");
        if let Some(job) = self.agenda.take() { job.abort(); }
        crate::inbox::configure(&cfg.notifications);
        self.deps.hud.status(hud::State::Boot, "application des réglages");
        config::set(cfg);
        let cfg = config::get();
        {
            let mut audio = self.deps.audio_state.lock().expect("audio");
            audio.preroll_cap = (cfg.audio.preroll_s * self.deps.native_rate as f64) as usize;
        }
        self.deps.hud.place();
        let voice_error = self.deps.voice.configure(&cfg.voice);
        // Un modèle de transcription tout juste installé se charge maintenant.
        let transcription = tokio::task::spawn_blocking(crate::stt::warm);
        let d = &self.deps;
        let built = Agent::build(
            &cfg,
            d.desktop.clone(),
            d.voice.clone(),
            d.confirm.clone(),
            d.hud.clone(),
            d.lat.clone(),
            Some(d.agent.conversation.clone()),
        )
        .await;
        match built {
            Ok(agent) => {
                self.deps.agent = Arc::new(agent);
                self.start_agenda();
                let stt_error = match transcription.await {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(format!("transcription : {e:#}")),
                    Err(e) => Some(format!("transcription : {e}")),
                };
                if let Some(e) = &stt_error { self.deps.lat.event("stt_error", json!({"err":e})); }
                match stt_error.or(voice_error) {
                    Some(e) => self.deps.hud.status(hud::State::Error, &e),
                    None => self.set_ready(&format!("réglages appliqués · {}", ready_hint(&cfg))),
                }
                self.state = State::Ready;
            }
            Err(e) => {
                self.state = State::Ready;
                self.deps.lat.event("reload_error", json!({ "err": format!("{e:#}") }));
                self.deps.hud.status(hud::State::Error, &format!("réglages : {e:#}"));
            }
        }
    }
}

/// Transcrit et tape les phrases dictées, une à la fois, dans l'ordre.
fn spawn_dictation_worker(desktop: Arc<Desktop>, lat: Arc<LatencyLog>) -> mpsc::UnboundedSender<Vec<f32>> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<f32>>();
    std::thread::spawn(move || {
        while let Some(samples) = rx.blocking_recv() {
            let started = Instant::now();
            let text = match crate::stt::transcribe(&samples) {
                Ok(text) => text,
                Err(e) => {
                    lat.event("stt_error", json!({"err":format!("dictée : {e:#}")}));
                    continue;
                }
            };
            if text.is_empty() {
                continue;
            }
            let typed = desktop.type_text(&format!("{text} "), config::get().dictation.type_delay_ms);
            lat.event(
                "dictation",
                json!({ "ms": started.elapsed().as_millis(), "text": text, "err": typed.err().map(|e| e.to_string()) }),
            );
        }
    });
    tx
}

pub async fn run(deps: Deps) -> Result<()> {
    // Toutes les touches sont surveillées : une combinaison peut contenir
    // n'importe laquelle, et les réglages changent sans redémarrer. Les clics
    // gauche et droit ne le sont pas.
    let (ptt_std_rx, mut ptt_handle) = rawinput::start(PttConfig {
        mouse_buttons: vec![MouseButton::Middle, MouseButton::X1, MouseButton::X2],
        // Les entrées injectées par l'agent ne déclenchent rien.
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
    let (inject_tx, mut inject_rx) = mpsc::unbounded_channel();
    let _ = INJECT.set(inject_tx);
    crate::inbox::configure(&config::get().notifications);
    let mut alerts = tokio::time::interval(Duration::from_millis(500));
    alerts.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let (reload_tx, mut reload_rx) = mpsc::unbounded_channel();
    let _ = RELOAD.set(reload_tx);
    let mut tick = tokio::time::interval(Duration::from_millis(50));

    let dictation = spawn_dictation_worker(deps.desktop.clone(), deps.lat.clone());
    let mut orch = Orchestrator {
        deps,
        state: State::Ready,
        turn: None,
        t0: Instant::now(),
        down: HashSet::new(),
        dictation,
        dictating: false,
        pending_reload: None,
        interrupted: false,
        agenda: None,
        last_check: chrono::Utc::now().timestamp(),
        muted_before: None,
        mute_wanted: Arc::new(AtomicBool::new(false)),
    };
    orch.start_agenda();
    orch.set_ready(&ready_hint(&config::get()));
    orch.deps.lat.event("app_ready", json!({}));

    loop {
        tokio::select! {
            _ = tick.tick() => orch.tick(),
            Some(text) = inject_rx.recv() => orch.start_turn(Input::Text(text)),
            _ = alerts.tick() => orch.check_alerts(),
            Some((cfg, after_turn)) = reload_rx.recv() => {
                if after_turn && orch.state != State::Ready {
                    orch.pending_reload = Some(cfg);
                } else {
                    orch.reload(cfg).await;
                }
            }
            ev = ptt_rx.recv() => match ev {
                Some(ev) => orch.on_ptt(ev),
                None => break,
            },
        }
        if orch.state == State::Ready && !orch.dictating {
            if let Some(cfg) = orch.pending_reload.take() {
                orch.reload(cfg).await;
            }
        }
    }
    if let Some(job) = orch.agenda.take() { job.abort(); }
    ptt_handle.stop();
    orch.cancel_turn("orch_stop");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_notification_requests_are_local_not_conversation_about_them() {
        for s in ["Lis mes notifications.", "Albert, lis-moi les notifications, s’il te plaît !", "Quelles sont mes notifications ?"] {
            assert!(asks_for_notifications(s), "{s}");
        }
        for s in ["Explique comment activer mes notifications", "Donne le détail de la deuxième", "Ne lis pas mes notifications", ""] {
            assert!(!asks_for_notifications(s));
        }
    }
}
