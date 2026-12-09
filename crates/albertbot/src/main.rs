//! AlbertBot — boucle vocale MVP (Phase 1) :
//! PTT Raw Input -> STT parakeet (CPU) -> cerveau basalt (SSE streaming)
//! -> sidecar piper (voix FR) -> lecture cpal -> HUD gpui. Barge-in par PTT, Échap stop.
//! Journal de latence JSONL : logs/albertbot-latency.jsonl.
mod audio;
mod config;
mod desktop;
mod hud;
mod latency;
mod llm;
mod orchestrator;
mod sidecar;
mod stt;
mod tools;

use std::sync::Arc;

use anyhow::Context as _;

fn repo_root() -> anyhow::Result<std::path::PathBuf> {
    if let Ok(v) = std::env::var("ALBERTBOT_ROOT") {
        return Ok(std::path::PathBuf::from(v));
    }
    // exe : <root>/target/{debug,release}/albertbot.exe
    let exe = std::env::current_exe()?;
    let root = exe
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .context("racine du repo introuvable depuis le chemin de l'exécutable")?;
    Ok(root.to_path_buf())
}

fn main() -> anyhow::Result<()> {
    // Config : albertbot.toml à la racine du repo (ou ALBERTBOT_CONFIG).
    let cfg_path = match std::env::var("ALBERTBOT_CONFIG") {
        Ok(p) => std::path::PathBuf::from(p),
        Err(_) => repo_root().unwrap_or_default().join("albertbot.toml"),
    };
    config::init(Some(&cfg_path));
    if std::env::args().any(|a| a == "--print-config") {
        println!("{:?}", config::get());
        return Ok(());
    }
    // Awareness DPI per-monitor v2 AVANT toute fenêtre : sans ça, les coordonnées
    // physiques DXGI divergent des coordonnées logiques virtualisées (échelle 125 %).
    // Premier appel gagnant — si gpui pose la même valeur après, c'est un no-op.
    #[cfg(windows)]
    unsafe {
        windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        )
    }
    .ok();
    // ponytail: escape hatch de debug — capture unique sans UI (diagnostic DXGI/nudge).
    if std::env::args().any(|a| a == "--capture-test") {
        let d = desktop::Desktop::new();
        std::thread::sleep(std::time::Duration::from_millis(300)); // laisse le thread nudge s'installer
        match d.observe(desktop::ObserveScope::Fullscreen { output: None, region: None, max_width: 1280 }) {
            Ok(f) => {
                std::fs::write("../../target/capture_test.jpg", &f.jpeg).ok();
                println!(
                    "CAPTURE OK {}x{} jpeg={}o base64={}o frame={}",
                    f.meta.width, f.meta.height, f.jpeg.len(), f.base64.len(), f.meta.frame_id
                );
            }
            Err(e) => println!("CAPTURE ÉCHEC {e:#}"),
        }
        return Ok(());
    }
    println!("[albertbot] boucle vocale (Phase 2)");
    let root = repo_root().context("détermination de la racine")?;
    println!("[albertbot] racine projet : {}", root.display());

    let lat = Arc::new(latency::LatencyLog::new(
        root.join("logs").join("albertbot-latency.jsonl"),
    )?);
    lat.event("app_start", serde_json::json!({ "root": root.display().to_string() }));

    let corner =
        std::env::var("ALBERTBOT_HUD_CORNER")
            .unwrap_or_else(|_| config::get().hud_corner.clone());
    let no_affinity =
        std::env::var("ALBERTBOT_HUD_NO_AFFINITY").ok().as_deref() == Some("1");

    let (app_tx, app_rx) = std::sync::mpsc::channel::<hud::AppMsg>();

    // Audio : micro (pré-roll + capture) + sortie (file de lecture).
    let audio = audio::start()?;

    // Sidecar piper (binaire voisin dans le même dossier target).
    let sidecar_exe = std::env::current_exe()?.with_file_name("tts-sidecar.exe");
    let sidecar_for_shutdown =
        sidecar::spawn(&sidecar_exe, audio.queue.clone(), audio.device_rate);
    if sidecar_for_shutdown.is_none() {
        eprintln!(
            "[albertbot] sidecar piper introuvable ({}) — poursuite SANS voix",
            sidecar_exe.display()
        );
        lat.event(
            "sidecar_missing",
            serde_json::json!({ "exe": sidecar_exe.display().to_string() }),
        );
    }

    let deps = orchestrator::Deps {
        audio_state: audio.state.clone(),
        queue: audio.queue.clone(),
        native_rate: audio.native_rate,
        sidecar: sidecar_for_shutdown,
        app_tx: app_tx.clone(),
        lat: lat.clone(),
        stt_model_dir: root.join("models").join("parakeet"),
        history: Arc::new(std::sync::Mutex::new(Vec::new())),
        desktop: desktop::Desktop::new(),
    };

    // Runtime tokio : orchestrateur (le thread principal gardera la HUD gpui).
    let rt = tokio::runtime::Runtime::new()?;
    rt.spawn(async move {
        if let Err(e) = orchestrator::run(deps).await {
            eprintln!("[orchestrator] erreur fatale : {e:#}");
        }
    });

    // Tray (clic droit -> Quitter).
    hud::spawn_tray(app_tx);

    // HUD gpui : bloque le thread principal jusqu'à Quitter.
    hud::run(app_rx, corner, no_affinity);

    // Nettoyage.
    lat.event("app_exit", serde_json::json!({}));
    drop(rt); // stoppe l'orchestrateur
    println!("[albertbot] au revoir");
    Ok(())
}
