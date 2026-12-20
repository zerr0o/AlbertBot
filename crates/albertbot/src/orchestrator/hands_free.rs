//! Mot de réveil isolé ou réponse finale jouée, bip, une seule phrase puis bip de fin.
//! La veille ne transmet jamais le texte ambiant au modèle.
use super::{Deps, Input, LiveText, Orchestrator, config, hud, stt, utterance::{Kind, Segment, Utterance}};
use crate::i18n::tr;
#[cfg(test)]
use crate::i18n::Language;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::sync::oneshot;

fn listen_hint() -> String {
    let cfg = config::get();
    let name = cfg.audio.wake_word.trim();
    crate::tr_fmt!("Micro actif · dites « {name} » seul", "Mic on · say “{name}” on its own")
}

fn speak_hint() -> &'static str {
    tr("Parlez · touche de parole pour annuler", "Speak · talk key to cancel")
}

fn is_wake(text: &str) -> bool {
    let cfg = config::get();
    cfg.audio.valid_wake_word() && crate::confirm::safe_text(text.trim())
        && super::spoken_words(text) == super::spoken_words(&cfg.audio.wake_word)
}
const START_LIMIT: Duration = Duration::from_secs(5);
const GAP: Duration = Duration::from_millis(450);
/// Jugement « phrase inachevée » : au-delà, comportement habituel (envoi).
const VERDICT_LIMIT: Duration = Duration::from_millis(1_500);
/// Attente de la suite d’une phrase jugée inachevée, sans nouveau bip.
const CONTINUE_LIMIT: Duration = Duration::from_secs(3);
/// Plafond commun à la phrase et à sa suite (16 kHz).
const TOTAL_SAMPLES: usize = 60 * 16_000;

/// Interrompre la session abandonne aussi le jugement en cours.
struct Verdict { rx: oneshot::Receiver<bool>, task: tokio::task::AbortHandle }

impl Drop for Verdict {
    fn drop(&mut self) { self.task.abort(); }
}

/// Phrase finale qui semble inachevée : jugement local à la session, puis
/// une seule attente de la suite. Jamais de second jugement ni d’envoi partiel.
struct Fragment {
    text: String,
    /// Échantillons 16 kHz déjà transcrits.
    spoken: usize,
    verdict: Option<Verdict>,
    /// Fin de l’attente, une fois la phrase jugée inachevée.
    until: Option<Instant>,
}

fn continue_hint() -> &'static str {
    tr("Continuez · touche de parole pour annuler", "Go on · talk key to cancel")
}

/// Fin d’une phrase coupée (« … », « ... », virgule) retirée avant la suite.
fn join(first: &str, rest: &str) -> String {
    format!("{} {}", first.trim_end_matches(|c: char| c.is_whitespace() || "….,".contains(c)), rest.trim())
}

#[derive(Debug, PartialEq)]
enum Action { Wait, Reset, End, Suspend, Error, Send(String) }

#[derive(Debug, PartialEq, Clone, Copy)]
enum Phase { Wake, Cue, Request }

/// Supprimer la session ferme aussi le récepteur d’un décodage tardif.
pub(super) struct Session {
    phase: Phase,
    follow_up: bool,
    dialogue: super::Dialogue,
    shown: Arc<AtomicBool>,
    issued: Instant,
    listening: Option<Instant>,
    last_audio: Instant,
    utterance: Utterance,
    live: LiveText,
    decoding: Option<oneshot::Receiver<Option<String>>>,
    samples: Vec<f32>,
    /// Rétablie à la fin de chaque capture ou à l’abandon de la session.
    mute: crate::sysaudio::CaptureMute,
    /// Échantillons 16 kHz du dernier énoncé envoyé au décodage.
    decoded_len: usize,
    fragment: Option<Fragment>,
}

fn words(text: &str) -> String {
    text.trim().trim_end_matches(|c: char| c.is_whitespace() || ",.;:!?…".contains(c)).to_lowercase()
}

/// Casse, blancs et ponctuation ignorés ; « okay », « O.K. » et « o k » valent « ok ».
fn phrase(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut words: Vec<&str> = Vec::new();
    for word in lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        match (words.last().copied(), word) {
            (Some("o"), "k") => *words.last_mut().expect("mot") = "ok",
            (_, "okay") => words.push("ok"),
            _ => words.push(word),
        }
    }
    words.join(" ")
}

/// Fin volontaire de l’échange, sans tour ni action : le texte final entier
/// égale une phrase de `cfg.audio.end_phrases`. Jamais une demande plus longue.
pub(super) fn ends_exchange(text: &str, phrases: &[String]) -> bool {
    let said = phrase(text);
    !said.is_empty() && phrases.iter().any(|p| phrase(p) == said)
}

fn command(text: &str, follow_up: bool, end_phrases: &[String]) -> Action {
    let body = text.trim();
    if ends_exchange(body, end_phrases) { return Action::End; }
    if is_wake(body) { return Action::Reset; }
    match words(body).as_str() {
        "arrête l'écoute" | "arrête l’écoute" | "suspends l'écoute" | "suspends l’écoute"
        | "pause listening" | "stop listening" => Action::Suspend,
        "" | "annule" | "annuler" | "cancel" => Action::Reset,
        "non" | "oui" | "yes" | "no" if !follow_up => Action::Reset,
        // La durée borne déjà la demande. Seul l’affichage du HUD est abrégé.
        _ if !body.chars().any(char::is_alphabetic) || !crate::confirm::safe_text(body) => Action::Reset,
        _ => Action::Send(body.into()),
    }
}

impl Session {
    fn new(hud: &hud::Handle, now: Instant, follow_up: bool) -> Self {
        let (phase, shown) = if follow_up {
            (Phase::Cue, hud.listen(hud::Face::Strip, speak_hint()))
        } else {
            (Phase::Wake, hud.listen(hud::Face::Standby, &listen_hint()))
        };
        Self {
            phase, follow_up, dialogue: Default::default(), shown, issued: now,
            listening: None, last_audio: now, utterance: Utterance::default(),
            decoding: None, live: LiveText::default(), samples: Vec::new(), mute: Default::default(),
            decoded_len: 0, fragment: None,
        }
    }

    pub(super) fn awake(&self) -> bool { self.phase != Phase::Wake }

    pub(super) fn busy(&self) -> bool {
        self.awake() || self.utterance.active() || self.decoding.is_some()
    }

    // Seulement après activation. Aucun texte, échantillon ni événement ambiant.
    pub(super) fn trace(&self, d: &Deps, now: Instant, code: &'static str) {
        if self.awake() {
            let ms = now.saturating_duration_since(self.listening.unwrap_or(self.issued)).as_millis();
            d.lat.event("hands_free", serde_json::json!({"code":code, "ms":ms}));
        }
    }

    fn reset(&self, d: &Deps, now: Instant, code: &'static str) -> Action {
        self.trace(d, now, code);
        Action::Reset
    }

    fn arm(&mut self, d: &Deps, now: Instant) {
        self.listening = Some(now);
        self.last_audio = now;
        d.audio_state.lock().expect("audio").hands_free = Some(Vec::with_capacity(d.native_rate as usize / 2));
    }

    /// Veille seule sous son bandeau d’écoute : un incident technique jette
    /// tampon, parole et décodage sans repasser par Prêt. Un témoin perdu est
    /// remplacé une seule fois ; aucun tampon avant son acquittement. Sinon,
    /// remise à zéro complète.
    fn standby(&mut self, d: &Deps, now: Instant, code: &'static str) -> Action {
        if self.awake() || d.hud.state() != hud::State::Listening { return self.reset(d, now, code); }
        self.decoding = None;
        self.utterance = Utterance::default();
        self.live = LiveText::default();
        self.samples.clear();
        self.issued = now;
        if self.shown.load(Ordering::Acquire) { self.arm(d, now); } else {
            d.audio_state.lock().expect("audio").hands_free = None;
            self.listening = None;
            self.shown = d.hud.listen(hud::Face::Standby, &listen_hint());
        }
        Action::Wait
    }

    /// N'enregistrer que la catégorie, jamais les mots ni un extrait audio.
    fn rejected(&self, d: &Deps, text: &str, now: Instant) {
        let reason = match words(text).as_str() {
            "annule" | "annuler" | "cancel" => "hf_cancel",
            "non" | "oui" | "yes" | "no" => "hf_rejected",
            _ if is_wake(text) => "hf_rejected",
            _ if !crate::confirm::safe_text(text.trim()) => "hf_filtered",
            _ => "hf_unclear",
        };
        self.trace(d, now, reason);
    }

    fn decoded(&mut self, text: &str, hud: &hud::Handle, now: Instant) -> Action {
        match self.phase {
            Phase::Wake if is_wake(text) => {
                self.phase = Phase::Cue;
                self.shown = hud.listen(hud::Face::Strip, speak_hint());
                self.issued = now;
                Action::Wait
            }
            // Le tampon est déjà désarmé. Réutiliser le témoin affiché, sans
            // clignotement Prêt → Écoute à chaque conversation de fond.
            Phase::Wake => Action::Wait,
            Phase::Request => command(text, self.follow_up, &config::get().audio.end_phrases),
            Phase::Cue => Action::Reset,
        }
    }

    fn finish_capture(&mut self, d: &Deps, now: Instant) {
        // Désarmer avant le bip pour qu’il n’entre jamais dans le tampon.
        d.audio_state.lock().expect("audio").hands_free = None;
        self.mute = Default::default(); // avant le bip de fin et la transcription finale
        self.trace(d, now, "hf_captured");
        self.listening = None;
        if self.awake() {
            // La suite d’une phrase inachevée ne rejoue aucun bip.
            if config::get().audio.cues && self.fragment.is_none() { d.voice.cue(false); }
            d.hud.status(hud::State::Thinking, tr("Transcription · touche de parole pour annuler", "Transcribing · talk key to cancel"));
        }
    }

    fn begin_decode(&mut self, d: &Deps, now: Instant) -> oneshot::Sender<Option<String>> {
        // Dans la première seconde de reprise (500 ms de silence inclus), un
        // son bref peut être du bruit ou un vrai « oui ». Vérifier sans couper
        // le micro, changer de témoin ni renouveler le délai de cinq secondes.
        let early = self.follow_up && self.fragment.is_none() && self.listening.is_some_and(|t| now.duration_since(t) < Duration::from_secs(1));
        self.live = LiveText::default(); // annuler l’aperçu avant de demander le moteur
        if !early { self.finish_capture(d, now); }
        self.issued = now;
        self.last_audio = now;
        self.utterance = Utterance::default();
        self.samples.clear();
        let (tx, rx) = oneshot::channel();
        self.decoding = Some(rx);
        tx
    }

