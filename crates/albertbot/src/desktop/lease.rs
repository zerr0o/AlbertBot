//! Bail mono-détenteur + latch d'arrêt (port de la spec PrimeAgentGUI,
//! spikes/p2/port-spec.md §3 lease.rs). AlbertBot est mono-agent : pas de bail
//! inter-processus, mais le latch stop + les générations sont conservés — toute
//! commande mutante avec génération < stop_generation est refusée (STALE_GENERATION) ;
//! le latch ne se lève que sur un enable explicite (travail frais accepté).
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

pub struct Lease {
    enabled: AtomicBool,
    latched_stop: AtomicBool,
    stop_generation: AtomicU64,
    frame_generation: AtomicU64,
    last_activity: Mutex<Instant>,
}

impl Default for Lease {
    fn default() -> Self {
        Self::new()
    }
}

impl Lease {
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(true),
            latched_stop: AtomicBool::new(false),
            stop_generation: AtomicU64::new(0),
            frame_generation: AtomicU64::new(1),
            last_activity: Mutex::new(Instant::now()),
        }
    }

    /// Réarme le bail après un latch (appelé uniquement sur nouvelle demande explicite).
    pub fn enable(&self) {
        self.latched_stop.store(false, Ordering::SeqCst);
        self.frame_generation.fetch_add(1, Ordering::SeqCst);
        self.touch();
    }

    /// Latch d'arrêt : bloque toute commande mutante de générations antérieures.
    pub fn stop(&self) {
        self.latched_stop.store(true, Ordering::SeqCst);
        self.stop_generation.fetch_add(1, Ordering::SeqCst);
        self.touch();
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    pub fn is_latched(&self) -> bool {
        self.latched_stop.load(Ordering::SeqCst)
    }

    /// Vérification pré-commande mutante : Ok(()) ou Err("STALE_GENERATION").
    pub fn check_mutating(&self, generation: u64) -> Result<(), &'static str> {
        if self.is_latched() && generation < self.stop_generation.load(Ordering::SeqCst) {
            return Err("STALE_GENERATION");
        }
        Ok(())
    }

    pub fn bump_frame_generation(&self) -> u64 {
        self.frame_generation.fetch_add(1, Ordering::SeqCst)
    }

    pub fn frame_generation(&self) -> u64 {
        self.frame_generation.load(Ordering::SeqCst)
    }

    pub fn touch(&self) {
        *self.last_activity.lock().expect("lease mutex") = Instant::now();
    }

    pub fn idle_secs(&self) -> f64 {
        self.last_activity.lock().expect("lease mutex").elapsed().as_secs_f64()
    }
}
