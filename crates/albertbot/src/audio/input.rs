//! Le flux CPAL d’entrée n’est pas Send. Un seul thread le crée et le remplace.
//! Aucun appel au pilote ni attente sur le thread du HUD ou de l’orchestrateur.
use super::{AudioState, Stream, StreamFaults, check_format};
use crate::i18n::tr;
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex, Weak, atomic::Ordering, mpsc};
use std::time::{Duration, Instant};

// Les fautes définitives Input/Output restent prioritaires. Ces deux bits
// temporaires bloquent les actions et accords jusqu’au retour effectif du flux.
pub(super) const REOPENING: u8 = 4;
pub(super) const BROKEN: u8 = 8;
const STALL: Duration = Duration::from_secs(2);
const CAPTURE_GAP: Duration = Duration::from_millis(500);

pub(crate) enum Change { Lost, Restored(u32), Failed }

pub(crate) struct Mic {
    reopen: mpsc::SyncSender<u64>,
    generation: u64,
    last: Instant,
    first: Option<Instant>,
    rate: u32,
    attempts: u8,
    retry_at: Instant,
}

impl Mic {
    pub(crate) fn new(reopen: mpsc::SyncSender<u64>, now: Instant) -> Self {
        Self { reopen, generation: 0, last: now, first: None, rate: 0, attempts: 0, retry_at: now }
    }

    #[cfg(test)]
    pub(crate) fn simulate_packet(&mut self, generation: u64, now: Instant, rate: u32) {
        if self.generation == generation { self.rate = rate; }
        self.packet(generation, now);
    }

    /// Le silence numérique est un paquet valide. Ne jamais surveiller le
    /// niveau sonore ambiant pour décider d’une reconnexion.
    fn packet(&mut self, generation: u64, now: Instant) -> bool {
        if generation != self.generation { return false; }
        if now.saturating_duration_since(self.last) >= CAPTURE_GAP { self.first = None; }
        self.first.get_or_insert(now);
        self.last = now;
        self.attempts == 0
    }

    pub(crate) fn fresh_since(&self, pressed: Instant) -> bool {
        self.first.is_some() && self.last >= pressed && self.attempts == 0
    }

    pub(crate) fn poll(&mut self, now: Instant, recording: bool, faults: &StreamFaults) -> Option<Change> {
        let flags = faults.0.load(Ordering::Acquire);
        if flags & (Stream::Output as u8 | Stream::Input as u8) != 0 { return None; }
        let gap = now.saturating_duration_since(self.last);
        if self.attempts == 0 {
            if flags & BROKEN == 0 && gap < (if recording { CAPTURE_GAP } else { STALL }) { return None; }
            faults.0.fetch_or(REOPENING, Ordering::AcqRel);
        } else {
            // play() ne suffit pas : attendre plusieurs paquets du nouveau flux.
            if self.rate > 0 && gap < CAPTURE_GAP
                && self.first.is_some_and(|t| self.last.duration_since(t) >= Duration::from_millis(200))
                && faults.0.compare_exchange(REOPENING, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                self.attempts = 0;
                return Some(Change::Restored(self.rate));
            }
            if now < self.retry_at { return None; }
        }
        self.generation += 1;
        self.first = None;
        self.rate = 0;
        self.attempts = self.attempts.saturating_add(1);
        self.retry_at = now + Duration::from_secs(match self.attempts { 1 => 2, 2 => 4, 3 => 8, _ => 30 });
        // Canal borné : si le pilote est lui-même bloqué à la fermeture, ne
        // pas empiler de tâches ni attendre son thread depuis la boucle vocale.
        if self.reopen.try_send(self.generation).is_err() {
            faults.0.fetch_or(Stream::Input as u8, Ordering::Release);
            return Some(Change::Failed);
        }
        (self.attempts == 1).then_some(Change::Lost)
    }
}

