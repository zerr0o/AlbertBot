//! Voix : envoie des clauses au sidecar piper, dont l'audio arrive dans la file
//! de lecture.
use std::sync::Arc;

use crate::audio::PlaybackQueue;
use crate::sidecar::SidecarClient;

pub struct Voice {
    sidecar: Option<Arc<SidecarClient>>,
    queue: PlaybackQueue,
}

impl Voice {
    pub fn new(sidecar: Option<Arc<SidecarClient>>, queue: PlaybackQueue) -> Self {
        Self { sidecar, queue }
    }

    pub fn available(&self) -> bool {
        self.sidecar.is_some()
    }

    pub fn say(&self, text: &str) {
        if let Some(sc) = &self.sidecar {
            sc.send(text);
        }
    }

    /// Coupe la parole tout de suite : audio en file et synthèses en cours.
    pub fn silence(&self) {
        if let Some(sc) = &self.sidecar {
            sc.cancel();
        }
        self.queue.lock().expect("file de lecture").clear();
    }

    /// De l'audio est en file de lecture.
    pub fn playing(&self) -> bool {
        !self.queue.lock().expect("file de lecture").is_empty()
    }

    /// Une synthèse demandée n'est pas encore revenue du sidecar.
    pub fn synthesizing(&self) -> bool {
        self.sidecar.as_ref().is_some_and(|sc| sc.pending())
    }
}
