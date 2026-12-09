//! Entrées-sorties Windows d'AlbertBot :
//! - [`capture_dxgi`] : capture d'écran par duplication DXGI, par moniteur ;
//! - [`ptt`] : moniteur push-to-talk global par Raw Input ;
//! - [`timing`] : horloge QPC en nanosecondes.
//! Mesures et pièges d'origine : `spikes/crates/spike-io/REPORT.md`.

pub mod capture_dxgi;
pub mod ptt;
pub mod timing;
