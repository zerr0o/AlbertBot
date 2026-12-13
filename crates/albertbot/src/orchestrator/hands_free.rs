//! Écoute facultative en français. Aucune transcription ambiante ne passe dans
//! le journal, le modèle ou les outils. Seul l’aperçu final peut ouvrir un tour.
use super::{Deps, Input, Orchestrator, config, hud, stt, utterance::{Segment, Utterance}};
use crate::i18n::Language;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::sync::oneshot;

const LISTEN: &str = "Micro actif · dites « Albert, … » · Échap : suspendre";
const PAUSED: &str = "Mains libres suspendu · touche de parole disponible";
const REVIEW: Duration = Duration::from_secs(2);
const GAP: Duration = Duration::from_millis(450);

#[derive(Debug, PartialEq)]
enum Action { Wait, Reset, Suspend, Error, Send(String) }

/// Une instance par écoute ininterrompue. La supprimer invalide aussi le
/// récepteur d’une transcription native qui se terminerait après Échap.
pub(super) struct Session {
    shown: Arc<AtomicBool>,
    issued: Instant,
    readable: Option<Instant>,
    last_audio: Instant,
    utterance: Utterance,
    decoding: Option<oneshot::Receiver<Option<String>>>,
    draft: Option<String>,
    samples: Vec<f32>,
}

fn prefix<'a>(s: &'a str, expected: &str) -> Option<&'a str> {
    let sep = |c: char| c.is_whitespace() || ",.;:!?…".contains(c);
    let end = s.find(sep).unwrap_or(s.len());
    (s[..end].to_lowercase() == expected).then(|| s[end..].trim_start_matches(sep))
}

/// Hors aperçu, « Albert » doit être le premier mot entier. Pendant l’aperçu,
/// une correction remplace tout, aucune concaténation avec la demande initiale.
fn request(text: &str, correcting: bool) -> Result<String, Action> {
    let text = text.trim();
    let addressed = prefix(text, "albert");
    let mut body = if correcting { addressed.unwrap_or(text) } else { addressed.ok_or(Action::Reset)? };
    if correcting {
        if let Some(new) = prefix(body, "corrige").or_else(|| prefix(body, "correction")) {
            body = new;
        } else if addressed.is_none() {
            return Err(Action::Reset); // « annule » ou correction mal comprise : rien ne part.
        }
    }
    let words = body.trim_end_matches(|c: char| c.is_whitespace() || ",.;:!?…".contains(c)).to_lowercase();
    if matches!(words.as_str(), "stop" | "arrête l'écoute" | "arrête l’écoute" | "suspends l'écoute" | "suspends l’écoute") {
        return Err(Action::Suspend);
    }
    if matches!(words.as_str(), "" | "annule" | "annuler" | "non" | "oui" | "corrige" | "correction")
        || body.contains(['\n', '\r', '\t']) || !body.chars().any(char::is_alphabetic) || body.chars().count() > 96
        || !crate::confirm::safe_text(body) { return Err(Action::Reset); }
    Ok(body.into())
}

