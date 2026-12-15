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

/// Liste fermée : même un appelant qui fournit par erreur une requête,
/// une réponse, une clé ou une URL ne peut pas les écrire dans ces traces.
fn code(s: &str) -> &str {
    match s {
        "context_length_exceeded" | "max_output_tokens" | "content_filter" | "quota" | "rate_limit"
        | "auth" | "not_configured" | "timeout" | "network" | "server_error" | "stream_interrupted" | "incomplete"
        | "model_not_found" | "invalid_request" | "provider_error" | "missing_provider" | "model_init"
        | "stt_loaded" | "stt_slow" | "stt_init" | "stt_run"
        | "hf_request" | "hf_follow_up" | "hf_captured" | "hf_empty" | "hf_timeout" | "hf_audio_gap" | "hf_overflow"
        | "hf_hud" | "hf_guard" | "hf_output" | "hf_discard" | "hf_too_long" | "hf_rejected" | "hf_stt_error"
        | "hf_end" | "hf_unclear" | "hf_filtered" | "hf_cancel"
        | "mic_reconnecting" | "mic_restored" | "mic_unavailable" => s,
        _ => "unknown",
    }
}

fn event_name(s: &str) -> &str {
    match s {
        "app_start" | "app_ready" | "app_exit" | "agent_ready" | "agent_error" | "voice_error" | "mcp_error"
        | "stt_load" | "stt_error" | "reload_error" | "stt_end" | "inject" | "ptt_down" | "ptt_up" | "dictation_down"
        | "dictation" | "confirm_answer" | "barge_in" | "escape_stop" | "audio_stop" | "notification_interrompue" | "orch_stop"
        | "llm_request" | "llm_first_token" | "llm_first_clause" | "llm_end" | "llm_retry" | "llm_error"
        | "tool_start" | "tool_exec" | "repeat_guard" | "loop_stopped" | "forced_response" | "narration_killed"
        | "hands_free" | "microphone" | "turn_done" | "subagent_start" | "subagent_end" | "subagent_tool"
        | "subagent_compact" | "subagent_recovery" => s,
        _ => "note",
    }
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
        // Une seule session en écriture. Windows vérifie le partage avant la
        // troncature : Réessayer n’altère pas une instance encore en cours.
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let mut file = std::fs::File::options().write(true).create(true).truncate(true)
            .share_mode(FILE_SHARE_READ.0).open(&path)?;
        let mut diagnostics: Vec<ModelError> = std::fs::read(path.with_file_name("model-errors.json"))
            .ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let excess = diagnostics.len().saturating_sub(32);
        diagnostics.drain(..excess);
        for entry in &mut diagnostics {
            entry.code = code(&entry.code).to_owned();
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
            epoch_ms: chrono::Utc::now().timestamp_millis(), code: code(cause.code).to_owned(),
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

    /// Même ordre de verrous que model_error. Repositionner le curseur pour
    /// éviter un espace rempli de zéros au prochain événement de la session.
    pub(crate) fn clear(&self) -> Result<()> {
        use std::io::Seek;
        let mut entries = self.diagnostics.lock().expect("diagnostics");
        let mut file = self.file.lock().expect("latency");
        crate::storage::check_erase_path(&self.path)?;
        let removed = crate::storage::remove_matching(self.path.parent().expect("dossier logs"), |name| {
            name == "model-errors.json" || crate::storage::is_temp_file(name, "model-errors")
        });
        entries.clear();
        file.set_len(0)?;
        file.rewind()?;
        removed?;
        Ok(())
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
            "event": event_name(name),
            "t_rel_ms": (self.t0.elapsed().as_secs_f64() * 1000.0).round() as i64,
            "epoch_ms": epoch_ms,
        });
        if let (Value::Object(map), Value::Object(extra)) = (&mut line, fields) {
            for (key, value) in extra {
                match key.as_str() {
                    "ms" | "queued_ms" | "callback_ms" | "clear_ms" | "iter" | "status" | "estimated_tokens" | "prompt_tokens" | "tokens"
                    | "tool_count" | "minutes" | "edits" | "chars" if value.is_u64() => { map.insert(key, value); }
                    "first_run" | "whisper" | "cuda_kit" | "tap" | "speech" | "ptt" | "ok" | "silent" | "retry" if value.is_boolean() => { map.insert(key, value); }
                    "code" => { map.insert(key, json!(code(value.as_str().unwrap_or_default()))); }
                    _ => (),
                }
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

/// Ne jamais sérialiser le message libre, même en mode historique.
pub fn note_str(_text: std::fmt::Arguments<'_>) {
    if let Some(log) = GLOBAL.get() { log.event("note", json!({})); }
}

#[macro_export]
macro_rules! note {
    ($($arg:tt)*) => { $crate::latency::note_str(format_args!($($arg)*)) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_audio_metrics_never_claim_external_measurements() {
        let dir = std::env::temp_dir().join(format!("albert-lat-voice-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        log.event("turn_done", json!({"ptt":true, "queued_ms":0, "callback_ms":12, "audible_ms":15}));
        log.event("turn_done", json!({"ptt":false, "queued_ms":"private-marker", "callback_ms":null}));
        log.event("escape_stop", json!({"clear_ms":3, "stop_ms":5}));
        log.event("barge_in", json!({"clear_ms":null}));
        log.event("hands_free", json!({"code":"hf_audio_gap", "ms":480, "text":"private-marker"}));
        log.event("hands_free", json!({"code":"private-marker"}));
        drop(log);
        let text = std::fs::read_to_string(path).unwrap();
        assert!(!text.contains("private-marker") && !text.contains("audible_ms") && !text.contains("stop_ms"));
        let rows: Vec<Value> = text.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(rows[0]["ptt"], true);
        assert_eq!(rows[0]["queued_ms"], 0);
        assert_eq!(rows[0]["callback_ms"], 12);
        assert!(rows[1].get("queued_ms").is_none() && rows[1].get("callback_ms").is_none());
        assert_eq!(rows[2]["clear_ms"], 3);
        assert!(rows[3].get("clear_ms").is_none());
        assert_eq!(rows[4]["event"], "hands_free");
        assert_eq!(rows[4]["code"], "hf_audio_gap");
        assert_eq!(rows[4]["ms"], 480);
        assert_eq!(rows[5]["code"], "unknown");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn personal_marker_is_absent_before_restart_and_after_erasure() {
        let stamp = chrono::Utc::now().timestamp_micros();
        let dir = std::env::temp_dir().join(format!("albert-lat-private-{}-{stamp}", std::process::id()));
        let marker = format!("essai-prive-unique-{stamp}");
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        for name in ["stt_end", "dictation", "tool_exec", "llm_end", "subagent_start", "note", &marker] {
            log.event(name, json!({"text":marker, "args":{"details":marker}, "err":marker, "result":marker,
                "code":marker, "task":marker, "ms":33, "ok":true, "status":marker, "event":marker, "name":marker}));
        }
        let data = std::fs::read_to_string(&path).unwrap();
        assert!(!data.contains(&marker));
        for line in data.lines() {
            let v: Value = serde_json::from_str(line).unwrap();
            assert_eq!(v["ms"], 33);
            assert_eq!(v["ok"], true);
            assert!(v.get("args").is_none() && v.get("status").is_none());
        }
        let cause = crate::llm::Failure { code:"server_error", status:Some(503), retry:true, spoken:"indisponible" };
        log.model_error(&cause, 10, true);
        assert!(dir.join("model-errors.json").exists());
        log.clear().unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert!(!dir.join("model-errors.json").exists());
        log.event("turn_done", json!({"ms":40}));
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&after).unwrap()["event"], "turn_done");
        drop(log);
        drop(LatencyLog::new(&path).unwrap());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn blocked_diagnostics_do_not_prevent_clearing_session_metrics() {
        let dir = std::env::temp_dir().join(format!("albert-lat-partial-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        log.event("turn_done", json!({"ms":40}));
        let foreign = dir.join("model-errors.json");
        std::fs::create_dir(&foreign).unwrap();
        std::fs::write(foreign.join("notes.txt"), b"kept").unwrap();
        assert!(log.clear().is_err());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
        assert!(foreign.join("notes.txt").is_file());
        drop(log);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn retry_cannot_truncate_an_active_session() {
        let dir = std::env::temp_dir().join(format!("albert-lat-retry-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let active = LatencyLog::new(&path).unwrap();
        active.event("app_start", json!({}));
        let initial = std::fs::read(&path).unwrap();
        let blocked = (0..3).all(|_| LatencyLog::new(&path).is_err());
        active.event("turn_done", json!({"ms": 2}));
        let bytes = std::fs::read(&path).unwrap();
        drop(active);
        drop(LatencyLog::new(&path).unwrap());
        let rotated = std::fs::metadata(&path).unwrap().len();
        std::fs::remove_dir_all(dir).unwrap();
        assert!(bytes.starts_with(&initial) && !bytes.contains(&0), "second launch corrupted the open log");
        assert!(blocked, "multiple sessions writing the same file");
        let rows: Vec<Value> = String::from_utf8(bytes).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["event"], "turn_done");
        assert_eq!(rotated, 0, "retry must work after close");
    }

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
