//! Confirmation vocale : l'agent pose une question, l'utilisateur répond oui ou
//! non au micro. Sans réponse claire dans le délai, la réponse est non.
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

use crate::hud;
use crate::voice::Voice;

const TIMEOUT: Duration = Duration::from_secs(45);

pub struct Confirm {
    pending: Mutex<Option<oneshot::Sender<bool>>>,
    /// Une question à la fois : l'agent principal et les sous-agents partagent la voix.
    gate: tokio::sync::Mutex<()>,
    voice: Arc<Voice>,
    hud: hud::Handle,
}

impl Confirm {
    pub fn new(voice: Arc<Voice>, hud: hud::Handle) -> Self {
        Self { pending: Mutex::new(None), gate: tokio::sync::Mutex::new(()), voice, hud }
    }

    /// Dit `spoken`, affiche `shown` et attend la réponse.
    pub async fn ask(&self, spoken: &str, shown: &str) -> bool {
        let _one_at_a_time = self.gate.lock().await;
        let (tx, rx) = oneshot::channel();
        *self.pending.lock().expect("confirm") = Some(tx);
        // Un oui vaut pour le reste de la tâche en cours : on le dit.
        self.voice.say(&format!("{spoken} Oui vaut pour la suite de cette tâche. Dites oui ou non."));
        self.hud.status(hud::State::Confirm, shown);
        let answer = matches!(tokio::time::timeout(TIMEOUT, rx).await, Ok(Ok(true)));
        self.clear();
        answer
    }

    pub fn is_pending(&self) -> bool {
        self.pending.lock().expect("confirm").is_some()
    }

    /// Réponse de l'utilisateur. `None` = pas comprise : la question reste ouverte.
    pub fn answer(&self, answer: Option<bool>) {
        match answer {
            Some(a) => {
                if let Some(tx) = self.pending.lock().expect("confirm").take() {
                    let _ = tx.send(a);
                }
            }
            None => self.voice.say("Je n'ai pas compris. Dites oui ou non."),
        }
    }

    /// Abandonne la question en cours (tour annulé) : équivaut à non.
    pub fn clear(&self) {
        self.pending.lock().expect("confirm").take();
    }
}
