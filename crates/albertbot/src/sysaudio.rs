//! Sourdine de dictée : ne jamais agir sur une nouvelle sortie par défaut.
use std::time::Duration;
use windows::core::{HSTRING, Result};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};

// Sous STA, utiliser l’appartement existant sans en prendre la propriété.
// S_OK et S_FALSE demandent chacun un CoUninitialize sur le même thread.
pub(crate) fn must_uninitialize(hr: windows::core::HRESULT) -> Result<bool> {
    if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE { return Ok(false); }
    hr.ok().map(|()| true)
}

// Seul l’identifiant passe d’un thread Tokio à l’autre, jamais une interface COM.
fn devices<T>(use_devices: impl FnOnce(IMMDeviceEnumerator) -> Result<T>) -> Result<T> {
    unsafe {
        let cleanup = must_uninitialize(CoInitializeEx(None, COINIT_MULTITHREADED))?;
        let result = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).and_then(use_devices);
        if cleanup { CoUninitialize(); }
        result
    }
}

fn change(id: &HSTRING, mute: bool) -> bool {
    devices(|devices| unsafe {
        let output: IAudioEndpointVolume = devices.GetDevice(id)?.Activate(CLSCTX_ALL, None)?;
        if output.GetMute()?.as_bool() == mute { return Ok(false); }
        output.SetMute(mute, std::ptr::null())?;
        Ok(true)
    }).unwrap_or(false)
}

/// Une seule boucle décide de couper puis de rétablir le son. Aucune tâche
/// différée ne survit à la dictée, même après un second appui très rapide.
#[derive(Default)]
pub(crate) enum DictationMute {
    #[default]
    Idle,
    Waiting(HSTRING),
    Muted(HSTRING),
}

impl DictationMute {
    pub(crate) fn prepare() -> Self {
        devices(|devices| unsafe {
            let id = devices.GetDefaultAudioEndpoint(eRender, eConsole)?.GetId()?;
            let copy = id.to_hstring();
            CoTaskMemFree(Some(id.0.cast()));
            Ok(Self::Waiting(copy))
        }).unwrap_or_default()
    }

    pub(crate) fn update(&mut self, held: Option<Duration>) {
        self.update_with(held, change);
    }

    fn update_with(&mut self, held: Option<Duration>, set: impl FnOnce(&HSTRING, bool) -> bool) {
        match (held, &*self) {
            // Laisser passer le son d’appui. Ne rétablir que ce qu’on a coupé.
            (Some(d), Self::Waiting(id)) if d >= Duration::from_millis(130) => {
                *self = if set(id, true) { Self::Muted(id.clone()) } else { Self::Idle };
            }
            (None, Self::Muted(id)) => {
                set(id, false); // Sortie retirée : ne jamais se rabattre sur une autre.
                *self = Self::Idle;
            }
            (None, _) => *self = Self::Idle,
            _ => (),
        }
    }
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
        let mut output = DictationMute::Waiting("A".into());
        let after = Some(Duration::from_millis(150));
        output.update_with(Some(Duration::from_millis(129)), |_, _| panic!());
        output.update_with(None, |_, _| panic!());
        output.update_with(after, |_, _| panic!());
        for changed in [false, true] {
            let mut output = DictationMute::Waiting("B".into());
            let mut calls = vec![];
            for held in [after, after, None, None] {
                output.update_with(held, |id, mute| {
                    assert_eq!(id, &HSTRING::from("B"));
                    calls.push(mute);
                    changed
                });
            }
            assert_eq!(calls, if changed { vec![true, false] } else { vec![true] });
        }
    }
}
