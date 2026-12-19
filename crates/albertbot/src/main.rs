//! AlbertBot : point d'entrée. Charge les réglages, démarre l'audio, la voix,
//! la transcription et l'agent, puis affiche le HUD.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use albertbot::{agent::Agent, audio, config, confirm::Confirm, desktop, hud, latency, orchestrator, voice::Voice};
use anyhow::Context as _;
use serde_json::json;
use std::sync::Arc;

/// Le sous-système Windows n'a pas de console. Avant le HUD, proposer une
/// reprise native ; ne montrer que le diagnostic prévu, pas la chaîne d'erreurs.
fn prepare() -> anyhow::Result<(bool, latency::LatencyLog, audio::Audio)> {
    let first_run = config::init()?;
    let (lat, audio) = start_session(&config::root().join("logs"), audio::start)?;
    Ok((first_run, lat, audio))
}

fn start_session<T>(logs: &std::path::Path, start_audio: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<(latency::LatencyLog, T)> {
    // La rotation du journal de la session précédente doit attendre une
    // ouverture audio réussie, même après plusieurs tentatives annulées.
    let audio = start_audio()?;
    let lat = latency::LatencyLog::new(logs.join("albertbot-latency.jsonl")).with_context(|| {
        let folder = logs.display();
        albertbot::tr_fmt!(
            "Journal inaccessible : {folder}\nFermez toute autre instance d’AlbertBot dans ce dossier. Vérifiez les droits d’écriture et l’espace libre.",
            "Cannot write the log: {folder}\nClose any other copy of AlbertBot running from this folder. Check write permissions and free space."
        )
    })?;
    Ok((lat, audio))
}

/// Instance unique par session Windows interactive : un événement nommé
/// auto-reset. La création est atomique ; l'appel suivant le signale puis sort,
/// et l'instance initiale le consomme pour rouvrir ses réglages.
struct Instance(std::os::windows::io::OwnedHandle);

impl Instance {
    const NAME: windows::core::PCWSTR = windows::core::w!("Local\\AlbertBot.Instance");

    /// `Ok(None)` : une instance existe déjà et vient d'être réveillée.
    fn claim(name: windows::core::PCWSTR) -> windows::core::Result<Option<Self>> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::{CreateEventW, SetEvent};
        let event = unsafe { CreateEventW(None, false, false, name) }?;
        let existing = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        // CreateEventW nous donne un handle possédé, y compris si l'événement existait.
        let instance = Self(unsafe { OwnedHandle::from_raw_handle(event.0) });
        if !existing { return Ok(Some(instance)); }
        unsafe { SetEvent(event) }?;
        Ok(None)
    }

    fn signaled(&self, timeout_ms: u32) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0}, System::Threading::WaitForSingleObject};
        unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), timeout_ms) == WAIT_OBJECT_0 }
    }
}