    fn tick(&mut self, d: &Deps, now: Instant) -> Action {
        if let Some(rx) = &mut self.decoding {
            let checking = self.listening.is_some();
            let final_request = self.phase == Phase::Request && !checking;
            let expected = if final_request { hud::State::Thinking } else { hud::State::Listening };
            // Une minute de parole peut dépasser les 15 s de décodage sur CPU.
            let timeout = Duration::from_secs(if final_request { 75 } else { 15 });
            if d.hud.state() != expected || !self.shown.load(Ordering::Acquire) { return self.standby(d, now, "hf_hud"); }
            match rx.try_recv() {
                Ok(Some(text)) => {
                    self.decoding = None;
                    if checking && words(&text).is_empty() {
                        self.trace(d, now, "hf_empty");
                    } else {
                        let action = self.decoded(&text, &d.hud, now);
                        let action = if checking { action } else { self.settle(d, action, now) };
                        if checking && matches!(action, Action::Send(_)) { self.finish_capture(d, now); }
                        // Veille : réarmer tout de suite sous le témoin vérifié ci-dessus.
                        if !self.awake() { self.arm(d, now); }
                        if action == Action::Reset { self.rejected(d, &text, now); }
                        if action == Action::End { self.trace(d, now, "hf_end"); }
                        return action;
                    }
                }
                Err(oneshot::error::TryRecvError::Empty) if now.duration_since(self.issued) < timeout => {
                    if !checking { return Action::Wait; }
                }
                _ => return Action::Error,
            }
            // Continuer à vider le tampon pendant la vérification : ne pas
            // perdre le premier mot prononcé entre-temps.
        }
        if d.hud.state() != hud::State::Listening { return self.reset(d, now, "hf_hud"); }
        if !self.shown.load(Ordering::Acquire) {
            // Veille : attendre l’acquittement, sans tampon ni Prêt intermédiaire.
            if !self.awake() { return if self.listening.is_some() { self.standby(d, now, "hf_hud") } else { Action::Wait }; }
            if self.listening.is_some() || now.duration_since(self.issued) > Duration::from_secs(2) { return self.reset(d, now, "hf_hud"); }
            return Action::Wait;
        }
        if self.phase == Phase::Cue {
            self.phase = Phase::Request;
            if config::get().audio.cues { d.voice.wake_cue(); }
        }
        let Some(started) = self.listening else {
            if d.voice.wake_pending() || (self.fragment.is_some() && !d.voice.quiet_for_listening(false)) {
                return if now.duration_since(self.issued) > Duration::from_secs(2) { self.reset(d, now, "hf_output") } else { Action::Wait };
            }
            // Commencer à neuf, sans le pré-roll de la touche ni le mot « Albert ».
            self.trace(d, now, if self.follow_up { "hf_follow_up" } else { "hf_request" });
            // Après le bip d’ouverture (ou tout de suite sans bips), relance comprise, jamais en veille.
            if self.phase == Phase::Request && config::get().dictation.mute_output {
                self.mute = crate::sysaudio::CaptureMute::now();
            }
            self.arm(d, now);
            return Action::Wait;
        };
        let wake = self.phase == Phase::Wake;
        let kind = if wake { Kind::Wake } else if self.follow_up { Kind::Reply } else { Kind::Request };
        let segment = match self.drain(d, now) {
            Err(action) => return action,
            Ok(false) if self.fragment.is_none() => return Action::Wait,
            Ok(false) => Segment::Waiting,
            Ok(true) => self.utterance.feed(&self.samples, d.native_rate, kind),
        };
        if let Some(first) = &self.fragment {
            let heard = match &segment {
                Segment::Speech(samples) => samples.len(),
                _ => self.utterance.live_samples().len() * 16_000 / d.native_rate.max(1) as usize,
            };
            if first.spoken + heard > TOTAL_SAMPLES { return self.give_up(d, now, "hf_too_long", too_long()); }
            // La parole déjà commencée prime sur un verdict arrivé pendant ce bloc.
            if matches!(segment, Segment::Waiting) && !self.utterance.active() {
                return self.continuation(d, now);
            }
        }
        match segment {
            Segment::Waiting if !wake && !self.utterance.active() && now.duration_since(started) >= START_LIMIT => {
                // Désarmer et rétablir la sortie avant le bip, sans simuler une transcription.
                d.audio_state.lock().expect("audio").hands_free = None;
                self.mute = Default::default();
                self.listening = None;
                if config::get().audio.cues { d.voice.cue(false); }
                self.reset(d, now, "hf_timeout")
            }
            Segment::Waiting => {
                if !wake && self.decoding.is_none() {
                    if self.utterance.active() {
                        self.live.tick(d, Some((self.utterance.live_samples(), &self.shown)));
                    } else if self.live.sampled != 0 {
                        // Un bruit bref écarté ne doit pas laisser de mots sur la prise suivante.
                        self.live = LiveText::default();
                        d.hud.live_text("", Some(&self.shown));
                    }
                }
                Action::Wait
            }
            Segment::TooLong => self.give_up(d, now, "hf_too_long", too_long()),
            Segment::Discard if wake => Action::Wait,
            Segment::Discard => self.reset(d, now, "hf_discard"),
            // Ne jamais écraser une transcription encore en cours (p. ex. « annule »).
            Segment::Speech(_) if self.decoding.is_some() => self.standby(d, now, "hf_overflow"),
            Segment::Speech(samples) => self.transcribe(d, now, samples),
        }
    }

    /// Vide le tampon du micro. `Ok(false)` : rien de neuf ; `Err` : trou de
    /// flux ou débordement, avec l’action de repli.
    fn drain(&mut self, d: &Deps, now: Instant) -> Result<bool, Action> {
        self.samples.clear();
        {
            let mut audio = d.audio_state.lock().expect("audio");
            if let Some(buf) = &mut audio.hands_free {
                std::mem::swap(&mut self.samples, buf);
            } else {
                drop(audio);
                return Err(self.standby(d, now, "hf_audio_gap"));
            }
        }
        if self.samples.len() >= d.native_rate as usize / 2 { return Err(self.standby(d, now, "hf_overflow")); }
        // Un tick retardé n'est pas une panne du micro si les échantillons sont là.
        let pending = Duration::from_secs_f64(self.samples.len() as f64 / d.native_rate as f64);
        if now.duration_since(self.last_audio) > GAP + pending { return Err(self.standby(d, now, "hf_audio_gap")); }
        if self.samples.is_empty() { return Ok(false); }
        self.last_audio = now;
        Ok(true)
    }

    fn transcribe(&mut self, d: &Deps, now: Instant, samples: Vec<f32>) -> Action {
        self.decoded_len = samples.len();
        let tx = self.begin_decode(d, now);
        tokio::task::spawn_blocking(move || {
            let text = stt::transcribe_loaded(&samples, || tx.is_closed()).ok();
            let _ = tx.send(text);
        });
        Action::Wait
    }

    /// Désarme le micro et rétablit la sortie, sans bip ni changement de témoin.
    fn disarm(&mut self, d: &Deps) {
        d.audio_state.lock().expect("audio").hands_free = None;
        self.mute = Default::default();
        self.listening = None;
        self.utterance = Utterance::default();
        self.live = LiveText::default();
    }

    /// Abandon sans envoi : retour en veille sous un message local, en
    /// conservant la garde de fin de phrase (la suite ne sert pas de réveil).
    fn give_up(&mut self, d: &Deps, now: Instant, code: &'static str, message: &str) -> Action {
        self.trace(d, now, code);
        self.live = LiveText::default();
        d.audio_state.lock().expect("audio").hands_free = None;
        self.mute = Default::default();
        self.fragment = None;
        self.phase = Phase::Wake;
        self.follow_up = false;
        self.dialogue = Default::default();
        self.listening = None;
        self.issued = now;
        self.shown = d.hud.present(hud::State::Listening, &format!("{message} · {}", listen_hint()));
        Action::Wait
    }

    /// Phrase finale d’une demande ou d’une relance. Seule une phrase
    /// admissible est jugée ; sa suite éventuelle est jointe, envoyée une fois.
    fn settle(&mut self, d: &Deps, action: Action, now: Instant) -> Action {
        let Some(first) = self.fragment.take() else {
            let Action::Send(text) = action else { return action };
            if !self.checkable(&text) { return Action::Send(text); }
            let (tx, rx) = oneshot::channel();
            let (agent, asked) = (d.agent.clone(), text.clone());
            let task = tokio::spawn(async move { let _ = tx.send(agent.unfinished(&asked).await); }).abort_handle();
            let verdict = Some(Verdict { rx, task });
            self.fragment = Some(Fragment { text, spoken: self.decoded_len, verdict, until: None });
            self.shown = d.hud.listen(hud::Face::Strip, continue_hint());
            self.issued = now;
            return Action::Wait;
        };
        // « annule », fin d’échange ou suspension dits en suite : rien n’est envoyé.
        let Action::Send(rest) = action else { return action };
        let text = join(&first.text, &rest);
        if crate::confirm::safe_text(&text) { Action::Send(text) } else { Action::Reset }
    }

    fn checkable(&self, text: &str) -> bool {
        let cfg = config::get();
        self.phase == Phase::Request && cfg.decision.incomplete && !cfg.decision.provider.is_empty()
            && self.decoded_len + 16_000 < TOTAL_SAMPLES
            && crate::confirm::safe_text(text.trim()) && super::can_check_fragment(text)
    }

    /// Même bandeau et même capture pour le jugement et la suite éventuelle.
    fn continuation(&mut self, d: &Deps, now: Instant) -> Action {
        let first = self.fragment.as_mut().expect("phrase en attente");
        if let Some(v) = &mut first.verdict {
            match v.rx.try_recv() {
                Ok(true) => {
                    first.verdict = None;
                    first.until = Some(now + CONTINUE_LIMIT);
                }
                Err(oneshot::error::TryRecvError::Empty) if now.duration_since(self.issued) < VERDICT_LIMIT => (),
                // Phrase complète, refus, erreur ou délai sans suite : envoi habituel.
                _ => {
                    let text = std::mem::take(&mut first.text);
                    self.fragment = None;
                    self.disarm(d);
                    return Action::Send(text);
                }
            }
        }
        if first.until.is_some_and(|t| now >= t) {
            return self.give_up(d, now, "hf_timeout", tr("Phrase inachevée · rien exécuté", "Unfinished sentence · nothing executed"));
        }
        Action::Wait
    }
}

fn too_long() -> &'static str {
    tr("Plus de 60 s · rien envoyé. Utilisez la touche", "Over 60 s · nothing sent. Hold the talk key")
}

pub(super) fn enabled(cfg: &config::Config) -> bool {
    cfg.audio.hands_free && cfg.audio.valid_wake_word()
}

