//! Journal de latence JSONL (une ligne par événement, horodatage monotone + epoch).
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub struct LatencyLog {
    file: Mutex<std::fs::File>,
    path: std::path::PathBuf,
    t0: Instant,
}

impl LatencyLog {
    pub fn new(path: impl AsRef<std::path::Path>) -> Result<Self> {
        if let Some(p) = path.as_ref().parent() {
            std::fs::create_dir_all(p)?;
        }
        Ok(Self {
            file: Mutex::new(std::fs::File::create(&path)?),
            path: path.as_ref().to_path_buf(),
            t0: Instant::now(),
        })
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