fn main() {
    use windows::core::{w, HSTRING};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDRETRY, MB_ICONERROR, MB_RETRYCANCEL};
    // Pas de lecture du profil ni d'ouverture audio ou du journal sur un second clic.
    let instance = match Instance::claim(Instance::NAME) {
        Ok(Some(first)) => first,
        Ok(None) => return,
        Err(_) => {
            unsafe { MessageBoxW(None, w!("Impossible de vérifier l’instance active. Relancez AlbertBot avec les mêmes droits.\nCannot check the running instance. Start AlbertBot with the same permissions."), w!("AlbertBot"), MB_ICONERROR) };
            return;
        }
    };
    // Avant toute fenêtre : sans cela, les coordonnées physiques de la capture
    // divergent des coordonnées logiques dès que l'échelle d'affichage n'est pas 100 %.
    unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    }
    .ok();

    let (first_run, lat, audio) = loop {
        match prepare() {
            Ok(ready) => break ready,
            Err(e) => {
                let message = HSTRING::from(e.to_string());
                let choice = unsafe { MessageBoxW(None, &message, w!("AlbertBot"), MB_RETRYCANCEL | MB_ICONERROR) };
                if choice != IDRETRY { return; }
            }
        }
    };
    let lat = Arc::new(lat);
    latency::set_global(lat.clone());
    lat.event("app_start", json!({ "first_run": first_run }));

    let (app_tx, app_rx) = std::sync::mpsc::channel::<hud::AppMsg>();
    let hud_handle = hud::Handle::new(app_tx.clone());
    // Un clic pendant la préparation est conservé jusqu'à l'ouverture du pont GPUI.
    let activate = hud_handle.clone();
    std::thread::spawn(move || {
        while instance.signaled(windows::Win32::System::Threading::INFINITE) {
            activate.open_settings();
        }
    });
    let rt = albertbot::runtime();
    let voice = Arc::new(Voice::new(audio.queue.clone(), audio.device_rate, rt.handle().clone()));
    let mut reloads = orchestrator::listen_settings();
    let mut voice_error = voice.configure(&config::get().voice);
    if voice_error.is_some() {
        lat.event("voice_error", json!({}));
    }
    let confirm = Arc::new(Confirm::new(voice.clone(), hud_handle.clone()));
    albertbot::subagents::init(lat.clone(), confirm.clone());
    rt.spawn(albertbot::tools::process::monitor());
    let desktop = desktop::Desktop::new();
    albertbot::keyblock::spawn();

    let boot = {
        let (hud, lat, voice) = (hud_handle.clone(), lat.clone(), voice.clone());
        let audio_state = audio.state.clone();
        let native_rate = audio.native_rate;
        async move {
            let agent = loop {
                hud.status(hud::State::Boot, albertbot::i18n::tr("préparation des outils", "preparing tools"));
                let cfg = config::get();
                let tools = Arc::new(albertbot::tools::Registry::local(&cfg, desktop.clone(), lat.path()));
                match Agent::build(&cfg, tools, voice.clone(), confirm.clone(), hud.clone(), lat.clone(), None) {
                    Ok(agent) => break Arc::new(agent),
                    Err(_) => {
                        // Catégorie sans URL, configuration ni texte du fournisseur.
                        let cause = if cfg.provider().is_none() { "missing_provider" } else { "model_init" };
                        lat.event("agent_error", json!({"code": cause}));
                        hud.status(hud::State::Error, albertbot::i18n::tr(
                            "Modèle indisponible. Choisissez un fournisseur et un modèle puis cliquez sur Appliquer.",
                            "Model unavailable. Choose a provider and model, then click Apply."
                        ));
                        hud.open_settings();
                        let updated = loop {
                            let Some((cfg, mode)) = reloads.recv().await else { return Ok(()) };
                            match mode {
                                orchestrator::Reload::Language | orchestrator::Reload::Models => (),
                                orchestrator::Reload::Erase(kind, reply) => {
                                    if !reply.is_closed() {
                                        let _ = reply.send(orchestrator::erase_idle(kind, &lat, None));
                                    }
                                }
                                orchestrator::Reload::Refresh => break (*config::get()).clone(),
                                orchestrator::Reload::AfterTurn if !cfg.same_protected_settings(&config::get()) => (),
                                _ => break cfg,
                            }
                        };
                        config::set(updated);
                        voice_error = voice.configure(&config::get().voice);
                    }
                }
            };
            if first_run || voice_error.is_some() || albertbot::models::transcription_pack(&config::get().audio.transcription).is_err() {
                hud.open_settings();
            }
            orchestrator::run(orchestrator::Deps { audio_state, native_rate, agent, voice, confirm, desktop, hud, lat }, reloads).await
        }
    };
    let hud_for_errors = hud_handle.clone();
    let session = rt.spawn(async move {
        if let Err(e) = boot.await {
            hud_for_errors.status(hud::State::Error, &format!("{e:#}"));
            // Sans modèle utilisable, la suite se règle dans les réglages.
            hud_for_errors.open_settings();
        }
    });

    hud::spawn_tray(app_tx);
    // Bloque le thread principal jusqu'à « Quitter ».
    hud::run(app_rx, voice);
    // Le runtime est statique : sans cela, une sourdine en cours ne serait jamais
    // rendue. L'abandon de la tâche lâche l'écoute, qui rétablit le son.
    session.abort();
    let _ = rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(2), session).await });

    lat.event("app_exit", json!({}));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_audio_failure_preserves_the_previous_session_until_ready() {
        let dir = std::env::temp_dir().join(format!("albert-start-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("albertbot-latency.jsonl");
        let previous = b"{\"event\":\"app_exit\"}\n";
        std::fs::write(&path, previous).unwrap();
        for reason in ["no input", "no output", "bad format"] {
            let failed = start_session::<()>(&dir, || anyhow::bail!(reason));
            assert_eq!(failed.err().unwrap().to_string(), reason);
            assert_eq!(std::fs::read(&path).unwrap(), previous);
        }
        let (log, ()) = start_session(&dir, || Ok(())).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        drop(log);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn second_claim_wakes_the_first_instance_once() {
        let name = windows::core::HSTRING::from(format!(
            "Local\\AlbertBot.Test.{}.{}",
            std::process::id(),
            chrono::Utc::now().timestamp_micros()
        ));
        let name = windows::core::PCWSTR(name.as_ptr());
        let first = Instance::claim(name).unwrap().expect("première instance");
        assert!(!first.signaled(0));
        // Même plusieurs clics pendant la préparation ne demandent qu'une ouverture.
        for _ in 0..3 { assert!(Instance::claim(name).unwrap().is_none()); }
        assert!(first.signaled(0));
        assert!(!first.signaled(0));
        assert!(Instance::claim(name).unwrap().is_none());
        assert!(first.signaled(0));
        drop(first);
        assert!(Instance::claim(name).unwrap().is_some(), "relance après Quitter");
    }
}