impl Orchestrator {
    pub(super) fn drop_listener(&mut self) {
        let pending = self.follow_up_until.take().is_some();
        if let Some(session) = self.listener.take() {
            if session.awake() { self.deps.voice.stop_wake_cue(); }
            self.deps.audio_state.lock().expect("audio").hands_free = None;
            if matches!(self.deps.hud.state(), hud::State::Listening | hud::State::Thinking) {
                self.deps.hud.status(hud::State::Ready, "");
            }
        } else if pending && self.state == super::State::Ready && self.turn.is_none()
            && matches!(self.deps.hud.state(), hud::State::Speaking | hud::State::Thinking) {
            // Relance abandonnée avant son témoin : Prêt seulement maintenant.
            self.deps.hud.status(hud::State::Ready, &super::ready_hint(&config::get()));
        }
    }

    fn suspend_listener(&mut self) {
        self.drop_listener();
        self.free_paused = true;
        if self.idle() { self.deps.hud.status(hud::State::Ready, tr("Mains libres suspendu · touche de parole disponible",
            "Hands-free paused · talk key available")); }
    }

    pub(super) fn listen_idle(&mut self) {
        if self.free_paused || self.cancel_press || !enabled(&config::get()) || !self.agent_ready || !self.idle()
            || self.deps.confirm.is_pending() || stt::loaded().is_none() || !self.deps.confirm.available() {
            if let Some(s) = &self.listener { s.trace(&self.deps, Instant::now(), "hf_guard"); }
            self.drop_listener();
            return;
        }
        self.listen_at(Instant::now());
    }

    fn listen_at(&mut self, now: Instant) {
        if self.listener.is_none() {
            // Relance permise : le témoin de fin de réponse reste jusqu’à « Parlez », sans Prêt.
            let pending = self.follow_up_until.as_ref().is_some_and(|(deadline, _)| now < *deadline);
            let shown = match self.deps.hud.state() {
                hud::State::Ready => true,
                hud::State::Speaking | hud::State::Thinking => pending,
                // Erreur de l’agent : lisible un moment, puis veille. Jamais une panne audio.
                hud::State::Error => self.error_until.is_some_and(|t| now >= t) && self.deps.voice.faults.message().is_none(),
                _ => false,
            };
            if !shown || !self.deps.voice.quiet_for_listening(true) {
                self.drop_listener();
                return;
            }
            // Attendre la fin de la réverbération avant même d'afficher « Parlez ».
            if self.deps.voice.quiet_for_listening(false) {
                let pending = self.follow_up_until.take().filter(|(deadline, _)| now < *deadline);
                self.error_until = None;
                let mut session = Session::new(&self.deps.hud, now, pending.is_some());
                if let Some((_, dialogue)) = pending { session.dialogue = dialogue; }
                self.listener = Some(session);
            }
            return;
        }
        let session = self.listener.as_mut().expect("écoute active");
        let captured = session.awake() && (session.decoding.is_some() || session.fragment.is_some()) && session.listening.is_none();
        if !self.deps.voice.quiet_for_listening(captured) {
            session.trace(&self.deps, now, "hf_output");
            self.drop_listener();
            return;
        }
        match session.tick(&self.deps, now) {
            Action::Wait => (),
            // Fin volontaire : fermer la fenêtre, puis veille réactivable par « Albert ».
            Action::Reset | Action::End => self.drop_listener(),
            Action::Suspend => self.suspend_listener(),
            Action::Error => {
                session.trace(&self.deps, now, "hf_stt_error");
                self.suspend_listener();
                self.deps.hud.status(hud::State::Error, stt::load_error());
            }
            Action::Send(text) => {
                if session.listening.is_none() && session.shown.load(Ordering::Acquire) && self.deps.voice.quiet_for_listening(true)
                    && !self.deps.confirm.is_pending() && self.deps.confirm.available() {
                    let dialogue = std::mem::take(&mut session.dialogue);
                    self.start_turn(Input::HandsFree(text, dialogue));
                } else { self.drop_listener(); }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{agent::TurnReply, audio, rawinput::PtEvent};

    #[test]
    fn both_languages_respect_opt_in_and_no_spoken_approvals() {
        let mut cfg = config::Config::default();
        assert!(!enabled(&cfg));
        cfg.audio.hands_free = true;
        cfg.language = Language::En;
        assert!(enabled(&cfg));
        cfg.language = Language::Fr;
        assert!(enabled(&cfg));
        let ends = &cfg.audio.end_phrases;
        assert_eq!(*ends, config::END_PHRASES);
        for text in ["", "Albert !", "Annule !", "annuler", "oui", "Non.", "password=fake-private-1234", "a\u{202e}bc"] {
            assert_eq!(command(text, false, ends), Action::Reset);
            if !matches!(text, "oui" | "Non.") { assert_eq!(command(text, true, ends), Action::Reset); }
        }
        assert_eq!(command("arrête l’écoute", true, ends), Action::Suspend);
        for text in ["merci", " Merci ! ", "OK", "ok.", "Okay", "O.K.", "« O. K. »", "STOP", "Stop…", "stop !",
            "OK, merci", "ok merci.", "Okay, merci !", "O.K. Merci", "Thanks!", "Thank you.", "Okay, thanks!"] {
            assert!(ends_exchange(text, ends), "{text}");
            assert_eq!(command(text, false, ends), Action::End);
            assert_eq!(command(text, true, ends), Action::End);
        }
        for text in ["ok continue", "OK, continue", "merci de lire mes mails", "Merci beaucoup Albert", "stop la musique",
            "Stop, la musique", "", "…", "okk", "stops", "OK merci beaucoup", "merci OK", "o"] {
            assert!(!ends_exchange(text, ends), "{text}");
        }
        assert_eq!(command("stop la musique", false, ends), Action::Send("stop la musique".into()));
        assert_eq!(command("OK, continue", true, ends), Action::Send("OK, continue".into()));
        assert_eq!(command("Quelle heure est-il ?", false, ends), Action::Send("Quelle heure est-il ?".into()));
        // Liste de l’interface : remplace les valeurs par défaut, entrées vides ignorées.
        let custom = ["C’est tout".to_string(), "  ".into(), "Okay thanks".into()];
        for text in ["c'est tout !", "C’EST TOUT", "OK, thanks.", "o.k. thanks"] {
            assert_eq!(command(text, true, &custom), Action::End, "{text}");
        }
        for text in ["Merci", "OK", "Stop", "", "c'est tout pour aujourd'hui"] {
            assert!(!ends_exchange(text, &custom), "{text}");
        }
        assert_eq!(command("Merci", false, &custom), Action::Send("Merci".into()));
        assert!(!ends_exchange("OK", &[]));
    }

    #[tokio::test]
    async fn long_final_request_and_reply_survive_the_end_cue_intact() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            let text = "Explique comment organiser une promenade de deux heures à vélo avec trois enfants et deux adultes, en tenant compte de la météo et des arrêts pour le goûter au bord de la rivière.";
            assert!(text.chars().count() > hud::DETAIL_LIMIT);
            for follow_up in [false, true] {
                let mut s = ready(&d, start);
                s.phase = Phase::Request;
                s.follow_up = follow_up;
                let end = start + Duration::from_secs(20);
                let tx = s.begin_decode(&d, end);
                assert_eq!(d.hud.state(), hud::State::Thinking);
                tx.send(Some(text.into())).unwrap();
                assert_eq!(s.tick(&d, end), Action::Send(text.into()));
                assert!(s.decoding.is_none() && d.audio_state.lock().unwrap().hands_free.is_none());
                assert_eq!(command(&format!("{text} password=fake-private-1234"), follow_up, &config::get().audio.end_phrases), Action::Reset);
            }
        }).await;
    }

    fn mic(d: &Deps, level: f32) {
        d.audio_state.lock().unwrap().hands_free.as_mut().unwrap().extend([level; 800]);
    }

    fn ready(d: &Deps, now: Instant) -> Session {
        let mut s = Session::new(&d.hud, now, false);
        s.shown.store(true, Ordering::Release);
        assert_eq!(s.tick(d, now), Action::Wait);
        s
    }

