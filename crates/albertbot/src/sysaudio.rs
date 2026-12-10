//! Sourdine de la sortie audio par défaut de Windows (celle du mélangeur).
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};

fn endpoint() -> windows::core::Result<IAudioEndpointVolume> {
    unsafe {
        // Sans effet si COM est déjà initialisé sur ce thread.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate(CLSCTX_ALL, None)
    }
}

/// État de la sourdine ; `None` si la sortie audio est inaccessible.
pub fn muted() -> Option<bool> {
    unsafe { endpoint().ok()?.GetMute().ok().map(|m| m.as_bool()) }
}

pub fn set_muted(muted: bool) {
    if let Ok(e) = endpoint() {
        unsafe {
            let _ = e.SetMute(muted, std::ptr::null());
        }
    }
}
