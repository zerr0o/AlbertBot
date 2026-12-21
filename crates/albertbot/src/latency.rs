//! Journal de latence JSONL (une ligne par événement, horodatage monotone + epoch).
use anyhow::Result;
use serde_json::{json, Map, Value};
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
        | "llm_request" | "llm_first_token" | "llm_first_clause" | "llm_reply" | "llm_end" | "llm_retry" | "llm_error"
        | "tool_start" | "tool_exec" | "repeat_guard" | "loop_stopped" | "forced_response" | "narration_killed" | "model_progress" | "tool_progress"
        | "voice_decision" | "listen_decision" | "fragment_decision" | "memory_decision" | "method_decision"
        | "turn_decision" | "tools_decision" | "vision_decision" | "hands_free" | "microphone" | "turn_done" | "subagent_start" | "subagent_end" | "subagent_tool"
        | "subagent_compact" | "subagent_recovery" => s,
        _ => "unknown",
    }
}

/// Raisons fixes des entrées `note`, liste fermée : aucun texte, chemin,
/// erreur ou identifiant variable ne peut y entrer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Note {
    AgendaRetry, AgendaRefreshed, InboxSave, ReminderScheduled, ReminderExists, MissionPending,
    NoticeShown, NoticeRefused, ChimeDeferred, WatchSave, HudHandle, HudPassive,
    HudStyle, HudSize, HudPlace, HudShow, HudShown, HudCovered,
    HudHwnd, TrayAdd, TrayBalloon, TrayRecreated, TrayMenu, TrayMenuItem,
    TrayModule, TrayClass, TrayWindow, OverlayBorder, Keyblock, ModelInstalled,
    ModelFailed, MissionLog, ProcessLog, TtsService, TtsFailed, SttNonSpeech,
    SttCredits,
}

impl Note {
    fn code(self) -> &'static str {
        match self {
            Note::AgendaRetry => "agenda_retry", Note::AgendaRefreshed => "agenda_refreshed", Note::InboxSave => "inbox_save",
            Note::ReminderScheduled => "reminder_scheduled", Note::ReminderExists => "reminder_exists", Note::MissionPending => "mission_pending",
            Note::NoticeShown => "notice_shown", Note::NoticeRefused => "notice_refused", Note::ChimeDeferred => "chime_deferred",
            Note::WatchSave => "watch_save", Note::HudHandle => "hud_handle", Note::HudPassive => "hud_passive",
            Note::HudStyle => "hud_style", Note::HudSize => "hud_size", Note::HudPlace => "hud_place",
            Note::HudShow => "hud_show_failed", Note::HudShown => "hud_shown", Note::HudCovered => "hud_not_visible",
            Note::HudHwnd => "hud_hwnd", Note::TrayAdd => "tray_add", Note::TrayBalloon => "tray_balloon",
            Note::TrayRecreated => "tray_recreated", Note::TrayMenu => "tray_menu", Note::TrayMenuItem => "tray_menu_item",
            Note::TrayModule => "tray_module", Note::TrayClass => "tray_class", Note::TrayWindow => "tray_window",
            Note::OverlayBorder => "overlay_border", Note::Keyblock => "keyblock_refused", Note::ModelInstalled => "model_installed",
            Note::ModelFailed => "model_failed", Note::MissionLog => "mission_log", Note::ProcessLog => "process_log",
            Note::TtsService => "tts_service", Note::TtsFailed => "tts_failed", Note::SttNonSpeech => "stt_non_speech",
            Note::SttCredits => "stt_credits",
        }
    }

    /// Rejets locaux de fond : jamais écrits un par un, pour ne pas dater la parole.
    fn quiet(self) -> bool {
        matches!(self, Note::SttNonSpeech | Note::SttCredits)
    }
}

/// Fenêtre fixe de regroupement des notes répétées, comptée depuis le démarrage.
const WINDOW_MS: i64 = 10 * 60 * 1000;

/// (t_rel_ms, epoch_ms) pris sous le verrou du fichier : l'ordre des lignes suit l'heure.
type Stamp = (i64, i64);

struct Writer {
    file: std::fs::File,
    window: i64,
    /// Une case par raison déjà vue dans la fenêtre : borné par la taille de `Note`.
    /// Le compte porte sur les occurrences non écrites une par une.
    notes: Vec<(Note, u32)>,
}

impl Writer {
    fn line(&mut self, (t_rel, epoch): Stamp, event: &str, fields: Map<String, Value>) {
        use std::io::Write;
        let mut line = Map::from_iter([
            ("event".to_owned(), json!(event)), ("t_rel_ms".to_owned(), json!(t_rel)), ("epoch_ms".to_owned(), json!(epoch)),
        ]);
        line.extend(fields);
        let _ = writeln!(self.file, "{}", Value::Object(line));
    }

