//! Journal de latence JSONL (une ligne par événement, horodatage monotone + epoch).
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(serde::Serialize, serde::Deserialize)]
struct ModelError {
    epoch_ms: i64,
    code: String,
    status: Option<u16>,
    estimated_tokens: u64,
    retry: bool,
}

pub struct LatencyLog {
    diagnostics: Mutex<Vec<ModelError>>,
    file: Mutex<std::fs::File>,
    path: std::path::PathBuf,
    t0: Instant,
}

impl LatencyLog {
    pub fn new(path: impl AsRef<std::path::Path>) -> Result<Self> {
        if let Some(p) = path.as_ref().parent() {
            std::fs::create_dir_all(p)?;
        }
        // Seuls les diagnostics normalisés survivent à la rotation du journal de
        // session. Aucun corps HTTP, texte, argument d’outil ou jeton d’accès.
        let path = path.as_ref().to_path_buf();
        let mut file = std::fs::File::create(&path)?;
        let diagnostics: Vec<ModelError> = std::fs::read(path.with_file_name("model-errors.json"))
            .ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        for entry in &diagnostics {
            use std::io::Write;
            let _ = writeln!(file, "{}", json!({"event":"llm_error_previous", "epoch_ms":entry.epoch_ms, "diagnostic":entry}));
        }
        Ok(Self {
            file: Mutex::new(file),
            diagnostics: Mutex::new(diagnostics),
            path,
            t0: Instant::now(),
        })
    }

    pub(crate) fn model_error(&self, cause: &crate::llm::Failure, estimated: u64, retry: bool) {
        let error = ModelError {
            epoch_ms: chrono::Utc::now().timestamp_millis(), code: cause.code.to_owned(),
            status: cause.status, estimated_tokens: estimated, retry,
        };
        self.event(if retry { "llm_retry" } else { "llm_error" }, json!(&error));
        if let Ok(mut entries) = self.diagnostics.lock() {
            entries.push(error);
            let excess = entries.len().saturating_sub(32);
            entries.drain(..excess);
            let _ = crate::storage::save(&self.path.with_file_name("model-errors.json"), &*entries);
        }
    }

    pub fn path(&self) -> std::path::PathBuf {
        self.path.clone()
    }

    /// Écrit un événement JSONL. Échec d'écriture = silencieux (le log ne doit jamais
    /// casser la boucle vocale).
    pub fn event(&self, name: &str, fields: Value) {
        let epoch_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let mut line = json!({
            "event": name,
            "t_rel_ms": (self.t0.elapsed().as_secs_f64() * 1000.0).round() as i64,
            "epoch_ms": epoch_ms,
        });
        if let (Value::Object(map), Value::Object(extra)) = (&mut line, fields) {
            for (k, v) in extra {
                map.insert(k, v);
            }
        }
        if let Ok(mut f) = self.file.lock() {
            use std::io::Write;
            let _ = writeln!(f, "{line}");
        }
    }
}

static GLOBAL: std::sync::OnceLock<std::sync::Arc<LatencyLog>> = std::sync::OnceLock::new();

/// Désigne le journal du processus, pour `note!`.
pub fn set_global(log: std::sync::Arc<LatencyLog>) {
    let _ = GLOBAL.set(log);
}

/// Écrit un message de diagnostic dans le journal (événement `note`).
/// L'application n'a pas de console : c'est le seul endroit où il reste visible.
pub fn note_str(text: String) {
    if let Some(log) = GLOBAL.get() {
        log.event("note", json!({ "text": text }));
    }
}

/// Comme `eprintln!`, mais vers le journal.
#[macro_export]
macro_rules! note {
    ($($arg:tt)*) => { $crate::latency::note_str(format!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bounded_diagnostics_survive_restart() {
        let dir = std::env::temp_dir().join(format!("albert-lat-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        let cause = crate::llm::Failure { code:"server_error", status:Some(503), retry:true, spoken:"indisponible" };
        for i in 0..34 { log.model_error(&cause, i, false); }
        log.event("stt_end", json!({"text":"contenu confidentiel"}));
        drop(log);
        drop(LatencyLog::new(&path).unwrap());
        let data = std::fs::read_to_string(path).unwrap();
        assert_eq!(data.lines().count(), 32);
        assert!(data.contains("llm_error_previous") && data.contains("503"));
        assert!(!data.contains("confidentiel"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
