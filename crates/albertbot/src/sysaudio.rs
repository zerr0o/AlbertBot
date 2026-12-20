//! Sourdine pendant la capture (dictée, parole ou mains libres) : ne jamais agir sur une
//! nouvelle sortie par défaut, ne rétablir que ce qu’on a coupé.
pub(crate) mod duck;
use std::time::Duration;
use windows::core::HSTRING;
#[cfg(not(test))]
use windows::core::Result;
#[cfg(not(test))]
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
#[cfg(not(test))]
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
#[cfg(not(test))]
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};

// Sous STA, utiliser l’appartement existant sans en prendre la propriété.
// S_OK et S_FALSE demandent chacun un CoUninitialize sur le même thread.
pub(crate) fn must_uninitialize(hr: windows::core::HRESULT) -> windows::core::Result<bool> {
    if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE { return Ok(false); }
    hr.ok().map(|()| true)
}

// Seul l’identifiant passe d’un thread Tokio à l’autre, jamais une interface COM.
#[cfg(not(test))]
fn devices<T>(use_devices: impl FnOnce(IMMDeviceEnumerator) -> Result<T>) -> Result<T> {
    unsafe {
        let cleanup = must_uninitialize(CoInitializeEx(None, COINIT_MULTITHREADED))?;
        let result = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(use_devices);
        if cleanup { CoUninitialize(); }
        result
    }
}

#[cfg(not(test))]
fn default_output() -> Option<HSTRING> {
    devices(|devices| unsafe {
        let id = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.GetId()?;
        let copy = id.to_hstring();
        CoTaskMemFree(Some(id.0.cast()));
        Ok(copy)
    }).ok()
}

#[cfg(not(test))]
fn change(id: &HSTRING, mute: bool) -> bool {
    devices(|devices| unsafe {
        let output: IAudioEndpointVolume = devices.GetDevice(id)?.Activate(CLSCTX_ALL, None)?;
        if output.GetMute()?.as_bool() == mute { return Ok(false); }
        output.SetMute(mute, std::ptr::null())?;
        Ok(true)
    }).unwrap_or(false)
}

// Tests : sortie simulée par thread, aucune API de périphérique.
#[cfg(test)]
thread_local! {
    pub(crate) static SIMULATED: std::cell::RefCell<(bool, Vec<bool>)> = Default::default();
}

#[cfg(test)]
fn default_output() -> Option<HSTRING> { Some("sortie simulée".into()) }

#[cfg(test)]
fn change(_: &HSTRING, mute: bool) -> bool {
    SIMULATED.with_borrow_mut(|(muted, calls)| {
        if *muted == mute { return false; }
        *muted = mute;
        calls.push(mute);
        true
    })
}

/// Rétablit le son de cette sortie quand on la lâche, quel que soit le chemin
/// de sortie, y compris l’arrêt de la tâche à la fermeture.
pub(crate) struct Restore(HSTRING);

impl Drop for Restore {
    fn drop(&mut self) {
        change(&self.0, false); // Sortie retirée : ne jamais se rabattre sur une autre.
    }
}

/// Une seule boucle décide de couper puis de rétablir le son. Aucune tâche
/// différée ne survit à la capture, même après un second appui très rapide.
#[derive(Default)]
pub(crate) enum CaptureMute {
    #[default]
    Idle,
    Waiting(HSTRING),
    Muted { _restore: Restore },
}

impl CaptureMute {
    pub(crate) fn prepare() -> Self {
        default_output().map_or(Self::Idle, Self::Waiting)
    }

    /// Mains libres : couper tout de suite la sortie par défaut actuelle.
    pub(crate) fn now() -> Self {
        let mut output = Self::prepare();
        output.update(Some(Duration::MAX));
        output
    }

    pub(crate) fn update(&mut self, held: Option<Duration>) {
        match (held, &*self) {
            // Laisser passer le son d’appui. Ne rétablir que ce qu’on a coupé.
            (Some(d), Self::Waiting(id)) if d >= Duration::from_millis(130) => {
                *self = if change(id, true) { Self::Muted { _restore: Restore(id.clone()) } } else { Self::Idle };
            }
            (None, _) => *self = Self::Idle,
            _ => (),
        }
    }
}

#[cfg(test)]
pub(crate) fn simulated_calls() -> Vec<bool> {
    SIMULATED.with_borrow_mut(|(_, calls)| std::mem::take(calls))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn com_cleanup_matches_the_current_apartment() {
        use windows::Win32::Foundation::{E_FAIL, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
        assert!(must_uninitialize(S_OK).unwrap());
        assert!(must_uninitialize(S_FALSE).unwrap());
        assert!(!must_uninitialize(RPC_E_CHANGED_MODE).unwrap());
        assert!(must_uninitialize(E_FAIL).is_err());
    }

    #[test]
    fn dictation_mute_never_follows_the_default_device_or_a_late_timer() {
        let after = Some(Duration::from_millis(150));
        let mut output = CaptureMute::prepare();
        output.update(Some(Duration::from_millis(129)));
        output.update(None);
        output.update(after);
        assert!(simulated_calls().is_empty());
        for already_muted in [false, true] {
            SIMULATED.with_borrow_mut(|(muted, _)| *muted = already_muted);
            let mut output = CaptureMute::prepare();
            for held in [after, after, None, None] { output.update(held); }
            // Déjà muet avant l’appui : rien à couper ni à rétablir.
            assert_eq!(simulated_calls(), if already_muted { vec![] } else { vec![true, false] });
            assert_eq!(SIMULATED.with_borrow(|s| s.0), already_muted);
        }
        SIMULATED.with_borrow_mut(|(muted, _)| *muted = false);
    }

    #[test]
    fn immediate_mute_is_restored_once_when_dropped() {
        let output = CaptureMute::now();
        assert_eq!(simulated_calls(), vec![true]);
        drop(output);
        assert_eq!(simulated_calls(), vec![false]);
        // Remise à zéro puis abandon : un seul rétablissement.
        let mut output = CaptureMute::now();
        output.update(None);
        drop(output);
        assert_eq!(simulated_calls(), vec![true, false]);
    }
}
