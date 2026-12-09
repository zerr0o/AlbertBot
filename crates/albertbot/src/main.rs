//! AlbertBot : point d'entrée. Charge la configuration, démarre l'audio, la
//! voix, la transcription et l'agent, puis affiche le HUD.
use albertbot::{agent::Agent, audio, config, confirm::Confirm, desktop, hud, latency, llm, orchestrator, sidecar, stt, tools, voice::Voice};
use anyhow::Context as _;
use serde_json::json;
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    let config_error = config::init();
    let cfg = config::get();
    if std::env::args().any(|a| a == "--print-config") {
        println!("{cfg:#?}");
        return Ok(());
    }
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

    let (app_tx, app_rx) = std::sync::mpsc::channel::<hud::AppMsg>();
    let hud_handle = hud::Handle::new(app_tx.clone());
    if let Some(e) = &config_error {
        eprintln!("[config] {e} : valeurs par défaut");
        lat.event("config_error", json!({ "err": e }));
    }

    let audio = audio::start()?;
    let sidecar_exe = std::env::current_exe()?.with_file_name("tts-sidecar.exe");
    let sidecar = sidecar::spawn(&sidecar_exe, audio.queue.clone(), audio.device_rate);
    if sidecar.is_none() {
        eprintln!("[albertbot] {} introuvable : pas de voix", sidecar_exe.display());
        lat.event("sidecar_missing", json!({}));
    }
    let voice = Arc::new(Voice::new(sidecar.clone(), audio.queue.clone()));
    let confirm = Arc::new(Confirm::new(voice.clone(), hud_handle.clone()));
    let desktop = desktop::Desktop::new();
    let llm = llm::Client::new(cfg).context("configuration du modèle")?;

    let rt = tokio::runtime::Runtime::new()?;
    let boot = {
        let (hud, lat, voice, confirm, desktop) =
            (hud_handle.clone(), lat.clone(), voice.clone(), confirm.clone(), desktop.clone());
        let audio_state = audio.state.clone();
        let native_rate = audio.native_rate;
        async move {
            hud.status(hud::State::Boot, "chargement de la transcription et des outils");
            let t = std::time::Instant::now();
            let model_dir = root.join("models").join("parakeet");
            // La transcription (quelques secondes) et les serveurs MCP se chargent en parallèle.
            let (stt, (registry, mcp_errors)) = tokio::join!(
                tokio::task::spawn_blocking(move || stt::Stt::load(&model_dir)),
                tools::Registry::new(cfg, desktop.clone()),
            );
            let stt = Arc::new(stt?.context("chargement de la transcription")?);
            for e in &mcp_errors {
                eprintln!("[outils] {e}");
                lat.event("mcp_error", json!({ "err": e }));
            }
            lat.event("boot", json!({ "ms": t.elapsed().as_millis(), "tools": registry.names() }));
            let agent = Arc::new(Agent::new(cfg, llm, registry, voice.clone(), confirm.clone(), hud.clone(), lat.clone()));
            orchestrator::run(orchestrator::Deps { audio_state, native_rate, stt, agent, voice, confirm, desktop, hud, lat }).await
        }
    };
    let hud_for_errors = hud_handle.clone();
    rt.spawn(async move {
        if let Err(e) = boot.await {
            eprintln!("[albertbot] erreur fatale : {e:#}");
            hud_for_errors.status(hud::State::Error, &format!("{e:#}"));
        }
    });

    hud::spawn_tray(app_tx);
    // Bloque le thread principal jusqu'à « Quitter ».
    hud::run(app_rx, cfg.hud.corner.clone(), false);

    lat.event("app_exit", json!({}));
    drop(rt);
    if let Some(sc) = sidecar {
        sc.shutdown();
    }
    Ok(())
}
