//! Un accord concerne une seule demande et sa réponse enregistrée pendant le PTT.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

use crate::hud;
use crate::voice::Voice;

const TIMEOUT: Duration = Duration::from_secs(45);

/// Règle commune à tous les outils. Ne pas tronquer, masquer ni réordonner la question.
pub(crate) fn displayable(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= hud::DETAIL_LIMIT
        && safe_text(text)
}

/// Indépendant de la place disponible pour afficher une confirmation.
pub(crate) fn safe_text(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() || matches!(c, '\u{061C}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'))
        && crate::journal::redact(text) == text
}

struct Question {
    id: u64,
    deadline: Instant,
    presented: Arc<AtomicBool>,
    recording: bool,
    mission: bool,
    reply: oneshot::Sender<bool>,
}

pub struct Confirm {
    pending: Mutex<Option<Question>>,
    voice: Arc<Voice>,
    hud: hud::Handle,
    unlocked: fn() -> bool,
}

/// Même un abandon de la future (Échap, dépassement de délai) retire la question.
struct Waiting<'a>(&'a Confirm, u64);
impl Drop for Waiting<'_> {
    fn drop(&mut self) { self.0.take(self.1); }
}

impl Confirm {
    pub fn new(voice: Arc<Voice>, hud: hud::Handle) -> Self {
        Self { pending: Mutex::new(None), voice, hud, unlocked: || hud::visible() && hud::session_unlocked() }
    }

    pub(crate) fn audio_failed(&self) -> bool { self.voice.faults.failed() }

    pub(crate) fn available(&self) -> bool { !self.audio_failed() && (self.unlocked)() }

    /// Une seule question visible. Ne pas solliciter un oui pour un détail tronqué.
    pub async fn ask(&self, spoken: &str, shown: &str) -> bool {
        self.ask_for(spoken, shown, false).await
    }

