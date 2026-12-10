//! AlbertBot : point d'entrée. Charge les réglages, démarre l'audio, la voix,
//! la transcription et l'agent, puis affiche le HUD.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use albertbot::{agent::Agent, audio, config, confirm::Confirm, desktop, hud, latency, orchestrator, stt, voice::Voice};
use anyhow::Context as _;
use serde_json::json;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let first_run = !config::path().exists();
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
    latency::set_global(lat.clone());
    lat.event("app_start", json!({ "root": root.display().to_string() }));
    if let (Some(e), false) = (&config_error, first_run) {
        lat.event("config_error", json!({ "err": e }));
    }

    let (app_tx, app_rx) = std::sync::mpsc::channel::<hud::AppMsg>();
    let hud_handle = hud::Handle::new(app_tx.clone());
    let audio = audio::start()?;
    let rt = tokio::runtime::Runtime::new()?;
    let voice = Arc::new(Voice::new(audio.queue.clone(), audio.device_rate, rt.handle().clone()));
    if let Some(e) = voice.configure(&config::get().voice) {
        lat.event("voice_error", json!({ "err": e }));
    }
    let confirm = Arc::new(Confirm::new(voice.clone(), hud_handle.clone()));
    albertbot::subagents::init(lat.clone(), confirm.clone());
    let desktop = desktop::Desktop::new();
    albertbot::keyblock::spawn();

    let boot = {
        let (hud, lat, voice) = (hud_handle.clone(), lat.clone(), voice.clone());
        let audio_state = audio.state.clone();
        let native_rate = audio.native_rate;
        async move {
            hud.status(hud::State::Boot, "chargement de la transcription et des outils");
            let cfg = config::get();
            // La transcription (quelques secondes) et les serveurs MCP se chargent en parallèle.
            let (stt, agent) = tokio::join!(
                tokio::task::spawn_blocking(stt::warm),
                Agent::build(&cfg, desktop.clone(), voice.clone(), confirm.clone(), hud.clone(), lat.clone(), None),
            );
            let agent = Arc::new(agent.context("réglages du modèle")?);
            // Premier lancement, ou transcription pas encore installée : la
            // fenêtre de réglages s'ouvre sur l'installation.
            if first_run || !matches!(stt, Ok(Ok(()))) {
                hud.open_settings();
            }
            orchestrator::run(orchestrator::Deps { audio_state, native_rate, agent, voice, confirm, desktop, hud, lat }).await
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
    Ok(())
}