    /// Écrit les comptes de la fenêtre écoulée, datés de sa fin (jamais de l'instant
    /// d'un rejet). `app_exit` vide les comptes résiduels.
    fn flush(&mut self, (t_rel, epoch): Stamp, exit: bool) {
        let window = t_rel / WINDOW_MS;
        if window == self.window && !exit { return; }
        let end = if exit { t_rel } else { (self.window + 1) * WINDOW_MS };
        for (note, count) in std::mem::take(&mut self.notes) {
            if count > 0 {
                let fields = Map::from_iter([("code".to_owned(), json!(note.code())), ("count".to_owned(), json!(count))]);
                self.line((end, epoch - (t_rel - end)), "note", fields);
            }
        }
        self.window = window;
    }

    fn event(&mut self, now: Stamp, name: &str, fields: Map<String, Value>) {
        self.flush(now, name == "app_exit");
        self.line(now, name, fields);
    }

    /// Première occurrence d'une alerte écrite tout de suite, répétitions comptées.
    fn note(&mut self, now: Stamp, note: Note) {
        self.flush(now, false);
        match self.notes.iter_mut().find(|(n, _)| *n == note) {
            Some((_, count)) => *count = count.saturating_add(1),
            None if note.quiet() => self.notes.push((note, 1)),
            None => {
                self.notes.push((note, 0));
                self.line(now, "note", Map::from_iter([("code".to_owned(), json!(note.code()))]));
            }
        }
    }
}

pub struct LatencyLog {
    diagnostics: Mutex<Vec<ModelError>>,
    file: Mutex<Writer>,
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
            file: Mutex::new(Writer { file, window: 0, notes: Vec::new() }),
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
        let mut writer = self.file.lock().expect("latency");
        crate::storage::check_erase_path(&self.path)?;
        let removed = crate::storage::remove_matching(self.path.parent().expect("dossier logs"), |name| {
            name == "model-errors.json" || crate::storage::is_temp_file(name, "model-errors")
        });
        entries.clear();
        writer.notes.clear();
        writer.file.set_len(0)?;
        writer.file.rewind()?;
        removed?;
        Ok(())
    }

    pub fn path(&self) -> std::path::PathBuf {
        self.path.clone()
    }

    /// Écrit un événement JSONL. Échec d'écriture = silencieux (le log ne doit jamais
    /// casser la boucle vocale).
    pub fn event(&self, name: &str, fields: Value) {
        let mut map = Map::new();
        if let Value::Object(extra) = fields {
            for (key, value) in extra {
                match key.as_str() {
                    "ms" | "queued_ms" | "callback_ms" | "clear_ms" | "iter" | "status" | "estimated_tokens" | "prompt_tokens" | "completion_tokens" | "tokens"
                    | "tool_count" | "minutes" | "edits" | "chars" if value.is_u64() => { map.insert(key, value); }
                    "first_run" | "whisper" | "cuda_kit" | "tap" | "speech" | "ptt" | "ok" | "silent" | "retry" if value.is_boolean() => { map.insert(key, value); }
                    "code" => { map.insert(key, json!(code(value.as_str().unwrap_or_default()))); }
                    _ => (),
                }
            }
        }
        if let Ok(mut writer) = self.file.lock() {
            let now = self.now();
            writer.event(now, event_name(name), map);
        }
    }

    pub fn note(&self, note: Note) {
        if let Ok(mut writer) = self.file.lock() {
            let now = self.now();
            writer.note(now, note);
        }
    }

    fn now(&self) -> Stamp {
        let epoch_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        ((self.t0.elapsed().as_secs_f64() * 1000.0).round() as i64, epoch_ms)
    }
}

static GLOBAL: std::sync::OnceLock<std::sync::Arc<LatencyLog>> = std::sync::OnceLock::new();

/// Désigne le journal du processus, pour `note!`.
pub fn set_global(log: std::sync::Arc<LatencyLog>) {
    let _ = GLOBAL.set(log);
}

pub fn note(note: Note) {
    if let Some(log) = GLOBAL.get() { log.note(note); }
}

