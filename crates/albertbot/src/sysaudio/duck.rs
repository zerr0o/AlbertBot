//! Atténuation par session sur la sortie d’Albert, jamais sur le volume général.
//! Les objets Core Audio restent sur le même thread, hors du callback CPAL.
trait Volume {
    fn level(&self) -> Option<f32>;
    fn set(&self, value: f32) -> bool;
}

struct Lowered<V: Volume> {
    session: V,
    previous: f32,
    applied: f32,
}

impl<V: Volume> Lowered<V> {
    fn new(session: V) -> Option<Self> {
        let previous = session.level()?;
        if !(previous > 0. && previous <= 1.) { return None; }
        // Baisse de 80 % : conserver un cinquième, pas soustraire 80 points.
        let applied = previous * 0.2;
        if !session.set(applied) { return None; }
        Some(Self { session, previous, applied })
    }
}

impl<V: Volume> Drop for Lowered<V> {
    fn drop(&mut self) {
        // Un réglage de l’utilisateur ou de l’application reste prioritaire.
        if self.session.level().is_some_and(|v| (v - self.applied).abs() <= 0.00001) {
            self.session.set(self.previous);
        }
    }
}

fn eligible(pid: u32, active: bool, muted: bool) -> bool {
    active && !muted && pid != 0 && pid != std::process::id()
}

#[cfg(not(test))]
mod native {
    use super::*;
    use crate::audio::PlaybackQueue;
    use std::{collections::HashMap, sync::mpsc, thread, time::{Duration, Instant}};
    use windows::core::{HSTRING, Interface, Result};
    use windows::Win32::Media::Audio::{AudioSessionStateActive, IAudioSessionControl2, IAudioSessionManager2, ISimpleAudioVolume};
    use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};

    impl Volume for ISimpleAudioVolume {
        fn level(&self) -> Option<f32> { unsafe { self.GetMasterVolume().ok() } }
        fn set(&self, value: f32) -> bool { unsafe { self.SetMasterVolume(value, std::ptr::null()).is_ok() } }
    }

    type Sessions = HashMap<HSTRING, Lowered<ISimpleAudioVolume>>;

    fn include_new(manager: &IAudioSessionManager2, lowered: &mut Sessions) -> Result<()> {
        unsafe {
            let sessions = manager.GetSessionEnumerator()?;
            for i in 0..sessions.GetCount()? {
                // Une session inaccessible ou disparue ne bloque pas les autres.
                let Ok(control) = sessions.GetSession(i).and_then(|s| s.cast::<IAudioSessionControl2>()) else { continue };
                let Ok(volume) = control.cast::<ISimpleAudioVolume>() else { continue };
                if !eligible(control.GetProcessId().unwrap_or(0), control.GetState().ok() == Some(AudioSessionStateActive),
                    volume.GetMute().map_or(true, |v| v.as_bool())) { continue; }
                let Ok(raw) = control.GetSessionInstanceIdentifier() else { continue };
                let key = raw.to_hstring();
                CoTaskMemFree(Some(raw.0.cast()));
                if key.is_empty() || lowered.contains_key(&key) { continue; }
                if let Some(level) = Lowered::new(volume) { lowered.insert(key, level); }
            }
        }
        Ok(())
    }

    pub(crate) struct Duck {
        stop: mpsc::Sender<()>,
        thread: Option<thread::JoinHandle<()>>,
    }

    impl Duck {
        pub(crate) fn start(queue: PlaybackQueue) -> Option<Self> {
            let output = super::super::default_output()?;
            let (stop, rx) = mpsc::channel();
            let thread = thread::Builder::new().name("albert-volume".into()).spawn(move || {
                let _ = super::super::devices(|devices| {
                    let manager: IAudioSessionManager2 = unsafe { devices.GetDevice(&output)?.Activate(CLSCTX_ALL, None)? };
                    let mut lowered = Sessions::new();
                    let mut scan = Instant::now();
                    while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(Duration::from_millis(20)) {
                        let speaking = match queue.try_lock() {
                            Ok(q) => q.speaking(),
                            Err(std::sync::TryLockError::WouldBlock) => continue,
                            Err(_) => break,
                        };
                        if !speaking {
                            lowered.clear();
                            scan = Instant::now();
                        } else if Instant::now() >= scan {
                            let _ = include_new(&manager, &mut lowered);
                            scan = Instant::now() + Duration::from_millis(250);
                        }
                    }
                    // Les gardes sont détruites ici, avant CoUninitialize.
                    Ok(())
                });
            }).ok()?;
            Some(Self { stop, thread: Some(thread) })
        }
    }

    impl Drop for Duck {
        fn drop(&mut self) {
            let _ = self.stop.send(());
            if let Some(thread) = self.thread.take() { let _ = thread.join(); }
        }
    }
}

#[cfg(not(test))]
pub(crate) use native::Duck;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    impl Volume for &Cell<f32> {
        fn level(&self) -> Option<f32> { Some(self.get()) }
        fn set(&self, value: f32) -> bool { Cell::set(self, value); true }
    }

    #[test]
    fn attenuation_is_relative_and_restores_only_our_changes() {
        for (start, during) in [(1., 0.2), (0.5, 0.1), (0.25, 0.05)] {
            let volume = Cell::new(start);
            let guard = Lowered::new(&volume).unwrap();
            assert_eq!(volume.get(), during);
            drop(guard);
            assert_eq!(volume.get(), start);
            let guard = Lowered::new(&volume).unwrap();
            volume.set(0.35);
            drop(guard);
            assert_eq!(volume.get(), 0.35);
        }
        assert!(Lowered::new(&Cell::new(0.)).is_none());
        let other = std::process::id() + 1;
        assert!(eligible(other, true, false));
        assert!(!eligible(other, false, false) && !eligible(other, true, true));
        assert!(!eligible(std::process::id(), true, false) && !eligible(0, true, false));
    }
}
