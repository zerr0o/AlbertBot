//! Horloge haute resolution : QueryPerformanceCounter converti en nanosecondes
//! avec arithmetique entiere (pas de perte de precision f64 pour des deltas
//! de l'ordre de la microseconde).

use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub struct Timer {
    freq: u64,
}

impl Timer {
    pub fn new() -> Self {
        let mut f: i64 = 0;
        unsafe { QueryPerformanceFrequency(&mut f) }.expect("QueryPerformanceFrequency");
        Timer { freq: f as u64 }
    }

    /// Compteur QPC brut.
    pub fn ticks(&self) -> u64 {
        let mut c: i64 = 0;
        unsafe { QueryPerformanceCounter(&mut c) }.expect("QueryPerformanceCounter");
        c as u64
    }

    /// Temps courant en nanosecondes (integer division).
    pub fn now_ns(&self) -> u64 {
        let t = self.ticks();
        let f = self.freq;
        (t / f).saturating_mul(1_000_000_000) + (t % f) * 1_000_000_000 / f
    }

    pub fn freq(&self) -> u64 {
        self.freq
    }
}
