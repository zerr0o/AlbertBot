//! AlbertBot : point d'entrée. Charge les réglages, démarre l'audio, la voix,
//! la transcription et l'agent, puis affiche le HUD.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use albertbot::{agent::Agent, audio, config, confirm::Confirm, desktop, hud, latency, orchestrator, sidecar, stt, voice::Voice};
use anyhow::Context as _;
use serde_json::json;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let config_error = config::init();
    // Avant toute fenêtre : sans cela, les coordonnées physiques de la capture
    // divergent des coordonnées logiques dès que l'échelle d'affichage n'est pas 100 %.
    unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    }
    .ok();

    let root = config::root();
    let lat = Arc::new(latency::LatencyLog::new(root.join("logs").join("albertbot-latency.jsonl"))?);
    lat.event("app_start", json!({ "root": root.display().to_string() }));
    if let Some(e) = &config_error {
        lat.event("config_error", json!({ "err": e }));
    }

    let (app_tx, app_rx) = std::sync::mpsc::channel::<hud::AppMsg>();
    let hud_handle = hud::Handle::new(app_tx.clone());
    let audio = audio::start()?;
    let sidecar_exe = std::env::current_exe()?.with_file_name("tts-sidecar.exe");
    let sidecar = sidecar::spawn(&sidecar_exe, audio.queue.clone(), audio.device_rate);
    if sidecar.is_none() {
        lat.event("sidecar_missing", json!({ "exe": sidecar_exe.display().to_string() }));
    }
    let voice = Arc::new(Voice::new(sidecar.clone(), audio.queue.clone()));
    let confirm = Arc::new(Confirm::new(voice.clone(), hud_handle.clone()));
    let desktop = desktop::Desktop::new();

    let rt = tokio::runtime::Runtime::new()?;
    let boot = {
        let (hud, lat) = (hud_handle.clone(), lat.clone());
        let audio_state = audio.state.clone();
        let native_rate = audio.native_rate;
        async move {
            hud.status(hud::State::Boot, "chargement de la transcription et des outils");
            let model_dir = root.join("models").join("parakeet");
            let cfg = config::get();
            // La transcription (quelques secondes) et les serveurs MCP se chargent en parallèle.
            let (stt, agent) = tokio::join!(
                tokio::task::spawn_blocking(move || stt::Stt::load(&model_dir)),
                Agent::build(&cfg, desktop.clone(), voice.clone(), confirm.clone(), hud.clone(), lat.clone(), None),
            );
            let stt = Arc::new(stt?.context("chargement de la transcription")?);
            let agent = Arc::new(agent.context("réglages du modèle")?);
            orchestrator::run(orchestrator::Deps { audio_state, native_rate, stt, agent, voice, confirm, desktop, hud, lat }).await
        }
    };
    let hud_for_errors = hud_handle.clone();
    rt.spawn(async move {
        if let Err(e) = boot.await {
            hud_for_errors.status(hud::State::Error, &format!("{e:#}"));
            // Sans modèle utilisable, la suite se règle dans les réglages.
            hud_for_errors.open_settings();
        }
    });

    hud::spawn_tray(app_tx);
    // Bloque le thread principal jusqu'à « Quitter ».
    hud::run(app_rx);

    lat.event("app_exit", json!({}));
    drop(rt);
    if let Some(sc) = sidecar {
        sc.shutdown();
    }
    Ok(())
}
