//! spike-io — AlbertBot Phase 0 : spikes I/O (capture ecran, PTT Raw Input).
//!
//! Modules reutilisables pour la phase 1 :
//! - [`capture_dxgi`] : duplication DXGI par moniteur (capture a la demande,
//!   pixels BGRA en RAM), obligatoire pour les fenetres NOREDIRECTIONBITMAP.
//! - [`capture_gdi`] : BitBlt/PrintWindow a la demande (rapide, mais aveugle
//!   sur les fenetres sans redirection bitmap).
//! - [`ptt`] : moniteur PTT Raw Input (RIDEV_INPUTSINK) configurable.
//! - [`timing`] : horloge QPC en nanosecondes entiers.
//!
//! Benchmarks : `cargo run --release --bin bench-capture`, `--bin bench-ptt`.

pub mod capture_dxgi;
pub mod capture_gdi;
pub mod ptt;
pub mod timing;

pub use timing::Timer;
