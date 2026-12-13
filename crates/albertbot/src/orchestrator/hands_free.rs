//! « Albert » seul, bip, une demande. Le mot de réveil est reconnu localement ;
//! seule la première phrase prononcée après l’activation peut ouvrir un tour.
use super::{Deps, Input, Orchestrator, config, hud, stt, utterance::{Segment, Utterance}};
use crate::i18n::Language;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::sync::oneshot;

const LISTEN: &str = "Micro actif · dites « Albert » seul · Échap : suspendre";
const SPEAK: &str = "Parlez · touche de parole pour annuler";
const PAUSED: &str = "Mains libres suspendu · touche de parole disponible";
const START_LIMIT: Duration = Duration::from_secs(5);
const GAP: Duration = Duration::from_millis(450);

#[derive(Debug, PartialEq)]
enum Action { Wait, Reset, Suspend, Error, Send(String) }

#[derive(Debug, PartialEq, Clone, Copy)]
enum Phase { Wake, Cue, Request }

/// Supprimer la session ferme aussi le récepteur d’un décodage tardif.
pub(super) struct Session {
    phase: Phase,
    shown: Arc<AtomicBool>,
    issued: Instant,
    listening: Option<Instant>,
    last_audio: Instant,
    utterance: Utterance,
    decoding: Option<oneshot::Receiver<Option<String>>>,
    samples: Vec<f32>,
}

fn words(text: &str) -> String {
    text.trim().trim_end_matches(|c: char| c.is_whitespace() || ",.;:!?…".contains(c)).to_lowercase()
}

fn command(text: &str) -> Action {
    let body = text.trim();
    match words(body).as_str() {
        "stop" | "arrête l'écoute" | "arrête l’écoute" | "suspends l'écoute" | "suspends l’écoute" => Action::Suspend,
        "" | "albert" | "annule" | "annuler" | "non" | "oui" => Action::Reset,
        _ if !body.chars().any(char::is_alphabetic) || body.chars().count() > 96
            || !crate::confirm::safe_text(body) => Action::Reset,
        _ => Action::Send(body.into()),
    }
}

impl Session {
    fn new(hud: &hud::Handle, now: Instant) -> Self {
        Self {
            phase: Phase::Wake, shown: hud.present(hud::State::Listening, LISTEN), issued: now,
            listening: None, last_audio: now, utterance: Utterance::default(),
            decoding: None, samples: Vec::new(),
        }
    }

    pub(super) fn awake(&self) -> bool { self.phase != Phase::Wake }

    pub(super) fn busy(&self) -> bool {
        self.awake() || self.utterance.active() || self.decoding.is_some()
    }

    fn decoded(&mut self, text: &str, hud: &hud::Handle, now: Instant) -> Action {
        match self.phase {
            Phase::Wake if words(text) == "albert" => {
                self.phase = Phase::Cue;
                self.shown = hud.present(hud::State::Listening, SPEAK);
                self.issued = now;
                Action::Wait
            }
            Phase::Request => command(text),
            _ => Action::Reset,
        }
    }

    fn begin_decode(&mut self, d: &Deps, now: Instant) -> oneshot::Sender<Option<String>> {
        // Couper dès la fin de phrase, sans prendre la suite ni le bip dans le tampon.
        d.audio_state.lock().expect("audio").hands_free = None;
        self.listening = None;
        self.issued = now;
        self.utterance = Utterance::default();
        self.samples.clear();
        if self.awake() {
            d.hud.status(hud::State::Thinking, "Transcription · touche de parole pour annuler");
        }
        let (tx, rx) = oneshot::channel();
        self.decoding = Some(rx);
        tx
    }

