//! AlbertBot : assistant vocal de bureau. Boucle push-to-talk, transcription,
//! modèle en streaming, synthèse vocale, outils (ordinateur, fichiers, shell, MCP).
pub mod access;
pub mod agent;
pub mod audio;
pub mod config;
pub mod confirm;
pub mod desktop;
pub mod hud;
pub mod keys;
pub mod latency;
pub mod llm;
pub mod orchestrator;
pub mod secrets;
pub mod settings;
pub mod sidecar;
pub mod speech;
pub mod stt;
pub mod theme;
pub mod tools;
pub mod voice;