impl AudioState {
    fn receive(&mut self, generation: u64, data: &[f32], stride: usize, rate: u32, now: Instant) {
        let Some(mic) = &mut self.mic else { return };
        if data.len() < stride || generation != mic.generation { return; }
        if mic.attempts == 0 && now.saturating_duration_since(mic.last) >= CAPTURE_GAP {
            // Un paquet juste avant le contrôle ne doit pas recoller deux bouts
            // de phrase. En appui, conserver le trou pour que poll annule la prise.
            if self.recording { return; }
            self.preroll.clear();
            self.hands_free = None;
        }
        if !mic.packet(generation, now) { return; }
        // Conserver les canaux natifs du périphérique puis passer en mono.
        for chunk in data.chunks_exact(stride) {
            let m = chunk.iter().sum::<f32>() / stride as f32;
            if self.recording {
                self.capture.push(m);
            } else {
                if let Some(buf) = &mut self.hands_free {
                    if buf.len() < rate as usize / 2 { buf.push(m); }
                }
                self.preroll.push_back(m);
                if self.preroll.len() > self.preroll_cap { self.preroll.pop_front(); }
            }
        }
    }
}

fn open(state: &Weak<Mutex<AudioState>>, faults: &StreamFaults, generation: u64) -> Result<(cpal::Stream, u32)> {
    let input_error = tr(
        "Micro indisponible. Autorisez les applications de bureau à utiliser le micro et vérifiez l’entrée par défaut dans Windows.",
        "Microphone unavailable. Allow desktop apps to use the microphone and check the default Windows input."
    );
    let device = cpal::default_host().default_input_device().context(tr(
        "Aucun micro détecté. Branchez un micro et sélectionnez-le comme entrée par défaut dans Windows.",
        "No microphone detected. Connect one and select it as the default Windows input."
    ))?;
    let cfg = device.default_input_config().context(input_error)?;
    check_format(&cfg, true)?;
    let rate = cfg.sample_rate().0;
    let stride = cfg.channels() as usize;
    let state = state.clone();
    let faults = faults.clone();
    let stream = device.build_input_stream(
        &cfg.config(),
        move |data: &[f32], _| {
            let Some(state) = state.upgrade() else { return };
            if let Ok(mut st) = state.lock() { st.receive(generation, data, stride, rate, Instant::now()); }
        },
        move |_| { faults.0.fetch_or(BROKEN, Ordering::Release); },
        None,
    ).context(input_error)?;
    stream.play().context(input_error)?;
    Ok((stream, rate))
}