    #[tokio::test]
    async fn live_words_need_an_active_request_and_cannot_replace_the_final_decode() {
        Deps::simulated(async |d, _, messages| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.audio.cues = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                let mut s = ready(&d, start);
                let (ambient, rx) = oneshot::channel();
                s.live.pending = Some(rx);
                ambient.send("ambient f4-private".into()).unwrap();
                for i in 1..=16 {
                    mic(&d, 0.3);
                    assert_eq!(s.tick(&d, start + Duration::from_millis(i * 50)), Action::Wait);
                }
                assert!(!messages.try_iter().any(|m| matches!(m, hud::AppMsg::Live { .. })));
                let now = start + Duration::from_secs(1);
                s.begin_decode(&d, now).send(Some("Albert".into())).unwrap();
                assert_eq!(s.tick(&d, now), Action::Wait);
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&d, now), Action::Wait);
                let (tx, rx) = oneshot::channel();
                s.live.pending = Some(rx);
                tx.send("provisoire f4-private".into()).unwrap();
                for i in 1..=3 {
                    mic(&d, 0.3);
                    assert_eq!(s.tick(&d, now + Duration::from_millis(i * 50)), Action::Wait);
                }
                let Some(hud::AppMsg::Live { text, presented: Some(shown) }) = messages.try_iter().last() else { panic!() };
                assert_eq!(text, "provisoire f4-private");
                assert!(Arc::ptr_eq(&shown, &s.shown) && shown.load(Ordering::Acquire));
                let (late, rx) = oneshot::channel();
                s.live.pending = Some(rx);
                let end = now + Duration::from_secs(20);
                let final_tx = s.begin_decode(&d, end);
                assert!(late.is_closed());
                let later = end + Duration::from_secs(16);
                assert_eq!(s.tick(&d, later), Action::Wait);
                final_tx.send(Some("demande finale".into())).unwrap();
                assert_eq!(s.tick(&d, later), Action::Send("demande finale".into()));
                assert!(!std::fs::read_to_string(d.lat.path()).unwrap().contains("f4-private"));
            });
        }).await;
    }

    #[tokio::test]
    async fn over_limit_warns_and_returns_to_wake_without_sending_a_fragment() {
        Deps::simulated(async |d, _, messages| {
            let start = Instant::now();
            let mut s = ready(&d, start);
            s.phase = Phase::Request;
            s.follow_up = true;
            for i in 1..=1220 {
                mic(&d, 0.3);
                assert_eq!(s.tick(&d, start + Duration::from_millis(i * 50)), Action::Wait);
                if !s.awake() { break; }
            }
            assert!(!s.awake() && !s.follow_up && s.decoding.is_none());
            assert!(d.audio_state.lock().unwrap().hands_free.is_none());
            let Some(hud::AppMsg::Status { detail, presented: Some(_), .. }) = messages.try_iter().last() else { panic!() };
            assert!(detail.contains("60 s") && detail.contains(super::super::tr("rien envoyé", "nothing sent")));
            let log = std::fs::read_to_string(d.lat.path()).unwrap();
            assert!(log.contains("hf_too_long") && !log.contains("hf_captured"));
        }).await;
    }

    #[tokio::test]
    async fn english_wake_is_local_exact_customizable_and_never_approves() {
        Deps::simulated(async |d, queue, _| {
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::En;
            cfg.audio.hands_free = true;
            cfg.audio.wake_word = "Hey Nova".into();
            config::TEST_CONFIG.scope(cfg.into(), async {
                let now = Instant::now();
                let mut s = ready(&d, now);
                assert!(enabled(&config::get()) && listen_hint().contains("Hey Nova"));
                for ambient in ["Albert", "Hey Nova, start", "Nova", "Hey Novaaaa", "Hey \u{202e}Nova", "Hey Nova please"] {
                    assert_eq!(s.decoded(ambient, &d.hud, now), Action::Wait);
                    assert_eq!(s.phase, Phase::Wake);
                }
                assert!(queue.lock().unwrap().chunks.is_empty());
                assert_eq!(s.decoded("HEY, Nova!", &d.hud, now), Action::Wait);
                assert_eq!(s.phase, Phase::Cue);
                let ends = &config::get().audio.end_phrases;
                for word in ["yes", "no"] {
                    assert_eq!(command(word, false, ends), Action::Reset);
                    assert_eq!(command(word, true, ends), Action::Send(word.into()));
                }
                assert_eq!(command("Cancel.", true, ends), Action::Reset);
                assert_eq!(command("Hey Nova", true, ends), Action::Reset);
                assert_eq!(command("Pause listening!", false, ends), Action::Suspend);
                assert_eq!(super::super::plain_request("Hey Nova, what time is it?"), "what time is it");
            }).await;
        }).await;
    }

    #[tokio::test]
    async fn background_words_keep_the_same_visible_banner_and_rearm_without_a_cue() {
        Deps::simulated(async |d, queue, messages| {
            let start = Instant::now();
            let mut s = ready(&d, start);
            let shown = s.shown.clone();
            assert_eq!(messages.try_iter().count(), 1);
            for ambient in ["Merci Albert", "Alberta", "Albert, quelle heure est-il ?", "Corrige, bonjour", "Oui", ""] {
                s.begin_decode(&d, start).send(Some(ambient.into())).unwrap();
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert!(d.audio_state.lock().unwrap().hands_free.is_some());
                assert!(Arc::ptr_eq(&shown, &s.shown) && !s.awake() && !s.busy());
            }
            assert!(queue.lock().unwrap().chunks.is_empty() && messages.try_recv().is_err());
            shown.store(false, Ordering::Release);
            assert_eq!(s.tick(&d, start), Action::Wait);
            assert!(!Arc::ptr_eq(&shown, &s.shown) && d.audio_state.lock().unwrap().hands_free.is_none());
        }).await;
    }

    #[tokio::test]
    async fn standby_glitches_rearm_without_blinking_and_a_lost_banner_blocks_capture_until_shown_again() {
        Deps::simulated(async |d, _, messages| {
            let start = Instant::now();
            let mut s = ready(&d, start);
            let shown = s.shown.clone();
            messages.try_iter().for_each(drop);
            let speak = |s: &mut Session, at: Instant| {
                for _ in 0..9 { mic(&d, 0.3); }
                assert_eq!(s.tick(&d, at), Action::Wait);
                assert!(s.utterance.active());
            };
            // Trou de flux : parole jetée, tampon neuf, même bandeau, aucun message.
            let mut t = start + Duration::from_millis(460);
            speak(&mut s, t);
            for _ in 0..3 {
                t += GAP + Duration::from_millis(1);
                assert_eq!(s.tick(&d, t), Action::Wait);
                assert!(!s.utterance.active() && s.listening == Some(t));
                assert!(d.audio_state.lock().unwrap().hands_free.as_ref().unwrap().is_empty());
            }
            // Reprise, puis débordement : même traitement.
            t += Duration::from_millis(460);
            speak(&mut s, t);
            for _ in 0..10 { mic(&d, 0.3); }
            t += Duration::from_millis(40);
            assert_eq!(s.tick(&d, t), Action::Wait);
            assert!(!s.utterance.active() && d.audio_state.lock().unwrap().hands_free.as_ref().unwrap().is_empty());
            t += Duration::from_millis(460);
            speak(&mut s, t);
            assert!(Arc::ptr_eq(&shown, &s.shown) && messages.try_recv().is_err());
            assert_eq!(d.hud.state(), hud::State::Listening);
            // Témoin perdu, même pendant un décodage : une seule nouvelle
            // présentation, jamais Prêt, aucun tampon avant acquittement.
            for decoding in [false, true] {
                let old = s.shown.clone();
                let late = decoding.then(|| s.begin_decode(&d, t));
                old.store(false, Ordering::Release);
                assert_eq!(s.tick(&d, t), Action::Wait);
                assert!(late.is_none_or(|tx| tx.is_closed()) && s.decoding.is_none() && !s.utterance.active());
                let sent: Vec<_> = messages.try_iter().collect();
                let [hud::AppMsg::Status { state: hud::State::Listening, face: hud::Face::Standby, presented: Some(p), .. }] = &sent[..] else { panic!() };
                assert!(Arc::ptr_eq(p, &s.shown) && !Arc::ptr_eq(p, &old));
                for i in 1..=100 {
                    assert_eq!(s.tick(&d, t + Duration::from_millis(50 * i)), Action::Wait);
                    assert!(d.audio_state.lock().unwrap().hands_free.is_none() && s.listening.is_none());
                }
                assert!(messages.try_recv().is_err());
                t += Duration::from_secs(6);
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&d, t), Action::Wait);
                assert!(d.audio_state.lock().unwrap().hands_free.is_some());
                t += Duration::from_millis(460);
                speak(&mut s, t);
            }
            // Autre statut : remise à zéro complète, comme avant.
            d.hud.status(hud::State::Ready, "");
            assert_eq!(s.tick(&d, t), Action::Reset);
            let log = std::fs::read_to_string(d.lat.path()).unwrap_or_default();
            assert!(!log.contains("hf_audio_gap") && !log.contains("hf_overflow") && !log.contains("hf_hud"));
        }).await;
    }

    #[tokio::test]
    async fn only_isolated_albert_plays_one_press_tone_then_captures_one_request() {
        Deps::simulated(async |d, queue, _| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.audio.cues = true;
            let mut s = ready(&d, start);
            let tx = s.begin_decode(&d, start);
            tx.send(Some("ALBERT !".into())).unwrap();
            assert_eq!(s.tick(&d, start), Action::Wait);
            assert!(s.awake() && !d.voice.wake_pending());
            s.shown.store(true, Ordering::Release);
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert_eq!(s.tick(&d, start), Action::Wait);
            });
            assert!(d.voice.wake_pending() && d.voice.quiet_for_listening(false));
            assert!(d.audio_state.lock().unwrap().hands_free.is_none());
            let mut tone = vec![0.; 5000];
            {
                let mut playback = queue.lock().unwrap();
                assert_eq!(playback.chunks.len(), 1);
                playback.render(&mut tone, 1);
                assert!(playback.timing.queued.is_none() && playback.timing.callback.is_none());
            }
            assert!(tone.iter().any(|v| *v != 0.) && !d.voice.wake_pending());
            assert!(d.voice.quiet_for_listening(false)); // pas de délai anti-écho de 650 ms pour ce seul bip
            assert_eq!(s.tick(&d, start + Duration::from_millis(100)), Action::Wait);
            assert!(d.audio_state.lock().unwrap().hands_free.as_ref().unwrap().is_empty());
            let tx = s.begin_decode(&d, start + Duration::from_secs(1));
            assert!(d.audio_state.lock().unwrap().hands_free.is_none());
            tx.send(Some("Quelle heure est-il ?".into())).unwrap();
            assert_eq!(s.tick(&d, start + Duration::from_secs(1)), Action::Send("Quelle heure est-il ?".into()));
            assert!(!d.voice.quiet_for_listening(false));
            assert!(d.voice.quiet_for_listening(true));
            let mut playback = queue.lock().unwrap();
            assert_eq!(playback.chunks.len(), 1);
            assert_eq!(playback.chunks[0].0, audio::CUE);
            let mut end = vec![0.; tone.len()];
            playback.render(&mut end, 1);
            assert_eq!(&end[..2160], &tone[2160..4320]); // 880 Hz, puis 660 Hz
            assert_eq!(&end[2160..4320], &tone[..2160]);
            assert!(playback.timing.callback.is_none());
        }).await;
    }

    #[tokio::test]
    async fn a_delayed_tick_with_audio_keeps_listening_but_a_real_gap_and_overflow_stop_it() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            let mut s = ready(&d, start);
            s.phase = Phase::Request;
            for _ in 0..9 { mic(&d, 0.3); }
            let later = start + Duration::from_millis(460);
            assert_eq!(s.tick(&d, later), Action::Wait);
            assert!(s.utterance.active());
            assert_eq!(s.tick(&d, later + GAP + Duration::from_millis(1)), Action::Reset);
            let mut s = ready(&d, start);
            s.phase = Phase::Request;
            for _ in 0..10 { mic(&d, 0.3); }
            assert_eq!(s.tick(&d, later), Action::Reset);
            let log = std::fs::read_to_string(d.lat.path()).unwrap();
            assert!(log.contains("hf_audio_gap") && log.contains("hf_overflow"));
        }).await;
    }

    #[tokio::test]
    async fn silent_request_and_follow_up_end_with_one_optional_cue() {
        Deps::simulated(async |d, queue, _| {
            for cues in [true, false] {
                let mut cfg = (*config::get()).clone();
                cfg.audio.cues = cues;
                cfg.dictation.mute_output = false;
                config::TEST_CONFIG.sync_scope(cfg.into(), || {
                    for follow in [false, true] {
                        let start = Instant::now();
                        let mut s = if follow { Session::new(&d.hud, start, true) } else { awake(&d, start) };
                        s.shown.store(true, Ordering::Release);
                        assert_eq!(s.tick(&d, start), Action::Wait);
                        queue.lock().unwrap().render(&mut [0.; 5000], 1);
                        if cues { assert_eq!(s.tick(&d, start), Action::Wait); }
                        for i in 1..100 {
                            mic(&d, 0.);
                            assert_eq!(s.tick(&d, start + Duration::from_millis(50*i)), Action::Wait);
                        }
                        mic(&d, 0.);
                        assert_eq!(s.tick(&d, start + START_LIMIT), Action::Reset);
                        assert!(d.audio_state.lock().unwrap().hands_free.is_none());
                        let mut q = queue.lock().unwrap();
                        assert_eq!(q.chunks.len(), usize::from(cues));
                        q.render(&mut [0.; 5000], 1);
                    }
                });
            }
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

    fn awake(d: &Deps, now: Instant) -> Session {
        let mut s = ready(d, now);
        s.begin_decode(d, now).send(Some("Albert".into())).unwrap();
        assert_eq!(s.tick(d, now), Action::Wait);
        s.shown.store(true, Ordering::Release);
        s
    }

    #[tokio::test]
    async fn hands_free_mutes_requests_and_replies_and_restores_on_every_exit() {
        use crate::sysaudio::simulated_calls as calls;
        Deps::simulated(async |d, queue, _| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = true;
            cfg.dictation.mute_output = true;
            calls();
            config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                // Veille : jamais coupé. Bip d’ouverture audible, puis coupure.
                let mut s = ready(&d, start);
                mic(&d, 0.3);
                assert_eq!(s.tick(&d, start), Action::Wait);
                drop(s);
                let mut s = awake(&d, start);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert!(d.voice.wake_pending() && calls().is_empty());
                queue.lock().unwrap().render(&mut [0.; 5000], 1);
                assert_eq!(s.tick(&d, start + Duration::from_millis(100)), Action::Wait);
                assert_eq!(calls(), [true]);
                // Rendu avant le bip de fin et la transcription finale, une seule fois.
                let tx = s.begin_decode(&d, start + Duration::from_secs(1));
                assert_eq!(calls(), [false]);
                assert_eq!(queue.lock().unwrap().chunks[0].0, audio::CUE);
                tx.send(Some("Quelle heure est-il ?".into())).unwrap();
                assert_eq!(s.tick(&d, start + Duration::from_secs(1)), Action::Send("Quelle heure est-il ?".into()));
                drop(s);
                assert!(calls().is_empty());
                // Relance orale : coupée aussi, après le rendu de son bip d’ouverture.
                queue.lock().unwrap().chunks.clear();
                let mut s = Session::new(&d.hud, start, true);
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert!(d.voice.wake_pending() && calls().is_empty());
                queue.lock().unwrap().render(&mut [0.; 5000], 1);
                assert_eq!(s.tick(&d, start + Duration::from_millis(100)), Action::Wait);
                assert_eq!(calls(), [true]);
                drop(s);
                assert_eq!(calls(), [false]);
                queue.lock().unwrap().chunks.clear();
            });
            cfg.audio.cues = false;
            config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                // Relance sans bip : coupée tout de suite, gardée pendant la
                // vérification d’une reprise très précoce, rendue à l’envoi.
                let mut s = Session::new(&d.hud, start, true);
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert!(s.listening.is_some() && calls() == [true]);
                let tx = s.begin_decode(&d, start + Duration::from_millis(500));
                assert!(s.listening.is_some() && calls().is_empty());
                tx.send(Some("Oui.".into())).unwrap();
                assert_eq!(s.tick(&d, start + Duration::from_millis(500)), Action::Send("Oui.".into()));
                assert_eq!(calls(), [false]);
                drop(s);
                assert!(calls().is_empty());
                // Trop long : retour en veille avec le son rendu.
                let mut s = awake(&d, start);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert_eq!(calls(), [true]);
                for i in 1..=1220 {
                    mic(&d, 0.3);
                    assert_eq!(s.tick(&d, start + Duration::from_millis(i * 50)), Action::Wait);
                    if !s.awake() { break; }
                }
                assert!(!s.awake() && calls() == [false]);
                drop(s);
                assert!(calls().is_empty());
                // Échap, touche de parole, 5 s sans parole, arrêt de la tâche.
                let copy = Deps {
                    audio_state: d.audio_state.clone(), native_rate: d.native_rate, agent: d.agent.clone(), voice: d.voice.clone(),
                    confirm: d.confirm.clone(), desktop: d.desktop.clone(), hud: d.hud.clone(), lat: d.lat.clone(),
                };
                let mut orch = Orchestrator::new(copy, tokio::sync::mpsc::unbounded_channel().0);
                let open = |o: &mut Orchestrator| {
                    let mut s = awake(&o.deps, start);
                    assert_eq!(s.tick(&o.deps, start), Action::Wait);
                    o.listener = Some(s);
                    assert_eq!(calls(), [true]);
                };
                open(&mut orch);
                let vkey = super::super::VK_ESCAPE;
                orch.on_ptt(PtEvent::KeyDown { vkey }, start);
                orch.on_ptt(PtEvent::KeyUp { vkey }, start);
                assert!(orch.listener.is_none() && calls() == [false]);
                open(&mut orch);
                orch.start_listening(start);
                assert!(orch.listener.is_none() && calls() == [false]);
                orch.deps.audio_state.lock().unwrap().recording = false;
                orch.set_ready("");
                assert!(calls().is_empty());
                open(&mut orch);
                for i in 1..=100 {
                    mic(&orch.deps, 0.);
                    orch.listen_at(start + Duration::from_millis(50 * i));
                }
                assert!(orch.listener.is_none() && calls() == [false]);
                open(&mut orch);
                drop(orch);
                assert_eq!(calls(), [false]);
            });
            cfg.dictation.mute_output = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                let mut s = awake(&d, start);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert!(s.listening.is_some() && calls().is_empty());
                let mut s = Session::new(&d.hud, start, true);
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&d, start), Action::Wait);
                assert!(s.listening.is_some() && calls().is_empty());
            });
        }).await;
    }

    async fn finished_turn(orch: &mut Orchestrator, reply: Option<TurnReply>) {
        let (replied, rx) = oneshot::channel();
        if let Some(reply) = reply { assert!(replied.send((reply, Default::default())).is_ok()); }
        let task = tokio::spawn(async {});
        while !task.is_finished() { tokio::task::yield_now().await; }
        orch.state = super::super::State::Working { speaking: false };
        orch.deps.hud.status(hud::State::Thinking, "");
        orch.turn = Some(super::super::Turn {
            started: Instant::now(), ptt: false, task, cancel: Arc::default(),
            reading: Arc::default(), reply: Some(rx),
        });
    }

    #[tokio::test]
    async fn only_a_finished_audible_reading_enters_the_thread_once() {
        Deps::simulated(async |d, queue, _| {
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            for (audible, success, cancelled) in [(false, true, false), (true, false, false), (true, true, true), (true, true, false)] {
                orch.deps.voice.begin_turn();
                orch.deps.voice.simulated_delivery(success);
                finished_turn(&mut orch, None).await;
                let batch = crate::inbox::simulated_reading();
                let expected = batch.context.clone();
                let turn = orch.turn.as_ref().unwrap();
                turn.cancel.store(cancelled, Ordering::Release);
                *turn.reading.lock().unwrap() = Some(batch);
                queue.lock().unwrap().push(0, vec![if audible { 0.2 } else { 0. }].into());
                orch.follow_turn_with(false, |_| panic!("lecture toujours en cours"));
                assert!(orch.deps.agent.conversation.messages().is_empty());
                queue.lock().unwrap().render(&mut [0.; 16], 1);
                let mut acknowledged = false;
                orch.follow_turn_with(true, |_| acknowledged = true);
                assert_eq!(acknowledged, audible && success && !cancelled);
                assert!(orch.idle() && orch.follow_up_until.is_none());
                let messages = orch.deps.agent.conversation.messages();
                if acknowledged {
                    assert_eq!(messages.len(), 2);
                    assert_eq!(messages[1], serde_json::json!({"role":"assistant", "content":expected}));
                } else { assert!(messages.is_empty()); }
            }
        }).await;
    }

    #[tokio::test]
    async fn silent_hold_and_empty_transcript_both_rearm_wake_without_a_turn() {
        Deps::simulated(async |d, _, _| {
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = false;
            config::TEST_CONFIG.scope(cfg.into(), async {
                let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
                orch.deps.voice.simulated_delivery(true);
                let now = Instant::now();
                orch.start_listening(now - Duration::from_secs(3));
                orch.deps.audio_state.lock().unwrap().capture = vec![0.; 48_000];
                orch.stop_listening(now);
                assert!(orch.idle());
                orch.listen_at(now);
                assert!(!orch.listener.as_ref().expect("veille après silence").awake());
                // Même chemin après décodage qu’un bruit transcrit en texte vide.
                orch.start_turn(Input::Text("   ".into()));
                while !orch.turn.as_ref().unwrap().task.is_finished() { tokio::task::yield_now().await; }
                orch.follow_turn(false);
                assert_eq!(orch.deps.hud.state(), hud::State::Ready);
                assert!(orch.idle() && orch.deps.agent.conversation.messages().is_empty());
                orch.listen_at(now);
                assert!(!orch.listener.as_ref().expect("veille après transcription vide").awake());
            }).await;
        }).await;
    }

    #[tokio::test]
    async fn explicit_silent_success_reopens_once_but_not_after_cancel_or_delivery_failure() {
        Deps::simulated(async |d, queue, _| {
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = true;
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            config::TEST_CONFIG.scope(cfg.into(), async {
                for (cancelled, success) in [(true, true), (false, false), (false, true)] {
                    orch.deps.voice.begin_turn();
                    orch.deps.voice.simulated_delivery(success);
                    finished_turn(&mut orch, Some(TurnReply::SilentAction)).await;
                    orch.turn.as_ref().unwrap().cancel.store(cancelled, Ordering::Release);
                    orch.follow_turn(false);
                    assert!(orch.idle() && orch.deps.voice.speech_timing().callback.is_none());
                    assert_eq!(orch.follow_up_until.is_some(), !cancelled && success);
                    assert!(queue.lock().unwrap().chunks.is_empty());
                }
                let now = Instant::now();
                orch.listen_at(now);
                let s = orch.listener.as_mut().expect("relance sans parole");
                assert!(s.follow_up && s.phase == Phase::Cue && orch.follow_up_until.is_none());
                s.shown.store(true, Ordering::Release);
                orch.listen_at(now);
                orch.listen_at(now);
                assert!(orch.deps.voice.wake_pending());
                assert_eq!(queue.lock().unwrap().chunks.len(), 1);
                orch.escape(Some(now));
                assert!(orch.follow_up_until.is_none() && !orch.free_paused && !orch.deps.voice.wake_pending());
            }).await;
        }).await;
    }

    #[tokio::test]
    async fn only_delivered_replies_reopen_once_after_echo_and_accept_conversational_yes_no() {
        for lang in [Language::Fr, Language::En] {
        Deps::simulated(async |d, queue, _| {
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            let mut cfg = (*config::get()).clone();
            cfg.language = lang;
            cfg.audio.hands_free = true;
            cfg.audio.cues = true;
            config::TEST_CONFIG.scope(cfg.into(), async {
                for (replied, audible, success) in [(false, true, true), (true, false, true), (true, true, false), (true, true, true)] {
                    orch.deps.voice.begin_turn();
                    orch.deps.voice.simulated_delivery(success);
                    finished_turn(&mut orch, replied.then_some(TurnReply::Spoken)).await;
                    queue.lock().unwrap().push(0, vec![if audible { 0.2 } else { 0. }].into());
                    orch.follow_turn(false);
                    assert!(orch.turn.is_some() && orch.follow_up_until.is_none());
                    queue.lock().unwrap().render(&mut [0.; 16], 1);
                    orch.follow_turn(true);
                    assert!(orch.idle());
                    assert_eq!(orch.follow_up_until.is_some(), replied && audible && success);
                }
                let now = Instant::now();
                orch.listen_at(now);
                assert!(orch.listener.is_none() && !orch.deps.voice.wake_pending());
                queue.lock().unwrap().last_output = Some(now - Duration::from_secs(1));
                orch.listen_at(now);
                let s = orch.listener.as_mut().unwrap();
                assert_eq!(s.phase, Phase::Cue);
                assert!(s.follow_up && orch.follow_up_until.is_none());
                s.shown.store(true, Ordering::Release);
                orch.listen_at(now);
                orch.listen_at(now);
                assert_eq!(queue.lock().unwrap().chunks.len(), 1);
                assert!(orch.deps.voice.wake_pending() && orch.deps.audio_state.lock().unwrap().hands_free.is_none());
                queue.lock().unwrap().render(&mut [0.; 5000], 1);
                orch.listen_at(now);
                assert!(orch.deps.audio_state.lock().unwrap().hands_free.is_some());
                let s = orch.listener.as_mut().unwrap();
                for text in ["Oui !", "Non.", "Je préfère demain matin.", "Yes!", "No.", "Tomorrow."] {
                    assert_eq!(s.decoded(text, &orch.deps.hud, now), Action::Send(text.into()));
                }
                let tx = s.begin_decode(&orch.deps, now);
                orch.listen_at(now);
                assert!(orch.listener.is_some() && orch.deps.voice.quiet_for_listening(false));
                assert!(queue.lock().unwrap().chunks.is_empty());
                tx.send(Some(if lang == Language::Fr { "Oui" } else { "Yes" }.into())).unwrap();
                orch.listen_at(now);
                assert!(orch.turn.is_some() && orch.listener.is_none());
                assert_eq!(queue.lock().unwrap().chunks.len(), 1, "le bip de fin n'est pas tronqué");
                orch.cancel_turn("test", None);
            }).await;
        }).await;
        }
    }

    #[tokio::test]
    async fn follow_up_goes_from_reply_to_speak_without_a_ready_flash_and_falls_back_to_ready_once() {
        Deps::simulated(async |d, queue, messages| {
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = true;
            let is_ready = |m: &hud::AppMsg| matches!(m, hud::AppMsg::Status { state: hud::State::Ready, .. });
            config::TEST_CONFIG.scope(cfg.into(), async {
                // 0 : relance ouverte ; 1 : écho trop long ; 2 : Échap ; 3 : touche de parole.
                for exit in 0..4 {
                    orch.deps.voice.begin_turn();
                    orch.deps.voice.simulated_delivery(true);
                    finished_turn(&mut orch, Some(TurnReply::Spoken)).await;
                    queue.lock().unwrap().push(0, vec![0.2].into());
                    orch.follow_turn(false);
                    queue.lock().unwrap().render(&mut [0.; 16], 1);
                    messages.try_iter().for_each(drop);
                    orch.follow_turn(true);
                    let now = Instant::now();
                    assert!(orch.idle() && orch.follow_up_until.is_some());
                    assert_eq!(orch.deps.hud.state(), hud::State::Speaking);
                    // Garde anti-écho : ni Prêt, ni fausse écoute, ni micro, ni bip.
                    orch.listen_at(now);
                    assert!(orch.listener.is_none() && orch.follow_up_until.is_some());
                    assert_eq!(orch.deps.hud.state(), hud::State::Speaking);
                    assert!(orch.deps.audio_state.lock().unwrap().hands_free.is_none() && queue.lock().unwrap().chunks.is_empty());
                    match exit {
                        0 => {
                            queue.lock().unwrap().last_output = Some(now - Duration::from_secs(1));
                            orch.listen_at(now);
                            let s = orch.listener.as_mut().expect("relance");
                            assert!(s.follow_up && s.phase == Phase::Cue);
                            assert_eq!(orch.deps.hud.state(), hud::State::Listening);
                            // Le bip et le micro attendent toujours le témoin acquitté.
                            orch.listen_at(now);
                            assert!(!orch.deps.voice.wake_pending() && orch.deps.audio_state.lock().unwrap().hands_free.is_none());
                            orch.listener.as_ref().unwrap().shown.store(true, Ordering::Release);
                            orch.listen_at(now);
                            assert!(orch.deps.voice.wake_pending());
                            assert!(!messages.try_iter().any(|m| is_ready(&m)), "Prêt affiché entre réponse et relance");
                            orch.escape(Some(now));
                            assert!(orch.listener.is_none() && !orch.deps.voice.wake_pending());
                        }
                        1 => orch.listen_at(now + Duration::from_secs(3)),
                        2 => orch.escape(Some(now)),
                        _ => { orch.start_recording(now); }
                    }
                    if exit != 0 {
                        assert!(orch.listener.is_none() && orch.follow_up_until.is_none());
                        assert!(orch.deps.voice.quiet_for_listening(true) && !orch.deps.voice.wake_pending());
                        if exit == 3 {
                            orch.deps.audio_state.lock().unwrap().recording = false;
                            orch.deps.audio_state.lock().unwrap().capture.clear();
                        }
                    }
                    assert!(messages.try_iter().filter(|m| is_ready(m)).count() <= 1);
                    if exit != 0 { assert_eq!(orch.deps.hud.state(), hud::State::Ready); }
                    queue.lock().unwrap().last_output = None;
                }
            }).await;
        }).await;
    }

    #[tokio::test]
    async fn empty_early_follow_up_keeps_the_same_window_and_the_words_spoken_during_decode() {
        Deps::simulated(async |d, queue, _| {
            let mut cfg = (*config::get()).clone();
            cfg.audio.cues = true;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                for (capture_ms, decode_ms, text) in [(686, 202, ""), (699, 203, "…")] {
                    let now = Instant::now();
                    let mut s = Session::new(&d.hud, now, true);
                    s.shown.store(true, Ordering::Release);
                    assert_eq!(s.tick(&d, now), Action::Wait);
                    queue.lock().unwrap().render(&mut [0.; 5000], 1);
                    assert_eq!(s.tick(&d, now), Action::Wait);
                    let shown = s.shown.clone();
                    let at = now + Duration::from_millis(capture_ms);
                    let tx = s.begin_decode(&d, at);
                    assert!(queue.lock().unwrap().chunks.is_empty(), "bip de fin prématuré");
                    assert_eq!(d.hud.state(), hud::State::Listening);
                    for _ in 0..4 { mic(&d, 0.3); }
                    tx.send(Some(text.into())).unwrap();
                    let decoded = at + Duration::from_millis(decode_ms);
                    assert_eq!(s.tick(&d, decoded), Action::Wait);
                    assert_eq!(s.listening, Some(now));
                    assert!(Arc::ptr_eq(&shown, &s.shown) && queue.lock().unwrap().chunks.is_empty());
                    assert_eq!(s.tick(&d, decoded + Duration::from_millis(50)), Action::Wait);
                    assert!(s.utterance.active(), "début de la vraie réponse perdu");
                }
            });
        }).await;
    }

    #[tokio::test]
    async fn early_check_preserves_timeout_cancel_filters_and_short_replies() {
        Deps::simulated(async |d, queue, _| {
            let start = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.audio.cues = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                for (text, expected) in [("", Action::Wait), ("Annule !", Action::Reset), ("Stop.", Action::End),
                    ("Merci !", Action::End), ("O.K.", Action::End),
                    ("password=fake-private-1234", Action::Reset), ("Oui.", Action::Send("Oui.".into())),
                    ("Non", Action::Send("Non".into()))] {
                    let mut s = Session::new(&d.hud, start, true);
                    s.shown.store(true, Ordering::Release);
                    assert_eq!(s.tick(&d, start), Action::Wait);
                    let tx = s.begin_decode(&d, start + Duration::from_millis(700));
                    for i in 15..19 {
                        mic(&d, 0.);
                        assert_eq!(s.tick(&d, start + Duration::from_millis(i*50)), Action::Wait);
                    }
                    tx.send(Some(text.into())).unwrap();
                    mic(&d, 0.);
                    assert_eq!(s.tick(&d, start + Duration::from_millis(950)), expected);
                    if text.is_empty() {
                        for i in 20..100 {
                            mic(&d, 0.);
                            assert_eq!(s.tick(&d, start + Duration::from_millis(i*50)), Action::Wait);
                        }
                        mic(&d, 0.);
                        assert_eq!(s.tick(&d, start + START_LIMIT), Action::Reset);
                    }
                }
                assert!(queue.lock().unwrap().chunks.is_empty());
                let log = std::fs::read_to_string(d.lat.path()).unwrap();
                assert!(log.contains("hf_empty") && log.contains("hf_timeout") && log.contains("hf_end") && !log.contains("fake-private"));
            });
        }).await;
    }

    #[tokio::test]
    async fn post_capture_diagnostic_only_records_the_reason() {
        Deps::simulated(async |d, _, _| {
            let start = Instant::now();
            for (text, reason) in [("…", "hf_unclear"), ("password=f4-private", "hf_filtered"), ("annuler", "hf_cancel")] {
                let mut s = ready(&d, start);
                s.phase = Phase::Request;
                s.begin_decode(&d, start).send(Some(text.into())).unwrap();
                assert_eq!(s.tick(&d, start), Action::Reset);
                let log = std::fs::read_to_string(d.lat.path()).unwrap();
                assert!(log.contains(reason) && !log.contains("f4-private"));
            }
        }).await;
    }

    #[tokio::test]
    async fn closing_words_end_the_window_without_turn_and_rearm_on_albert() {
        Deps::simulated(async |d, queue, _| {
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            let now = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                for (follow_up, text) in [(false, "Merci."), (true, "OK"), (false, "Stop !"), (true, "stop")] {
                    let mut s = ready(&orch.deps, now);
                    s.phase = Phase::Request;
                    s.follow_up = follow_up;
                    let tx = s.begin_decode(&orch.deps, now + Duration::from_secs(2));
                    orch.listener = Some(s);
                    tx.send(Some(text.into())).unwrap();
                    orch.listen_at(now + Duration::from_secs(2));
                    assert!(orch.listener.is_none() && orch.turn.is_none() && orch.idle());
                    assert!(!orch.free_paused && orch.follow_up_until.is_none());
                    assert_eq!(orch.deps.hud.state(), hud::State::Ready);
                    orch.listen_at(now + Duration::from_secs(3));
                    let s = orch.listener.as_ref().expect("veille réarmée");
                    assert!(!s.awake() && !s.follow_up);
                    orch.drop_listener();
                }
                assert!(queue.lock().unwrap().chunks.is_empty());
                let log = std::fs::read_to_string(orch.deps.lat.path()).unwrap();
                assert!(log.contains("hf_end") && !log.contains("hf_rejected") && !log.contains("Merci"));
            });
        }).await;
    }

    #[tokio::test]
    async fn escape_preserves_standby_and_only_cancels_the_active_request() {
        Deps::simulated(async |d, _, messages| {
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
                let now = Instant::now();
                let escape = |o: &mut Orchestrator| {
                    let vkey = super::super::VK_ESCAPE;
                    o.on_ptt(PtEvent::KeyDown { vkey }, now);
                    o.on_ptt(PtEvent::KeyDown { vkey }, now);
                    o.on_ptt(PtEvent::KeyUp { vkey }, now);
                };
                // Échap dans une autre application : même témoin, même tampon, sans coupure.
                let wake = ready(&orch.deps, now);
                let shown = wake.shown.clone();
                orch.listener = Some(wake);
                mic(&orch.deps, 0.1);
                messages.try_iter().for_each(drop);
                escape(&mut orch);
                assert!(!orch.free_paused && messages.try_recv().is_err());
                assert_eq!(orch.deps.audio_state.lock().unwrap().hands_free.as_ref().unwrap().len(), 800);
                let s = orch.listener.as_mut().unwrap();
                assert!(Arc::ptr_eq(&shown, &s.shown) && !s.awake());
                s.begin_decode(&orch.deps, now).send(Some("Albert".into())).unwrap();
                orch.listen_at(now);
                let s = orch.listener.as_mut().unwrap();
                assert!(s.awake());
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&orch.deps, now), Action::Wait);
                let late = s.begin_decode(&orch.deps, now);
                escape(&mut orch);
                assert!(late.is_closed() && orch.listener.is_none() && orch.idle() && !orch.free_paused);
                orch.listen_at(now);
                assert!(!orch.listener.as_ref().expect("retour à Albert").awake());
                // Un changement de configuration doit toujours désarmer l’ancienne écoute.
                orch.escape(None);
                assert!(orch.listener.is_none());
            });
        }).await;
    }

    #[tokio::test]
    async fn no_late_follow_up_after_escape_timeout_or_confirmation_and_no_cues_if_disabled() {
        Deps::simulated(async |d, queue, _| {
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            let now = Instant::now();
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = false;
            config::TEST_CONFIG.scope(cfg.into(), async {
                orch.follow_up_until = Some((now + Duration::from_secs(2), Default::default()));
                orch.escape(Some(now));
                assert!(orch.follow_up_until.is_none() && !orch.free_paused);
                finished_turn(&mut orch, Some(TurnReply::Spoken)).await;
                let cancelled = orch.turn.as_ref().unwrap().cancel.clone();
                orch.escape(Some(now));
                assert!(cancelled.load(Ordering::Acquire) && orch.idle() && !orch.free_paused);
                orch.follow_up_until = Some((now, Default::default()));
                orch.listen_at(now);
                assert!(!orch.listener.as_ref().unwrap().awake());
                orch.drop_listener();
                orch.follow_up_until = Some((now + Duration::from_secs(2), Default::default()));
                orch.listen_at(now);
                let s = orch.listener.as_mut().unwrap();
                s.shown.store(true, Ordering::Release);
                assert_eq!(s.tick(&orch.deps, now), Action::Wait);
                let tx = s.begin_decode(&orch.deps, now);
                assert!(queue.lock().unwrap().chunks.is_empty());
                let confirm = orch.deps.confirm.clone();
                let mut prompt = Box::pin(confirm.ask("Lire ?", "Lire A ?"));
                assert!(futures::poll!(&mut prompt).is_pending());
                orch.listen_idle();
                assert!(tx.send(Some("Oui".into())).is_err() && orch.listener.is_none());
                assert!(confirm.is_pending() && orch.turn.is_none());
                confirm.clear();
                assert!(!prompt.await);
            }).await;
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
                // Une suspension demandée à la voix reste volontaire, même après Échap.
                let mut s = ready(&orch.deps, start);
                s.phase = Phase::Request;
                s.begin_decode(&orch.deps, start).send(Some("Suspends l’écoute".into())).unwrap();
                orch.listener = Some(s);
                orch.listen_at(start);
                assert!(orch.free_paused && orch.listener.is_none());
                orch.escape(Some(start));
                assert!(orch.free_paused);
                orch.start_recording(start);
                assert!(orch.deps.audio_state.lock().unwrap().recording);
            });
        }).await;
    }

    #[tokio::test]
    async fn agent_error_stays_readable_then_albert_returns_but_never_over_an_audio_fault() {
        Deps::simulated(async |d, _, messages| {
            let mut cfg = (*config::get()).clone();
            cfg.language = Language::Fr;
            cfg.audio.hands_free = true;
            cfg.audio.cues = false;
            config::TEST_CONFIG.scope(cfg.into(), async {
                let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
                let hold = super::super::ERROR_HOLD;
                let fail = async |o: &mut Orchestrator| {
                    o.deps.voice.begin_turn();
                    o.deps.voice.simulated_delivery(true);
                    finished_turn(o, Some(TurnReply::Spoken)).await;
                    o.deps.hud.status(hud::State::Error, "Fournisseur indisponible (f4-private)");
                    o.follow_turn(false);
                    assert!(o.idle() && o.follow_up_until.is_none());
                    assert_eq!(o.deps.hud.state(), hud::State::Error);
                    Instant::now()
                };
                // Erreur affichée tant que dure ERROR_HOLD : ni écoute, ni micro.
                let failed = fail(&mut orch).await;
                messages.try_iter().for_each(drop);
                orch.listen_at(failed);
                assert!(orch.listener.is_none() && orch.deps.audio_state.lock().unwrap().hands_free.is_none());
                assert_eq!(orch.deps.hud.state(), hud::State::Error);
                assert!(messages.try_recv().is_err());
                // Puis veille « Albert » sous son témoin, sans relance ni Prêt intermédiaire.
                orch.listen_at(failed + hold);
                let s = orch.listener.as_mut().expect("veille après erreur");
                assert!(!s.awake() && !s.follow_up && orch.error_until.is_none());
                assert_eq!(orch.deps.hud.state(), hud::State::Listening);
                let sent: Vec<_> = messages.try_iter().collect();
                let [hud::AppMsg::Status { state: hud::State::Listening, face: hud::Face::Standby, presented: Some(p), .. }] = &sent[..] else { panic!() };
                assert!(Arc::ptr_eq(p, &s.shown));
                s.shown.store(true, Ordering::Release);
                orch.listen_at(failed + hold);
                assert!(orch.deps.audio_state.lock().unwrap().hands_free.is_some());
                s_wake(&mut orch, failed + hold);
                orch.drop_listener();
                // Une erreur hors fin de tour reste affichée : aucune échéance.
                orch.deps.hud.status(hud::State::Error, "réglages : f4-private");
                orch.listen_at(failed + hold * 3);
                assert!(orch.listener.is_none() && orch.deps.hud.state() == hud::State::Error);
                // Une nouvelle demande annule l’échéance précédente.
                fail(&mut orch).await;
                orch.start_turn(Input::Text("   ".into()));
                assert!(orch.error_until.is_none());
                while !orch.turn.as_ref().unwrap().task.is_finished() { tokio::task::yield_now().await; }
                orch.follow_turn(false);
                // Panne audio : l’erreur reste, même après l’échéance.
                let failed = fail(&mut orch).await;
                orch.deps.voice.faults.on_error(audio::Stream::Output, cpal::StreamError::DeviceNotAvailable);
                orch.listen_at(failed + hold * 2);
                assert!(orch.listener.is_none() && orch.deps.hud.state() == hud::State::Error);
                assert!(!std::fs::read_to_string(orch.deps.lat.path()).unwrap_or_default().contains("f4-private"));
            }).await;
        }).await;
    }

    /// Phrase finale en cours de jugement, verdict piloté par le test.
    fn judging(d: &Deps, now: Instant, text: &str, spoken: usize) -> (Session, oneshot::Sender<bool>, tokio::task::JoinHandle<()>) {
        let mut s = ready(d, now);
        s.phase = Phase::Request;
        drop(s.begin_decode(d, now));
        s.decoding = None;
        let (tx, rx) = oneshot::channel();
        let job = tokio::spawn(std::future::pending::<()>());
        let verdict = Some(Verdict { rx, task: job.abort_handle() });
        s.fragment = Some(Fragment { text: text.into(), spoken, verdict, until: None });
        s.shown = d.hud.listen(hud::Face::Strip, continue_hint());
        assert_eq!(s.tick(d, now), Action::Wait);
        assert!(s.listening.is_none() && d.audio_state.lock().unwrap().hands_free.is_none());
        assert_eq!(d.hud.state(), hud::State::Listening);
        s.shown.store(true, Ordering::Release);
        assert_eq!(s.tick(d, now), Action::Wait);
        (s, tx, job)
    }

    /// Verdict « inachevée » : invite locale acquittée, micro réarmé sans bip.
    fn unfinished(d: &Deps, s: &mut Session, verdict: oneshot::Sender<bool>, now: Instant) {
        verdict.send(true).unwrap();
        assert_eq!(s.tick(d, now), Action::Wait);
        assert_eq!(d.hud.state(), hud::State::Listening);
        assert!(s.listening.is_some() && d.audio_state.lock().unwrap().hands_free.is_some());
    }

    fn quiet_cfg(cues: bool) -> Arc<config::Config> {
        let mut cfg = (*config::get()).clone();
        cfg.audio.cues = cues;
        cfg.dictation.mute_output = false;
        cfg.into()
    }

    #[test]
    fn joined_text_drops_the_cut_mark_in_both_languages() {
        assert_eq!(join("Envoie un message à…", " Paul pour dire que j’arrive."), "Envoie un message à Paul pour dire que j’arrive.");
        assert_eq!(join("Send a message to... ", "Paul saying I’m late."), "Send a message to Paul saying I’m late.");
        assert_eq!(join("Rappelle-moi de,", "acheter du pain"), "Rappelle-moi de acheter du pain");
    }

    #[tokio::test]
    async fn unfinished_request_waits_silently_for_its_end_and_sends_it_once() {
        Deps::simulated(async |d, queue, messages| {
            config::TEST_CONFIG.sync_scope(quiet_cfg(true), || {
                let t = Instant::now();
                let (first, rest) = (tr("Envoie un message à…", "Send a message to…"), tr("Paul pour dire que j’arrive.", "Paul saying I’m on my way."));
                let (mut s, verdict, _job) = judging(&d, t, first, 32_000);
                queue.lock().unwrap().chunks.clear();
                unfinished(&d, &mut s, verdict, t);
                let sent: Vec<_> = messages.try_iter().filter(|m| matches!(m, hud::AppMsg::Status { detail, .. } if detail == continue_hint())).collect();
                let [hud::AppMsg::Status { state: hud::State::Listening, detail, presented: Some(_), .. }] = &sent[..] else { panic!() };
                assert_eq!(detail, continue_hint());
                // Parole au-delà de l’attente : jamais coupée tant qu’elle dure.
                for i in 1..=70 {
                    mic(&d, 0.3);
                    assert_eq!(s.tick(&d, t + Duration::from_millis(50 * i)), Action::Wait);
                }
                assert!(s.utterance.active());
                let end = t + Duration::from_secs(4);
                let tx = s.begin_decode(&d, end);
                assert!(s.listening.is_none() && d.audio_state.lock().unwrap().hands_free.is_none());
                assert!(queue.lock().unwrap().chunks.is_empty(), "aucun bip pour la suite");
                tx.send(Some(rest.into())).unwrap();
                assert_eq!(s.tick(&d, end), Action::Send(join(first, rest)));
                assert!(s.fragment.is_none());
                assert!(!std::fs::read_to_string(d.lat.path()).unwrap_or_default().contains(rest));
            });
        }).await;
    }

    #[tokio::test]
    async fn unfinished_without_continuation_sends_nothing_and_says_so() {
        Deps::simulated(async |d, queue, messages| {
            config::TEST_CONFIG.sync_scope(quiet_cfg(false), || {
                let t = Instant::now();
                let (mut s, verdict, _job) = judging(&d, t, tr("Supprime la note Zorglub", "Delete the Zorglub note"), 16_000);
                queue.lock().unwrap().chunks.clear();
                unfinished(&d, &mut s, verdict, t);
                messages.try_iter().for_each(drop);
                for i in 1..=60 {
                    mic(&d, 0.);
                    assert_eq!(s.tick(&d, t + Duration::from_millis(50 * i)), Action::Wait);
                }
                assert!(!s.awake() && !s.follow_up && s.fragment.is_none() && s.decoding.is_none());
                assert!(d.audio_state.lock().unwrap().hands_free.is_none() && queue.lock().unwrap().chunks.is_empty());
                let Some(hud::AppMsg::Status { detail, presented: Some(_), .. }) = messages.try_iter().last() else { panic!() };
                assert!(detail.contains(tr("rien exécuté", "nothing executed")));
                let log = std::fs::read_to_string(d.lat.path()).unwrap();
                assert!(log.contains("hf_timeout") && !log.contains("Zorglub"));
            });
        }).await;
    }

    #[tokio::test]
    async fn complete_refused_or_slow_verdict_sends_the_first_text_once_as_usual() {
        Deps::simulated(async |d, _, _| {
            config::TEST_CONFIG.sync_scope(quiet_cfg(false), || {
                let text = tr("Quelle est la météo demain ?", "What is the weather tomorrow?");
                for case in 0..3 {
                    let t = Instant::now();
                    let (mut s, verdict, _job) = judging(&d, t, text, 16_000);
                    // Verdict sans reprise de parole : une seule demande.
                    assert!(s.listening.is_some());
                    let mut at = t;
                    for i in 1..=if case == 2 { 29 } else { 10 } {
                        mic(&d, 0.);
                        at = t + Duration::from_millis(50 * i);
                        assert_eq!(s.tick(&d, at), Action::Wait);
                    }
                    match case {
                        0 => verdict.send(false).unwrap(),
                        1 => drop(verdict),
                        _ => at = t + VERDICT_LIMIT,
                    }
                    assert_eq!(s.tick(&d, at), Action::Send(text.into()));
                    assert!(s.fragment.is_none() && s.listening.is_none());
                    assert!(d.audio_state.lock().unwrap().hands_free.is_none());
                }
            });
        }).await;
    }

    #[tokio::test]
    async fn continuing_speech_beats_a_complete_verdict_without_a_second_cue() {
        Deps::simulated(async |d, queue, messages| {
            config::TEST_CONFIG.sync_scope(quiet_cfg(false), || {
                let t = Instant::now();
                let first = tr("Ajoute à ma liste", "Add to my list");
                let rest = tr("du pain", "bread");
                let (mut s, verdict, _job) = judging(&d, t, first, 16_000);
                queue.lock().unwrap().chunks.clear();
                messages.try_iter().for_each(drop);
                for i in 1..=10 {
                    mic(&d, 0.3);
                    assert_eq!(s.tick(&d, t + Duration::from_millis(50 * i)), Action::Wait);
                }
                assert!(s.utterance.active());
                verdict.send(false).unwrap();
                let now = t + Duration::from_millis(550);
                mic(&d, 0.3);
                assert_eq!(s.tick(&d, now), Action::Wait);
                s.begin_decode(&d, now).send(Some(rest.into())).unwrap();
                assert_eq!(s.tick(&d, now), Action::Send(join(first, rest)));
                assert!(queue.lock().unwrap().chunks.is_empty());
                assert!(!messages.try_iter().any(|m| matches!(m, hud::AppMsg::Status { state: hud::State::Listening, .. })));
            });
        }).await;
    }

    #[tokio::test]
    async fn continuation_respects_cancel_cap_and_lost_overlay() {
        Deps::simulated(async |d, _, _| {
            config::TEST_CONFIG.sync_scope(quiet_cfg(false), || {
                let t = Instant::now();
                let first = tr("Envoie à Paul", "Send Paul");
                // « annule » dit en suite : rien n’est envoyé.
                let (mut s, verdict, _job) = judging(&d, t, first, 16_000);
                unfinished(&d, &mut s, verdict, t);
                s.begin_decode(&d, t).send(Some(tr("Annule.", "Cancel.").into())).unwrap();
                assert_eq!(s.tick(&d, t), Action::Reset);
                // Plafond commun de 60 s : la suite qui le dépasse n’envoie rien.
                let (mut s, verdict, _job) = judging(&d, t, first, TOTAL_SAMPLES - 8_000);
                unfinished(&d, &mut s, verdict, t);
                for i in 1..=40 {
                    mic(&d, 0.3);
                    assert_eq!(s.tick(&d, t + Duration::from_millis(50 * i)), Action::Wait);
                    if !s.awake() { break; }
                }
                assert!(!s.awake() && s.fragment.is_none() && d.audio_state.lock().unwrap().hands_free.is_none());
                assert!(std::fs::read_to_string(d.lat.path()).unwrap().contains("hf_too_long"));
                // Perte du témoin : abandon immédiat, même après un verdict positif.
                let (mut s, verdict, _job) = judging(&d, t, first, 16_000);
                verdict.send(true).unwrap();
                s.shown.store(false, Ordering::Release);
                assert_eq!(s.tick(&d, t), Action::Reset);
                // Bandeau remplacé pendant le jugement : abandon.
                let (mut s, _verdict, _job) = judging(&d, t, first, 16_000);
                d.hud.status(hud::State::Ready, "");
                assert_eq!(s.tick(&d, t), Action::Reset);
            });
        }).await;
    }

    #[tokio::test]
    async fn escape_during_the_verdict_aborts_it_and_never_sends() {
        Deps::simulated(async |d, _, _| {
            let mut orch = Orchestrator::new(d, tokio::sync::mpsc::unbounded_channel().0);
            let t = Instant::now();
            let (s, verdict, job) = judging(&orch.deps, t, tr("Écris à", "Write to"), 16_000);
            orch.listener = Some(s);
            orch.escape(Some(t));
            assert!(orch.listener.is_none() && orch.turn.is_none());
            assert!(job.await.unwrap_err().is_cancelled());
            assert!(verdict.send(true).is_err());
        }).await;
    }

    #[tokio::test]
    async fn only_an_eligible_final_request_is_judged() {
        Deps::simulated(async |d, _, _| {
            let t = Instant::now();
            let text = tr("Envoie un message à", "Send a message to");
            let mut cfg = (*config::get()).clone();
            cfg.decision.incomplete = false;
            config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                let mut s = ready(&d, t);
                s.phase = Phase::Request;
                assert_eq!(s.settle(&d, Action::Send(text.into()), t), Action::Send(text.into()));
                assert!(s.fragment.is_none());
            });
            cfg.decision.incomplete = true;
            config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                let mut s = ready(&d, t);
                s.phase = Phase::Request;
                assert!(!s.checkable(text), "pas de reprise sans compte de décision");
                s.disarm(&d);
            });
            cfg.decision.provider = "mock".into();
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                let mut s = ready(&d, t);
                assert_eq!(s.settle(&d, Action::Reset, t), Action::Reset);
                // Veille : jamais jugée.
                assert_eq!(s.settle(&d, Action::Send(text.into()), t), Action::Send(text.into()));
                s.phase = Phase::Request;
                s.decoded_len = TOTAL_SAMPLES - 8_000;
                assert_eq!(s.settle(&d, Action::Send(text.into()), t), Action::Send(text.into()));
                s.decoded_len = 16_000;
                for local in ["quelle heure est-il ?", "Read my notifications", "Questions", "Next question", "Réponse : test"] {
                    assert!(!super::super::can_check_fragment(local), "{local}");
                }
                s.disarm(&d);
                assert_eq!(s.settle(&d, Action::Send(text.into()), t), Action::Wait);
                assert!(s.fragment.as_ref().is_some_and(|f| f.verdict.is_some() && f.text == text));
                assert_eq!(d.hud.state(), hud::State::Listening);
                assert_eq!(s.tick(&d, t), Action::Wait);
                assert!(d.audio_state.lock().unwrap().hands_free.is_none());
                assert_eq!(s.tick(&d, t + Duration::from_millis(2_100)), Action::Reset);
            });
        }).await;
    }

    /// Le réveil fonctionne de nouveau : « Albert » ouvre la demande.
    fn s_wake(orch: &mut Orchestrator, now: Instant) {
        let s = orch.listener.as_mut().unwrap();
        s.begin_decode(&orch.deps, now).send(Some("Albert".into())).unwrap();
        orch.listen_at(now);
        assert!(orch.listener.as_ref().expect("réveil").awake());
    }
}