impl Session {
    fn new(hud: &hud::Handle, now: Instant) -> Self {
        Self {
            shown: hud.present(hud::State::Listening, LISTEN), issued: now,
            readable: None, last_audio: now, utterance: Utterance::default(),
            decoding: None, draft: None, samples: Vec::new(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.utterance.active() || self.decoding.is_some() || self.draft.is_some()
    }

    fn preview(&mut self, text: &str, hud: &hud::Handle, now: Instant) -> Action {
        let body = match request(text, self.draft.is_some()) {
            Ok(value) => value,
            Err(action) => return action,
        };
        let prompt = format!("« {body} » · 2 s : Corrige… ou Annule");
        self.shown = hud.present(hud::State::Listening, &prompt);
        self.readable = None;
        self.issued = now;
        self.draft = Some(body);
        Action::Wait
    }

    fn begin_decode(&mut self, hud: &hud::Handle, now: Instant) -> oneshot::Sender<Option<String>> {
        // L'écoute reste signalée et armée : la parole qui suit ne doit pas
        // disparaître pendant la transcription ou le changement d'aperçu.
        self.shown = hud.present(hud::State::Listening, "Micro actif · transcription locale · parler annule");
        self.readable = None;
        self.issued = now;
        let (tx, rx) = oneshot::channel();
        self.decoding = Some(rx);
        tx
    }

    fn tick(&mut self, d: &Deps, now: Instant) -> Action {
        if d.hud.state() != hud::State::Listening { return Action::Reset; }
        if !self.shown.load(Ordering::Acquire) {
            if self.readable.is_some() || now.duration_since(self.issued) > REVIEW { return Action::Reset; }
            return Action::Wait;
        }
        let cap = d.native_rate as usize / 2;
        if self.readable.is_none() {
            // Pas de reprise du pré-roll PTT : aucun son d’avant le témoin vert.
            self.readable = Some(now);
            self.last_audio = now;
            d.audio_state.lock().expect("audio").hands_free.get_or_insert_with(|| Vec::with_capacity(cap));
            return Action::Wait;
        }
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
        let was_active = self.utterance.active();
        let segment = self.utterance.feed(&self.samples, d.native_rate);
        if let Some(rx) = &mut self.decoding {
            // Traiter l'audio avant même un résultat STT déjà prêt. La fenêtre
            // glissante détecte aussi une intervention répartie sur plusieurs blocs.
            if self.utterance.active() || !matches!(segment, Segment::Waiting) { return Action::Reset; }
            let result = match rx.try_recv() {
                Ok(Some(text)) => text,
                Err(oneshot::error::TryRecvError::Empty) if now.duration_since(self.issued) < Duration::from_secs(15) => return Action::Wait,
                _ => return Action::Error,
            };
            self.decoding = None;
            return self.preview(&result, &d.hud, now);
        }
        match segment {
            // Une correction inaudible ne doit jamais valider le texte précédent.
            Segment::Waiting if was_active && !self.utterance.active() && self.draft.is_some() => return Action::Reset,
            Segment::Waiting => (),
            Segment::Discard => {
                if self.draft.take().is_some() {
                    self.shown = d.hud.present(hud::State::Listening, LISTEN);
                    self.readable = None;
                    self.issued = now;
                    d.audio_state.lock().expect("audio").hands_free = None;
                }
                return Action::Wait;
            }
            Segment::Speech(samples) => {
                let tx = self.begin_decode(&d.hud, now);
                tokio::task::spawn_blocking(move || {
                    let text = stt::transcribe_loaded(&samples, || tx.is_closed()).ok();
                    let _ = tx.send(text);
                });
                return Action::Wait;
            }
        }
        // Marge pour la latence du micro, le tick de 50 ms et la détection de parole.
        if self.draft.is_some() && self.readable.is_some_and(|t| now.duration_since(t) >= REVIEW + Duration::from_millis(400))
            && self.utterance.quiet() {
            if let Some(body) = self.draft.take() { return Action::Send(body); }
        }
        Action::Wait
    }
}

pub(super) fn enabled(cfg: &config::Config) -> bool {
    cfg.language == Language::Fr && cfg.audio.hands_free
}

impl Orchestrator {
    pub(super) fn drop_listener(&mut self) {
        if self.listener.take().is_some() {
            self.deps.audio_state.lock().expect("audio").hands_free = None;
            if self.deps.hud.state() == hud::State::Listening {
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
        if self.free_paused || !enabled(&config::get()) || !self.agent_ready || !self.idle()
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

    #[test]
    fn french_only_deliberate_address_no_ambient_text_or_confirmation() {
        let mut cfg = config::Config::default();
        assert!(!enabled(&cfg));
        cfg.audio.hands_free = true;
        cfg.language = Language::En;
        assert!(!enabled(&cfg));
        cfg.language = Language::Fr;
        assert!(enabled(&cfg));
        for ambient in ["Merci Albert", "Alberta, écris", "Albert", "Albert ?", "Oui", "Albert, oui.",
            "Albert, non", "Corrige, bonjour", "Albert, password=fake-private-1234", "Albert, a\u{202e}bc"] {
            assert_eq!(request(ambient, false), Err(Action::Reset));
        }
        assert_eq!(request("ALBERT, Quelle heure est-il ?", false), Ok("Quelle heure est-il ?".into()));
        assert_eq!(request("Albert, stop !", false), Err(Action::Suspend));
        assert_eq!(request("Albert, arrête l’écoute.", false), Err(Action::Suspend));
        for correction in ["Annule !", "Annuler", "corrige", "non", "oui", "", "phrase mal comprise"] {
            assert_eq!(request(correction, true), Err(Action::Reset));
        }
        assert_eq!(request("Albert, corrige : lis mes notifications.", true), Ok("lis mes notifications.".into()));
        assert_eq!(request(&format!("Albert, {}", "x".repeat(97)), false), Err(Action::Reset));
    }

    fn silence(d: &Deps) {
        let mut audio = d.audio_state.lock().unwrap();
        audio.hands_free.as_mut().unwrap().extend([0.; 800]);
    }

    #[tokio::test]
    async fn review_starts_only_after_display_and_only_the_replacement_can_leave() {
        Deps::simulated(async |d, _, messages| {
            let start = Instant::now();
            let mut s = Session::new(&d.hud, start);
            let Some(hud::AppMsg::Status { presented: Some(flag), .. }) = messages.try_iter().last() else { panic!() };
            assert_eq!(s.tick(&d, start), Action::Wait);
            assert!(d.audio_state.lock().unwrap().hands_free.is_none());
            flag.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, start), Action::Wait);
            assert!(d.audio_state.lock().unwrap().hands_free.is_some());
            assert_eq!(s.preview("Albert, première demande.", &d.hud, start), Action::Wait);
            let shown = start + Duration::from_secs(1);
            assert_eq!(s.tick(&d, shown), Action::Wait);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, shown), Action::Wait);
            for i in 1..=40 {
                silence(&d);
                assert_eq!(s.tick(&d, shown + Duration::from_millis(i*50)), Action::Wait);
            }
            // La correction a commencé avant l'envoi : l'ancien texte reste bloqué.
            let mut now = shown + REVIEW;
            for _ in 0..5 {
                d.audio_state.lock().unwrap().hands_free.as_mut().unwrap().extend([0.3; 800]);
                now += Duration::from_millis(50);
                assert_eq!(s.tick(&d, now), Action::Wait);
            }
            assert!(s.utterance.active());
            s.utterance = Utterance::default();
            assert_eq!(s.preview("Corrige, deuxième demande.", &d.hud, now), Action::Wait);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, now), Action::Wait);
            for i in 1..=47 {
                silence(&d);
                assert_eq!(s.tick(&d, now + Duration::from_millis(50*i)), Action::Wait);
            }
            silence(&d);
            assert_eq!(s.tick(&d, now + Duration::from_millis(2400)), Action::Send("deuxième demande.".into()));
            assert!(s.draft.is_none());
        }).await;
    }

    #[tokio::test]
    async fn speech_during_decoding_wins_even_if_the_transcript_is_ready() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            let mut s = Session::new(&d.hud, start);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, start), Action::Wait);
            let tx = s.begin_decode(&d.hud, start);
            assert_eq!(d.hud.state(), hud::State::Listening);
            // Début d’« annule » pendant le changement du bandeau, puis 40 ms de plus.
            d.audio_state.lock().unwrap().hands_free.as_mut().unwrap().extend([0.3; 640]);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, start + Duration::from_millis(40)), Action::Wait);
            d.audio_state.lock().unwrap().hands_free.as_mut().unwrap().extend([0.3; 640]);
            tx.send(Some("Albert, ancienne demande.".into())).unwrap();
            assert_eq!(s.tick(&d, start + Duration::from_millis(80)), Action::Reset);
            assert!(s.draft.is_none());
        }).await;
    }

    #[tokio::test]
    async fn delayed_microphone_must_not_submit_on_the_first_frame_of_a_correction() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            let mut s = Session::new(&d.hud, start);
            s.preview("Albert, quelle heure est-il ?", &d.hud, start);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, start), Action::Wait);
            // Le micro livre encore du silence bien après les 2 s affichées.
            for i in 1..=47 {
                silence(&d);
                assert_eq!(s.tick(&d, start + Duration::from_millis(50*i)), Action::Wait);
            }
            // 20 ms de voix à 2,4 s : pas encore assez pour le seuil de 60 ms.
            let mut audio = d.audio_state.lock().unwrap();
            let buf = audio.hands_free.as_mut().unwrap();
            buf.extend([0.; 480]);
            buf.extend([0.3; 320]);
            drop(audio);
            assert_eq!(s.tick(&d, start + Duration::from_millis(2400)), Action::Wait);
            assert!(!s.utterance.active());
            d.audio_state.lock().unwrap().hands_free.as_mut().unwrap().extend([0.3; 800]);
            assert_eq!(s.tick(&d, start + Duration::from_millis(2450)), Action::Wait);
            assert!(s.utterance.active());
        }).await;
    }

    #[tokio::test]
    async fn obscured_review_missing_audio_or_escape_drops_pending_request_and_late_stt() {
        Deps::simulated(async |d, queue, _| {
            let start = Instant::now();
            let mut s = Session::new(&d.hud, start);
            s.preview("Albert, quelle heure est-il ?", &d.hud, start);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, start), Action::Wait);
            s.shown.store(false, Ordering::Release);
            assert_eq!(s.tick(&d, start + REVIEW), Action::Reset);
            s.shown.store(true, Ordering::Release);
            assert_eq!(s.tick(&d, start + REVIEW), Action::Reset);
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            let (tx, rx) = oneshot::channel();
            s.decoding = Some(rx);
            orch.listener = Some(s);
            config::TEST_CONFIG.sync_scope(cfg.into(), || orch.escape(Some(start)));
            assert!(orch.free_paused && orch.listener.is_none() && orch.idle());
            assert!(tx.send(Some("Albert, trop tard".into())).is_err());
            assert!(orch.deps.audio_state.lock().unwrap().hands_free.is_none());
            assert!(orch.deps.voice.quiet_for_listening());
            queue.lock().unwrap().last_output = Some(Instant::now());
            assert!(!orch.deps.voice.quiet_for_listening());
            queue.lock().unwrap().last_output = Some(Instant::now() - Duration::from_secs(1));
            assert!(orch.deps.voice.quiet_for_listening());
            queue.lock().unwrap().push(crate::audio::CUE, vec![0.4].into());
            assert!(!orch.deps.voice.quiet_for_listening());
            orch.start_recording(start);
            assert!(orch.deps.audio_state.lock().unwrap().recording);
        }).await;
    }
}