/// `note!(HudHwnd)` : une raison fixe de `Note`, jamais de message libre.
#[macro_export]
macro_rules! note {
    ($reason:ident) => { $crate::latency::note($crate::latency::Note::$reason) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(path: &std::path::Path) -> Vec<Value> {
        std::fs::read_to_string(path).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn repeated_notes_are_counted_per_window_without_reject_times() {
        let dir = std::env::temp_dir().join(format!("albert-lat-notes-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        let at = |t: i64| (t, 1_000_000 + t);
        {
            let mut w = log.file.lock().unwrap();
            for t in [1_111, 2_222, 3_333] { w.note(at(t), Note::SttNonSpeech); }
            w.note(at(4_000), Note::TrayAdd);
            w.note(at(5_000), Note::TrayAdd);
            w.note(at(5_500), Note::TrayAdd);
            w.event(at(6_000), "turn_done", Map::new());
            w.note(at(WINDOW_MS + 7), Note::SttCredits);
            w.event(at(3 * WINDOW_MS + 9), "mic_reconnecting", Map::new());
            w.event(at(3 * WINDOW_MS + 9), "mic_reconnecting", Map::new());
            w.note(at(3 * WINDOW_MS + 10), Note::TrayAdd);
            w.note(at(3 * WINDOW_MS + 11), Note::SttNonSpeech);
            w.note(at(3 * WINDOW_MS + 12), Note::SttNonSpeech);
            w.event(at(3 * WINDOW_MS + 20), "app_exit", Map::new());
            w.event(at(3 * WINDOW_MS + 30), "app_exit", Map::new());
        }
        let got: Vec<_> = rows(&path).iter().map(|r| (
            r["event"].as_str().unwrap().to_owned(), r["code"].as_str().map(str::to_owned),
            r["count"].as_u64(), r["t_rel_ms"].as_i64().unwrap(), r["epoch_ms"].as_i64().unwrap() - 1_000_000,
        )).collect();
        let row = |e: &str, c: Option<&str>, n: Option<u64>, t: i64| (e.to_owned(), c.map(str::to_owned), n, t, t);
        assert_eq!(got, vec![
            row("note", Some("tray_add"), None, 4_000),
            row("turn_done", None, None, 6_000),
            row("note", Some("stt_non_speech"), Some(3), WINDOW_MS),
            row("note", Some("tray_add"), Some(2), WINDOW_MS),
            row("note", Some("stt_credits"), Some(1), 2 * WINDOW_MS),
            row("mic_reconnecting", None, None, 3 * WINDOW_MS + 9),
            row("mic_reconnecting", None, None, 3 * WINDOW_MS + 9),
            row("note", Some("tray_add"), None, 3 * WINDOW_MS + 10),
            row("note", Some("stt_non_speech"), Some(2), 3 * WINDOW_MS + 20),
            row("app_exit", None, None, 3 * WINDOW_MS + 20),
            row("app_exit", None, None, 3 * WINDOW_MS + 30),
        ]);
        drop(log);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn notes_carry_only_fixed_codes_and_erasure_purges_counts() {
        let dir = std::env::temp_dir().join(format!("albert-lat-note-priv-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        log.event("note", json!({"code":"stt_non_speech", "count":9, "text":"private-marker"}));
        log.note(Note::ModelFailed);
        log.note(Note::ModelFailed);
        log.note(Note::SttNonSpeech);
        let data = std::fs::read_to_string(&path).unwrap();
        assert!(!data.contains("private-marker"));
        let r = rows(&path);
        assert_eq!(r.len(), 2, "a reject is never written on its own");
        assert_eq!((r[0]["event"].as_str(), r[0]["code"].as_str(), r[0].get("count")), (Some("unknown"), Some("unknown"), None));
        assert_eq!((r[1]["event"].as_str(), r[1]["code"].as_str()), (Some("note"), Some("model_failed")));
        assert_eq!(r[1].as_object().unwrap().len(), 4);
        log.clear().unwrap();
        log.event("app_exit", json!({}));
        let r = rows(&path);
        assert_eq!(r.len(), 1, "erased counts must not reappear");
        assert_eq!(r[0]["event"], "app_exit");
        drop(log);
        std::fs::remove_dir_all(dir).unwrap();
    }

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
    fn model_pass_metrics_are_closed() {
        let dir = std::env::temp_dir().join(format!("albert-lat-reply-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("latency.jsonl");
        let log = LatencyLog::new(&path).unwrap();
        log.event("llm_reply", json!({"ms":12, "tool_count":2, "prompt_tokens":300, "completion_tokens":40, "text":"private-marker",
            "name":"private-marker", "args":{"path":"private-marker"}}));
        log.event("llm_reply", json!({"ms":5, "tool_count":0, "prompt_tokens":null, "completion_tokens":"private-marker"}));
        drop(log);
        let r = rows(&path);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("private-marker"));
        assert_eq!((r[0]["event"].as_str(), r[0]["ms"].as_u64(), r[0]["tool_count"].as_u64(), r[0]["prompt_tokens"].as_u64()),
            (Some("llm_reply"), Some(12), Some(2), Some(300)));
        assert_eq!(r[0]["completion_tokens"].as_u64(), Some(40));
        assert_eq!(r[0].as_object().unwrap().len(), 7);
        assert!(r[1].get("prompt_tokens").is_none() && r[1].get("completion_tokens").is_none() && r[1]["tool_count"] == 0);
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