pub(super) fn start(state: &Arc<Mutex<AudioState>>, faults: StreamFaults) -> Result<u32> {
    let (tx, rx) = mpsc::sync_channel(1);
    state.lock().expect("audio").mic = Some(Mic::new(tx, Instant::now()));
    // Le dernier propriétaire d’AudioState ferme le canal, sans cycle via CPAL.
    let state = Arc::downgrade(state);
    let (started, ready) = mpsc::channel();
    std::thread::Builder::new().name("albert-mic".into()).spawn(move || {
        let mut current = match open(&state, &faults, 0) {
            Err(e) => { let _ = started.send(Err(e)); return; }
            Ok((stream, rate)) => { if started.send(Ok(rate)).is_err() { return; } Some(stream) }
        };
        while let Ok(generation) = rx.recv() {
            // CPAL attend la fin de son callback dans Drop. Aucun verrou ici.
            drop(current.take());
            if state.strong_count() == 0 { break; }
            faults.0.fetch_and(!BROKEN, Ordering::AcqRel);
            let Ok((stream, rate)) = open(&state, &faults, generation) else { continue };
            let Some(state) = state.upgrade() else { break };
            let mut audio = state.lock().expect("audio");
            if let Some(mic) = &mut audio.mic {
                if mic.generation == generation { mic.rate = rate; }
            }
            current = Some(stream);
        }
    })?;
    ready.recv_timeout(Duration::from_secs(8)).context(tr("Démarrage du micro interrompu.", "Microphone startup interrupted."))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_just_before_poll_cannot_hide_a_cut_or_join_two_phrases() {
        let t = Instant::now();
        let (tx, rx) = mpsc::sync_channel(1);
        let mut audio = AudioState { mic: Some(Mic::new(tx, t)), preroll_cap: 10,
            hands_free: Some(vec![]), ..Default::default() };
        let faults = StreamFaults::default();
        audio.receive(0, &[0.2], 1, 16_000, t);
        let after = t + CAPTURE_GAP;
        audio.receive(0, &[0.3], 1, 16_000, after);
        assert!(audio.hands_free.is_none());
        assert_eq!(audio.preroll, [0.3]);
        assert!(audio.mic.as_mut().unwrap().poll(after, false, &faults).is_none());
        audio.recording = true;
        audio.receive(0, &[0.4], 1, 16_000, after);
        audio.receive(0, &[0.7], 1, 16_000, after + CAPTURE_GAP);
        assert_eq!(audio.capture, [0.4]);
        assert!(matches!(audio.mic.as_mut().unwrap().poll(after + CAPTURE_GAP, true, &faults), Some(Change::Lost)));
        assert_eq!(rx.try_recv().unwrap(), 1);
    }

    #[test]
    fn silent_packets_keep_the_mic_alive_but_an_input_error_reopens_it() {
        let t = Instant::now();
        let (tx, rx) = mpsc::sync_channel(1);
        let mut audio = AudioState { mic: Some(Mic::new(tx, t)), recording: true, ..Default::default() };
        let faults = StreamFaults::default();
        for i in 1..=35 {
            let now = t + Duration::from_millis(i * 100);
            audio.receive(0, &[0.; 8], 2, 16_000, now);
            assert!(audio.mic.as_mut().unwrap().poll(now, true, &faults).is_none());
        }
        assert_eq!(audio.capture.len(), 140);
        assert!(!faults.failed() && rx.try_recv().is_err());
        faults.0.fetch_or(BROKEN, Ordering::Release);
        assert!(matches!(audio.mic.as_mut().unwrap().poll(t + Duration::from_millis(3510), true, &faults), Some(Change::Lost)));
        assert_eq!(rx.try_recv().unwrap(), 1);
        assert!(faults.failed());
    }

    #[test]
    fn retries_are_spaced_and_only_the_latest_live_stream_can_restore_input() {
        let t = Instant::now();
        let (tx, rx) = mpsc::sync_channel(1);
        let mut mic = Mic::new(tx, t);
        let faults = StreamFaults::default();
        assert!(mic.poll(t + Duration::from_millis(1900), false, &faults).is_none());
        assert!(matches!(mic.poll(t + STALL, false, &faults), Some(Change::Lost)));
        let old = rx.try_recv().unwrap();
        assert!(mic.poll(t + Duration::from_millis(3999), false, &faults).is_none());
        assert!(rx.try_recv().is_err());
        assert!(mic.poll(t + Duration::from_secs(4), false, &faults).is_none());
        let new = rx.try_recv().unwrap();
        assert_ne!(old, new);
        mic.rate = 48_000;
        for ms in [4100, 4350] { assert!(!mic.packet(old, t + Duration::from_millis(ms))); }
        assert!(mic.poll(t + Duration::from_millis(4350), false, &faults).is_none());
        assert!(faults.failed());
        assert!(!mic.packet(new, t + Duration::from_millis(4400)));
        assert!(mic.poll(t + Duration::from_millis(4600), false, &faults).is_none());
        assert!(!mic.packet(new, t + Duration::from_millis(4650)));
        assert!(matches!(mic.poll(t + Duration::from_millis(4650), false, &faults), Some(Change::Restored(48_000))));
        assert!(!faults.failed());
        assert!(!mic.packet(old, t + Duration::from_millis(4700)));
        assert!(mic.packet(new, t + Duration::from_millis(4700)));
    }

    #[test]
    fn stuck_driver_does_not_block_the_control_loop_or_clear_an_output_fault() {
        for output in [false, true] {
            let (tx, _rx) = mpsc::sync_channel(1);
            let t = Instant::now();
            let mut mic = Mic::new(tx, t);
            let faults = StreamFaults::default();
            assert!(matches!(mic.poll(t + STALL, false, &faults), Some(Change::Lost)));
            if output {
                faults.on_error(Stream::Output, cpal::StreamError::DeviceNotAvailable);
                mic.rate = 16_000;
                for ms in [3700, 3950] { mic.packet(1, t + Duration::from_millis(ms)); }
                assert!(mic.poll(t + STALL * 2, false, &faults).is_none());
            } else {
                assert!(matches!(mic.poll(t + STALL * 2, false, &faults), Some(Change::Failed)));
            }
            assert!(faults.failed() && mic.poll(t + STALL * 3, false, &faults).is_none());
        }
    }
}