    pub(crate) async fn ask_for(&self, spoken: &str, shown: &str, mission: bool) -> bool {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if !self.available() || !displayable(shown) {
            return false;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (reply, rx) = oneshot::channel();
        {
            let mut slot = self.pending.lock().expect("confirm");
            if slot.is_some() || self.audio_failed() { return false; }
            let presented = self.hud.present(hud::State::Confirm, shown);
            *slot = Some(Question { id, deadline: Instant::now() + TIMEOUT, presented, recording: false, mission, reply });
        }
        let _waiting = Waiting(self, id);
        let origin = if mission { crate::i18n::tr("Mission en arrière-plan. ", "Background mission. ") } else { "" };
        self.voice.say_confirmation(&crate::tr_fmt!(
            "{origin}{spoken} Pour cette demande seulement, dites oui ou non.",
            "{origin}{spoken} Say yes or no for this request only."
        ));
        matches!(tokio::time::timeout(TIMEOUT, rx).await, Ok(Ok(true))) && self.available()
    }

    /// Capturé au début de l'appui, pas au retour de la transcription. Même un
    /// appui rejeté consomme son enregistrement, jamais réinterprété en demande.
    pub(crate) fn begin_answer(&self) -> Option<u64> {
        let mut slot = self.pending.lock().expect("confirm");
        let q = slot.as_mut()?;
        let id = q.id;
        if q.recording || !q.presented.load(Ordering::Acquire) || self.hud.state() != hud::State::Confirm
            || Instant::now() >= q.deadline || !self.available() {
            drop(slot);
            self.take(id);
        } else {
            q.recording = true;
        }
        Some(id)
    }

    #[cfg(test)]
    pub(crate) fn simulated_press(&self) -> u64 {
        self.pending.lock().unwrap().as_ref().unwrap().presented.store(true, Ordering::Release);
        self.begin_answer().unwrap()
    }

    pub(crate) fn ticket(&self) -> Option<u64> {
        self.pending.lock().expect("confirm").as_ref().map(|q| q.id)
    }

    pub(crate) fn mission_pending(&self) -> bool {
        self.pending.lock().expect("confirm").as_ref().is_some_and(|q| q.mission)
    }

    pub fn is_pending(&self) -> bool { self.ticket().is_some() }

    fn take(&self, id: u64) -> Option<Question> {
        let mut slot = self.pending.lock().expect("confirm");
        if slot.as_ref()?.id != id { return None; }
        self.hud.dismiss_prompt();
        let q = slot.take()?;
        // Une mission peut demander un accord sans tour vocal à terminer.
        if q.mission { self.hud.status(hud::State::Ready, ""); }
        Some(q)
    }

    /// Hors délai, sans parole, ambigu ou session verrouillée : refuser. Une
    /// ancienne réponse ne ferme pas non plus une nouvelle question.
    pub(crate) fn answer(&self, id: u64, answer: Option<bool>) {
        if let Some(q) = self.take(id) {
            // Le rendu a pu être invalidé entre l’appui et la fin de la transcription.
            let allowed = q.recording && answer == Some(true) && q.presented.load(Ordering::Acquire)
                && Instant::now() < q.deadline && self.available();
            let _ = q.reply.send(allowed);
        }
    }

    pub fn clear(&self) {
        if let Some(id) = self.ticket() { self.take(id); }
    }

    #[cfg(test)]
    pub(crate) fn simulated() -> Self {
        let (tx, _rx) = std::sync::mpsc::channel();
        let voice = Arc::new(Voice::new(Default::default(), 48000, tokio::runtime::Handle::current()));
        Self::simulated_with(voice, hud::Handle::new(tx))
    }

    #[cfg(test)]
    pub(crate) fn simulated_with(voice: Arc<Voice>, hud: hud::Handle) -> Self {
        Self { unlocked: || true, ..Self::new(voice, hud) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_late_answer_cannot_approve_or_close_the_next_question() {
        let c = Confirm::simulated();
        let mut first = Box::pin(c.ask("Lire ?", "Lire A ?"));
        assert!(futures::poll!(&mut first).is_pending());
        let old = c.simulated_press();
        c.pending.lock().unwrap().as_mut().unwrap().deadline = Instant::now();
        c.answer(old, Some(true));
        assert!(!first.await);
        let mut second = Box::pin(c.ask("Delete?", "Delete B?"));
        assert!(futures::poll!(&mut second).is_pending());
        let current = c.simulated_press();
        assert_ne!(old, current);
        c.answer(old, Some(true));
        assert_eq!(c.ticket(), Some(current));
        c.answer(current, None);
        assert!(!second.await);
        assert!(!c.is_pending());
        assert!(c.hud.state() != hud::State::Confirm);
    }

    #[tokio::test]
    async fn only_a_single_press_after_display_can_answer() {
        let c = Confirm::simulated();
        for already_pressed in [false, true] {
            let mut first = Box::pin(c.ask("Read?", "Read A?"));
            assert!(futures::poll!(&mut first).is_pending());
            let id = c.ticket().unwrap();
            if already_pressed { assert_eq!(c.simulated_press(), id); }
            assert_eq!(c.begin_answer(), Some(id));
            c.answer(id, Some(true));
            assert!(!first.await);
            assert!(!c.is_pending());
        }
    }

    #[tokio::test]
    async fn stream_loss_invalidates_a_yes_even_before_the_next_tick() {
        for answered in [false, true] {
            let c = Arc::new(Confirm::simulated());
            let foreground = crate::tools::Ctx::new(Arc::default(), c.clone());
            let mission = crate::tools::Ctx::background(Arc::default(), c.clone());
            assert!(!foreground.stopped() && !mission.stopped());
            let mut asking = Box::pin(c.ask("Read?", "Read A?"));
            assert!(futures::poll!(&mut asking).is_pending());
            let id = c.simulated_press();
            if answered { c.answer(id, Some(true)); }
            c.voice.faults.on_error(crate::audio::Stream::Input, cpal::StreamError::DeviceNotAvailable);
            assert!(foreground.stopped() && !mission.stopped());
            if !answered { c.answer(id, Some(true)); }
            assert!(!asking.await, "accepted a yes after loss of the microphone");
            let mut next = Box::pin(c.ask("Read?", "Read B?"));
            assert_eq!(futures::poll!(&mut next), std::task::Poll::Ready(false));
        }
    }

    #[tokio::test]
    async fn a_prompt_that_no_longer_fits_cannot_be_approved() {
        let c = Confirm::simulated();
        let mut asking = Box::pin(c.ask("Read A?", "Read A?"));
        assert!(futures::poll!(&mut asking).is_pending());
        let id = c.simulated_press();
        // Le bandeau n'est plus lisible pendant la transcription du « oui ».
        c.pending.lock().unwrap().as_ref().unwrap().presented.store(false, Ordering::Release);
        c.answer(id, Some(true));
        assert!(!asking.await);
        assert!(!c.is_pending());
    }

    #[tokio::test]
    async fn a_dictation_ending_does_not_replace_the_question() {
        let c = Confirm::simulated();
        let mut asking = Box::pin(c.ask("Read A?", "Read A?"));
        assert!(futures::poll!(&mut asking).is_pending());
        for state in [hud::State::Dictation, hud::State::Thinking, hud::State::Speaking, hud::State::Ready] {
            c.hud.status(state, "");
            assert_eq!(c.hud.state(), hud::State::Confirm);
        }
        c.answer(c.simulated_press(), Some(true));
        assert!(asking.await);
        assert_eq!(c.hud.state(), hud::State::Thinking);
        c.hud.status(hud::State::Speaking, "");
        assert_eq!(c.hud.state(), hud::State::Speaking);
    }

    #[test]
    fn refuse_secrets_and_hidden_controls_on_every_surface() {
        for s in ["", "   ", "x\nX", "a\u{202e}b", "type: password=fictitious"] {
            assert!(!displayable(s));
        }
        assert!(displayable("Déplacer X vers Y ?"));
        assert!(displayable("Move X to Y?"));
    }

    #[tokio::test]
    async fn escape_dropped_question_lock_and_truncation_all_deny() {
        let mut c = Confirm::simulated();
        let mut asking = Box::pin(c.ask("Read?", "Read X?"));
        assert!(futures::poll!(&mut asking).is_pending());
        assert!(!c.ask("Another?", "Another?").await);
        c.clear();
        assert!(!asking.await);
        let mut abandoned = Box::pin(c.ask("Read?", "Read Y?"));
        assert!(futures::poll!(&mut abandoned).is_pending());
        drop(abandoned);
        assert!(!c.is_pending());
        assert!(!c.ask("Read?", &"x".repeat(hud::DETAIL_LIMIT + 1)).await);
        c.unlocked = || false;
        assert!(!c.ask("Read?", "Read X?").await);
        assert!(!c.is_pending());
    }
}