    fn tick(&mut self, d: &Deps, now: Instant) -> Action {
        if let Some(rx) = &mut self.decoding {
            let expected = if self.phase == Phase::Request { hud::State::Thinking } else { hud::State::Listening };
            if d.hud.state() != expected || !self.shown.load(Ordering::Acquire) { return Action::Reset; }
            let result = match rx.try_recv() {
                Ok(Some(text)) => text,
                Err(oneshot::error::TryRecvError::Empty) if now.duration_since(self.issued) < Duration::from_secs(15) => return Action::Wait,
                _ => return Action::Error,
            };
            self.decoding = None;
            return self.decoded(&result, &d.hud, now);
        }
        if d.hud.state() != hud::State::Listening { return Action::Reset; }
        if !self.shown.load(Ordering::Acquire) {
            if self.listening.is_some() || now.duration_since(self.issued) > Duration::from_secs(2) { return Action::Reset; }
            return Action::Wait;
        }
        if self.phase == Phase::Cue {
            self.phase = Phase::Request;
            if config::get().audio.cues { d.voice.wake_cue(); }
        }
        let cap = d.native_rate as usize / 2;
        let Some(started) = self.listening else {
            if d.voice.wake_pending() {
                return if now.duration_since(self.issued) > Duration::from_secs(2) { Action::Reset } else { Action::Wait };
            }
            // Commencer à neuf, sans le pré-roll de la touche ni le mot « Albert ».
            self.listening = Some(now);
            self.last_audio = now;
            d.audio_state.lock().expect("audio").hands_free = Some(Vec::with_capacity(cap));
            return Action::Wait;
        };
        if now.duration_since(self.last_audio) > GAP { return Action::Reset; }
        self.samples.clear();
        {
            let mut audio = d.audio_state.lock().expect("audio");
            let Some(buf) = &mut audio.hands_free else { return Action::Reset };
            if buf.len() >= cap { return Action::Reset; }
            if buf.is_empty() { return Action::Wait; }
            std::mem::swap(&mut self.samples, buf);
        }
        self.last_audio = now;
        let wake = self.phase == Phase::Wake;
        match self.utterance.feed(&self.samples, d.native_rate, wake) {
            Segment::Waiting if !wake && !self.utterance.active() && now.duration_since(started) >= START_LIMIT => Action::Reset,
            Segment::Waiting => Action::Wait,
            Segment::Discard if wake => Action::Wait,
            Segment::Discard => Action::Reset,
            Segment::Speech(samples) => {
                let tx = self.begin_decode(d, now);
                tokio::task::spawn_blocking(move || {
                    let text = stt::transcribe_loaded(&samples, || tx.is_closed()).ok();
                    let _ = tx.send(text);
                });
                Action::Wait
            }
        }
    }
}

pub(super) fn enabled(cfg: &config::Config) -> bool {
    cfg.language == Language::Fr && cfg.audio.hands_free
}

impl Orchestrator {
    pub(super) fn drop_listener(&mut self) {
        if let Some(session) = self.listener.take() {
            if session.awake() { self.deps.voice.stop_wake_cue(); }
            self.deps.audio_state.lock().expect("audio").hands_free = None;
            if matches!(self.deps.hud.state(), hud::State::Listening | hud::State::Thinking) {
                self.deps.hud.status(hud::State::Ready, "");
            }
        }
    }

    pub(super) fn suspend_listener(&mut self) {
        self.drop_listener();
        self.free_paused = true;
        if self.idle() { self.deps.hud.status(hud::State::Ready, PAUSED); }
    }

    pub(super) fn listen_idle(&mut self) {
        if self.free_paused || self.cancel_press || !enabled(&config::get()) || !self.agent_ready || !self.idle()
            || self.deps.confirm.is_pending() || stt::loaded().is_none() || !self.deps.voice.quiet_for_listening()
            || !hud::session_unlocked() || !hud::visible() {
            self.drop_listener();
            return;
        }
        let now = Instant::now();
        if self.listener.is_none() {
            if self.deps.hud.state() == hud::State::Ready { self.listener = Some(Session::new(&self.deps.hud, now)); }
            return;
        }
        let session = self.listener.as_mut().expect("écoute active");
        match session.tick(&self.deps, now) {
            Action::Wait => (),
            Action::Reset => self.drop_listener(),
            Action::Suspend => self.suspend_listener(),
            Action::Error => {
                self.suspend_listener();
                self.deps.hud.status(hud::State::Error, stt::load_error());
            }
            Action::Send(text) => {
                if session.shown.load(Ordering::Acquire) && self.deps.voice.quiet_for_listening()
                    && hud::session_unlocked() && hud::visible() {
                    self.start_turn(Input::HandsFree(text));
                } else { self.drop_listener(); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio, rawinput::PtEvent};

    #[test]
    fn french_opt_in_only_and_no_spoken_approvals() {
        let mut cfg = config::Config::default();
        assert!(!enabled(&cfg));
        cfg.audio.hands_free = true;
        cfg.language = Language::En;
        assert!(!enabled(&cfg));
        cfg.language = Language::Fr;
        assert!(enabled(&cfg));
        for text in ["", "Albert !", "Annule !", "annuler", "oui", "Non.", "password=fake-private-1234", "a\u{202e}bc"] {
            assert_eq!(command(text), Action::Reset);
        }
        assert_eq!(command("arrête l’écoute"), Action::Suspend);
        assert_eq!(command("Quelle heure est-il ?"), Action::Send("Quelle heure est-il ?".into()));
    }

    fn mic(d: &Deps, level: f32) {
        d.audio_state.lock().unwrap().hands_free.as_mut().unwrap().extend([level; 800]);
    }

    fn ready(d: &Deps, now: Instant) -> Session {
        let mut s = Session::new(&d.hud, now);
        s.shown.store(true, Ordering::Release);
        assert_eq!(s.tick(d, now), Action::Wait);
        s
    }

    #[tokio::test]
    async fn only_isolated_albert_plays_one_press_tone_then_captures_one_request() {
        Deps::simulated(async |d, queue, _| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.audio.cues = true;
            let mut s = ready(&d, start);
            for ambient in ["Merci Albert", "Alberta", "Albert, quelle heure est-il ?", "Corrige, bonjour", "Oui"] {
                assert_eq!(s.decoded(ambient, &d.hud, start), Action::Reset);
                assert!(!s.awake() && !d.voice.wake_pending());
            }
            let tx = s.begin_decode(&d, start);
            tx.send(Some("ALBERT !".into())).unwrap();
            assert_eq!(s.tick(&d, start), Action::Wait);
            assert!(s.awake() && !d.voice.wake_pending());
            s.shown.store(true, Ordering::Release);
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert_eq!(s.tick(&d, start), Action::Wait);
            });
            assert!(d.voice.wake_pending() && d.voice.quiet_for_listening());
            assert!(d.audio_state.lock().unwrap().hands_free.is_none());
            let mut tone = vec![0.; 5000];
            {
                let mut playback = queue.lock().unwrap();
                assert_eq!(playback.chunks.len(), 1);
                playback.render(&mut tone, 1);
                assert!(playback.timing.queued.is_none() && playback.timing.callback.is_none());
            }
            assert!(tone.iter().any(|v| *v != 0.) && !d.voice.wake_pending());
            assert!(d.voice.quiet_for_listening()); // pas de délai anti-écho de 650 ms pour ce seul bip
            assert_eq!(s.tick(&d, start + Duration::from_millis(100)), Action::Wait);
            assert!(d.audio_state.lock().unwrap().hands_free.as_ref().unwrap().is_empty());
            let tx = s.begin_decode(&d, start + Duration::from_secs(1));
            assert!(d.audio_state.lock().unwrap().hands_free.is_none());
            tx.send(Some("Quelle heure est-il ?".into())).unwrap();
            assert_eq!(s.tick(&d, start + Duration::from_secs(1)), Action::Send("Quelle heure est-il ?".into()));
            queue.lock().unwrap().push(audio::CUE, vec![0.4].into());
            assert!(!d.voice.quiet_for_listening());
        }).await;
    }

