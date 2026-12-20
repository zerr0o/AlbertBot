//! AlbertBot : assistant vocal de bureau. Boucle push-to-talk, transcription,
//! modèle en streaming, synthèse vocale, outils (ordinateur, fichiers, shell, MCP).
pub mod access;
pub mod agent;
mod agenda_watch;
pub mod audio;
pub mod claude;
pub mod codex;
pub mod config;
pub mod confirm;
mod conversation;
mod cuda;
mod decision;
pub mod desktop;
pub mod hud;
pub mod i18n;
mod inbox;
mod journal;
pub mod keyblock;
pub mod keys;
pub mod latency;
pub mod llm;
mod mission_report;
pub mod models;
pub mod orchestrator;
pub mod rawinput;
pub mod secrets;
pub mod settings;
pub mod skills;
pub mod speech;
mod storage;
pub mod stt;
pub mod subagents;
pub mod sysaudio;
pub mod theme;
pub mod tools;
pub mod tts;
pub mod voice;

/// Drapeau de création `CREATE_NO_WINDOW` : AlbertBot n'a pas de console, donc
/// sans lui chaque processus enfant en console ouvrirait sa propre fenêtre.
pub const NO_WINDOW: u32 = 0x0800_0000;

/// Runtime tokio du processus : agent, sous-agents, réglages, téléchargements.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().expect("runtime tokio"))
}