    #[tokio::test]
    async fn quiet_setting_no_tone_timeout_only_before_speech_and_lost_overlay_cancels() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.audio.cues = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                for speak in [false, true] {
                    let mut s = ready(&d, start);
                    s.begin_decode(&d, start).send(Some("Albert.".into())).unwrap();
                    assert_eq!(s.tick(&d, start), Action::Wait);
                    s.shown.store(true, Ordering::Release);
                    assert_eq!(s.tick(&d, start), Action::Wait);
                    assert!(!d.voice.wake_pending());
                    for i in 1..100 {
                        mic(&d, if speak && i >= 94 { 0.3 } else { 0. });
                        assert_eq!(s.tick(&d, start + Duration::from_millis(50*i)), Action::Wait);
                    }
                    mic(&d, if speak { 0.3 } else { 0. });
                    assert_eq!(s.tick(&d, start + START_LIMIT), if speak { Action::Wait } else { Action::Reset });
                    s.shown.store(false, Ordering::Release);
                    assert_eq!(s.tick(&d, start + START_LIMIT), Action::Reset);
                }
            });
        }).await;
    }

    #[tokio::test]
    async fn normal_button_cancels_cue_capture_or_decode_without_tap_or_late_turn() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.audio.hands_free = true;
            cfg.language = Language::Fr;
            cfg.keys.agent = vec!["F13".into()];
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                for stage in 0..3 {
                    let mut s = ready(&orch.deps, start);
                    s.phase = Phase::Request;
                    if stage == 0 { orch.deps.voice.wake_cue(); }
                    let late = (stage == 2).then(|| s.begin_decode(&orch.deps, start));
                    orch.listener = Some(s);
                    orch.on_ptt(PtEvent::KeyDown { vkey: 0x7C }, start);
                    assert!(orch.cancel_press && orch.listener.is_none() && orch.idle());
                    assert!(!orch.deps.voice.wake_pending());
                    orch.on_ptt(PtEvent::KeyDown { vkey: 0x7C }, start);
                    orch.on_ptt(PtEvent::KeyUp { vkey: 0x7C }, start + Duration::from_millis(80));
                    assert!(orch.idle() && !orch.free_paused && !orch.cancel_press);
                    if let Some(tx) = late { assert!(tx.send(Some("trop tard".into())).is_err()); }
                    let a = orch.deps.audio_state.lock().unwrap();
                    assert!(!a.recording && a.hands_free.is_none() && a.capture.is_empty());
                }
                orch.listener = Some(ready(&orch.deps, start));
                orch.escape(Some(start));
                assert!(orch.free_paused && orch.listener.is_none());
                orch.start_recording(start);
                assert!(orch.deps.audio_state.lock().unwrap().recording);
            });
        }).await;
    }
}
