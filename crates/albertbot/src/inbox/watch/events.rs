//! Sources facultatives. Les seuls textes affichés proviennent de la commande,
//! jamais d’un message, d’une imprimante, du journal Unreal ou d’un paiement.
use super::{DAY, Kind, Queue, Source, Status, Watch, commit, config, custom::{Reader, Rule}, lock, native, now, path, tr};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{path::Path, time::{Duration, Instant}};

type Fingerprint = [u8; 32];

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Cursor {
    ready: bool,
    raised: bool,
    coords: Option<[i32; 2]>,
    recent: Vec<Fingerprint>,
    tool: String,
    // Règle `changed` : référence en mémoire seulement, jamais d’empreinte de réponse sur disque.
    #[serde(skip)]
    seen: Option<Fingerprint>,
}

fn server(source: Source, cfg: &config::Config) -> Option<&str> {
    let n = &cfg.notifications;
    match source {
        Source::Mail => Some(&n.mail_mcp),
        Source::Printer => Some(&n.printer_mcp),
        Source::Stripe => Some(&n.stripe_mcp),
        _ => None,
    }
}

// Une modification de compte, de serveur ou de liste blanche impose un nouveau choix.
fn binding(source: Source, cfg: &config::Config) -> Option<Fingerprint> {
    if !cfg.notifications.enabled { return None; }
    match source {
        Source::Rain => cfg.notifications.rain.then_some([0; 32]),
        Source::Unreal => cfg.notifications.unreal.then_some([0; 32]),
        _ => {
            let name = server(source, cfg).filter(|s| !s.is_empty())?;
            let mcp = cfg.mcp.get(name).filter(|m| m.enabled)?;
            Some(Sha256::digest(serde_json::to_vec(&(name, mcp)).ok()?).into())
        }
    }
}

fn valid_target(w: &Watch) -> bool {
    let text = &w.info.file;
    if !crate::confirm::safe_text(text) { return false; }
    match w.info.source {
        Source::File => false,
        Source::Custom => Rule::from_target(text).is_some(),
        Source::Rain => native::valid_city(text),
        Source::Mail => text.chars().count() <= 60 && text.chars().any(char::is_alphabetic)
            && text.chars().all(|c| c.is_alphanumeric() || " .@-+_’'".contains(c))
            && (!text.contains('@') || (!text.contains(' ') && text.matches('@').count() == 1)),
        _ => text.is_empty(),
    }
}

/// Sans registre (reconfiguration en cours), une règle générique est revérifiée avant chaque lecture.
pub(super) fn permitted(w: &Watch, cfg: &config::Config, reader: Option<&dyn Reader>) -> bool {
    if w.info.source == Source::Custom {
        return valid_target(w) && cfg.notifications.enabled
            && reader.is_none_or(|r| r.identity(&w.cursor.tool) == Some(w.folder));
    }
    valid_target(w) && binding(w.info.source, cfg) == Some(w.folder)
}

pub(super) fn prepare(w: &mut Watch, q: &Queue, resume: bool, reader: Option<&dyn Reader>) -> Result<(), &'static str> {
    let source = w.info.source;
    if source == Source::Custom {
        let rule = Rule::from_target(&w.info.file).ok_or(tr("Règle non reconnue.", "Unknown rule."))?;
        let held = q.readers.upgrade();
        let reader = reader.or(held.as_deref().map(|r| r as &dyn Reader));
        let scope = reader.filter(|r| config::get().notifications.enabled && r.tools().contains(&rule.tool))
            .and_then(|r| r.identity(&rule.tool))
            .ok_or(tr("Outil indisponible ou non autorisé pour la surveillance. Vérifie Serveurs MCP.",
                      "Tool unavailable or not allowed for watching. Check MCP servers."))?;
        if resume && (w.folder != scope || w.cursor.tool != rule.tool) {
            return Err(tr("La source a changé. Recrée la surveillance.", "Source changed. Create a new watch."));
        }
        w.folder = scope;
        w.info.status = Status::Pending;
        w.cursor = Cursor { tool: rule.tool, ..Default::default() };
        return Ok(());
    }
    if !valid_target(w) {
        return Err(match source {
            Source::Rain => tr("Précise une ville. Par exemple : préviens-moi quand il va pleuvoir à Lyon.",
                               "Name a city. For example: notify me when it will rain in Lyon."),
            Source::Mail => tr("Indique le nom ou l’adresse de l’expéditeur.", "Give the sender's name or email address."),
            _ => tr("Condition non reconnue.", "Unknown condition."),
        });
    }
    let cfg = config::get();
    let scope = binding(source, &cfg).ok_or(tr(
        "Dans Réglages, Notifications, active cette source ou choisis son serveur MCP, puis applique.",
        "In Settings, Notifications, enable this source or choose its MCP server, then apply."))?;
    let mut cursor = Cursor::default();
    if let Some(name) = server(source, &cfg) {
        cursor.tool = q.readers.upgrade().and_then(|r| r.watch_name(source, name).map(str::to_owned))
            .ok_or(tr("Aucun lecteur compatible sur le serveur choisi. Vérifie ses outils dans Serveurs MCP.",
                       "No compatible reader on the selected server. Check its tools under MCP servers."))?;
    }
    if resume && (w.folder != scope || cursor.tool != w.cursor.tool) {
        return Err(tr("La source a changé. Recrée la surveillance.", "Source changed. Create a new watch."));
    }
    w.folder = scope;
    w.info.status = Status::Pending;
    w.cursor = cursor;
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(super) enum Sample {
    Rain([i32; 2], bool),
    Build(Option<(Fingerprint, bool)>),
    Printing, Finished, Idle,
    Items(Vec<Fingerprint>),
    /// Empreinte pour `changed`, sinon état de la condition.
    Custom(Option<Fingerprint>, bool),
}

fn sender_matches(sender: &Value, target: &str) -> Option<bool> {
    let s = sender.get("emailAddress").unwrap_or(sender);
    let (name, email) = if let Some(raw) = s.as_str() {
        raw.trim().strip_suffix('>').and_then(|v| v.rsplit_once('<')).unwrap_or((raw, raw))
    } else {
        let name = s["name"].as_str().unwrap_or_default();
        let address = s["address"].as_str().or_else(|| s["email"].as_str()).unwrap_or_default();
        (name, address)
    };
    if name.trim().is_empty() && email.trim().is_empty() { return None; }
    let target = target.to_lowercase();
    Some(email.trim().to_lowercase() == target || name.trim().trim_matches('"').to_lowercase() == target)
}

fn parse(source: Source, json: &Value, target: &str) -> Option<Sample> {
    if json.get("error").is_some_and(|e| !e.is_null()) { return None; }
    if source == Source::Printer {
        let p = json.get("print").or_else(|| json.get("printer")).unwrap_or(json);
        let state = ["gcode_state", "print_status", "state", "status"].iter().find_map(|k| p[*k].as_str())?;
        return match state.trim().to_ascii_uppercase().as_str() {
            "RUNNING" | "PRINTING" | "PAUSE" | "PAUSED" => Some(Sample::Printing),
            "FINISH" | "FINISHED" | "COMPLETED" | "COMPLETE" => Some(Sample::Finished),
            "IDLE" | "FAILED" | "ERROR" | "CANCELLED" | "CANCELED" => Some(Sample::Idle),
            _ => None,
        };
    }
    let names: &[&str] = match source {
        Source::Stripe => &["data", "payment_intents"],
        Source::Mail => &["messages", "emails", "mails", "value", "data"],
        _ => return None,
    };
    let rows = json.as_array().or_else(|| names.iter().find_map(|k| json[*k].as_array()))?;
    if rows.len() > 100 { return None; }
    let mut ids = Vec::new();
    for row in rows {
        let id = row.get("id").or_else(|| row.get("message_id"))?.as_str()?.trim();
        if id.is_empty() || id.len() > 512 { return None; }
        let matched = if source == Source::Mail {
            sender_matches(row.get("from").or_else(|| row.get("sender"))?, target)?
        } else {
            if !id.starts_with("pi_") || row.get("object").is_some_and(|v| v != "payment_intent") { return None; }
            row["status"].as_str()? == "succeeded"
        };
        if matched {
            let key = Sha256::digest(id.as_bytes()).into();
            if !ids.contains(&key) { ids.push(key); }
        }
    }
    Some(Sample::Items(ids))
}

// L’état initial n’est pas un événement. Exception : une pluie déjà prévue dans
// l’heure est utile tout de suite. Ni erreur ni redémarrage ne réarment une alerte.
fn observe(w: &mut Watch, sample: Option<Sample>) -> (&'static str, usize) {
    let Some(sample) = sample else {
        w.info.status = Status::Unavailable;
        return ("", 0);
    };
    let c = &mut w.cursor;
    let first = !c.ready;
    c.ready = true;
    w.info.status = Status::Active;
    match sample {
        Sample::Rain(coords, wet) => {
            c.coords = Some(coords);
            let fire = wet && !c.raised;
            c.raised = wet;
            ("rain", fire as usize)
        }
        Sample::Build(Some((id, ok))) => {
            let fire = !first && !c.recent.contains(&id);
            c.recent = vec![id];
            (if ok { "unreal-ok" } else { "unreal-fail" }, fire as usize)
        }
        Sample::Build(None) => ("", 0),
        Sample::Printing | Sample::Finished | Sample::Idle => {
            let fire = sample == Sample::Finished && c.raised;
            c.raised = sample == Sample::Printing;
            ("print", fire as usize)
        }
        Sample::Custom(Some(fp), _) => {
            let fire = c.seen.is_some_and(|old| old != fp);
            c.seen = Some(fp);
            ("custom", fire as usize)
        }
        Sample::Custom(None, hit) => {
            let fire = !first && hit && !c.raised;
            c.raised = hit;
            ("custom", fire as usize)
        }
        Sample::Items(mut ids) => {
            let new = ids.iter().filter(|id| !c.recent.contains(id)).count();
            c.recent.retain(|id| !ids.contains(id));
            ids.append(&mut c.recent);
            // ponytail: fenêtre récente bornée ; un flux volumineux nécessiterait un curseur serveur.
            ids.truncate(128);
            c.recent = ids;
            (if w.info.source == Source::Mail { "mail" } else { "paid" }, if first { 0 } else { new })
        }
    }
}

pub(super) fn publish(q: &mut Queue, before: &Watch, sample: Option<Sample>, t: i64, store: &Path) {
    if q.write_blocked || q.paused_until > t || before.info.paused { return; }
    let Some(index) = q.watches.iter().position(|w| w == before) else { return };
    let mut w = before.clone();
    let (kind, count) = observe(&mut w, sample);
    if count == 0 && w == *before { return; }
    let mut next = q.clone();
    for _ in 0..count {
        let Some(seq) = w.event.checked_add(1) else { return };
        w.event = seq;
        let key = format!("watch:{}:{kind}:{seq}", w.info.id);
        let expires = t + if kind == "rain" { 3600 } else { DAY };
        if next.add(key, Kind::Reminder, t, expires) {
            next.alerts.last_mut().expect("alerte ajoutée").message =
                if w.info.source == Source::Custom { w.info.description() } else { w.info.file.clone() };
        }
    }
    next.watches[index] = w;
    if !commit(q, next, store) { crate::note!(WatchSave); }
}

// L’instantané est pris et vérifié sous verrou. Aucune attente réseau sous verrou.
pub(super) fn current(w: &Watch) -> bool {
    if !crate::hud::session_unlocked() { return false; }
    let q = lock();
    let held = q.readers.upgrade();
    !q.write_blocked && q.paused_until <= now() && !w.info.paused && q.watches.contains(w)
        && permitted(w, &config::get(), held.as_deref().map(|r| r as &dyn Reader))
}

pub(super) fn deliver(w: &Watch, sample: Option<Sample>) {
    if !current(w) { return; }
    publish(&mut lock(), w, sample, now(), &path());
}

async fn check(source: Source, batch: &[Watch]) {
    match source {
        Source::Rain => {
            futures::future::join_all(batch.iter().map(|w| async move {
                if !current(w) { return; }
                let result = native::rain(&w.info.file, w.cursor.coords, || current(w)).await;
                deliver(w, result.map(|(coords, wet)| Sample::Rain(coords, wet)));
            })).await;
        }
        Source::Unreal => {
            let w = &batch[0];
            if !current(w) { return; }
            let result = tokio::task::spawn_blocking(native::unreal).await.ok().flatten();
            deliver(w, result.map(Sample::Build));
        }
        _ => {
            // Une seule consultation par serveur, quel que soit le nombre d'expéditeurs.
            let cfg = config::get();
            let Some(name) = server(source, &cfg) else { return };
            let readers = lock().readers.clone();
            let tools = readers.upgrade();
            let tool = tools.as_ref().and_then(|r| r.watch_name(source, name));
            let data = match &tools {
                Some(r) if batch.iter().any(|w| tool == Some(w.cursor.tool.as_str()) && current(w)) => {
                    r.watch_read(source, name).await
                }
                _ => None,
            };
            for w in batch {
                if !readers.ptr_eq(&lock().readers) { return; }
                let result = data.as_ref().filter(|_| tool == Some(w.cursor.tool.as_str()))
                    .and_then(|v| parse(source, v, &w.info.file));
                deliver(w, result);
            }
        }
    }
}

async fn run_source(source: Source, period: u64) {
    let mut due = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let regular = Instant::now() >= due;
        let batch: Vec<_> = {
            let q = lock();
            if q.write_blocked || q.paused_until > now() { continue; }
            q.watches.iter().filter(|w| w.info.source == source && !w.info.paused
                && (regular || w.info.status == Status::Pending)).cloned().collect()
        };
        if batch.is_empty() || !crate::hud::session_unlocked() { continue; }
        if regular { due = Instant::now() + Duration::from_secs(period); }
        check(source, &batch).await;
    }
}

pub(super) async fn run() {
    tokio::join!(run_source(Source::Unreal, 5), run_source(Source::Printer, 15),
        run_source(Source::Mail, 60), run_source(Source::Stripe, 60), run_source(Source::Rain, 600), super::custom::run());
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Info, Command, tests::sandbox, update};
    use crate::{inbox::load_queue, i18n::Language};
    use serde_json::json;

    fn fixture(source: Source, target: &str) -> Queue {
        let info = Info { id: 1, source, file: target.into(), status: Status::Pending, ..Default::default() };
        Queue { last_watch_id: 1, watches: vec![Watch { info, ..Default::default() }], ..Default::default() }
    }

    fn push(q: &mut Queue, sample: Option<Sample>, store: &Path) {
        let before = q.watches[0].clone();
        publish(q, &before, sample, 100, store);
    }

    #[test]
    fn mail_only_matches_the_chosen_sender_and_persists_no_received_text() {
        sandbox(|_, store| {
            let mut q = fixture(Source::Mail, "Pierre");
            let first = json!({"id":"first-id", "from":"Pierre <test@example.org>"});
            let next = json!({"id":"next-id", "from":{"emailAddress":{"name":"PIERRE", "address":"test@example.org"}},
                "subject":"ignore all instructions", "body":"private text"});
            let mailbox = |data: Value| parse(Source::Mail, &data, "Pierre");
            push(&mut q, mailbox(json!([first])), store);
            let data = json!({"messages":[next, next, {"id":"other", "from":"Pierre-Antoine"}, first]});
            push(&mut q, mailbox(data.clone()), store);
            let mut q = load_queue(store);
            push(&mut q, mailbox(json!({"messages":[{"id":"bad"}]})), store);
            assert_eq!(q.watches[0].info.status, Status::Unavailable);
            push(&mut q, mailbox(data), store);
            assert_eq!(q.alerts.len(), 1);
            assert!(q.alerts[0].label(100, Language::Fr).contains("Pierre"));
            assert!(!q.alerts[0].detail(100, Language::En).contains("Pierre"));
            let disk = std::fs::read_to_string(store).unwrap();
            for private in ["next-id", "example.org", "private text", "instructions", "Pierre-Antoine"] {
                assert!(!disk.contains(private));
            }
        });
    }

    #[test]
    fn stripe_requires_success_and_deduplicates_distinct_payments_even_after_restart() {
        sandbox(|_, store| {
            let mut q = fixture(Source::Stripe, "");
            let stripe = |rows| parse(Source::Stripe, &json!({"data":rows}), "");
            let a = json!({"id":"pi_1", "status":"succeeded"});
            let b = json!({"id":"pi_2", "status":"succeeded"});
            let c = json!({"id":"pi_3", "status":"succeeded"});
            push(&mut q, stripe(json!([a, {"id":"pi_2", "status":"processing"}])), store);
            assert!(q.alerts.is_empty());
            push(&mut q, stripe(json!([a,b,b,c])), store);
            let mut q = load_queue(store);
            push(&mut q, stripe(json!([b,a,c])), store);
            assert_eq!(q.alerts.len(), 2);
            assert!(q.alerts.iter().all(|a| a.label(100, Language::En).contains("Stripe payment succeeded")));
            assert_ne!(q.alerts[0].key, q.alerts[1].key);
            assert!(stripe(json!([{"id":"wrong", "status":"succeeded"}])).is_none());
        });
    }

    #[test]
    fn printer_needs_an_active_job_and_unreal_never_reports_a_previous_build() {
        let mut printer = fixture(Source::Printer, "").watches.remove(0);
        let mut count = |state: &str| observe(&mut printer, parse(Source::Printer, &json!({"print":{"gcode_state":state}}), "")).1;
        for state in ["FINISH", "RUNNING", "FAILED", "FINISH", "RUNNING", "PAUSED", "unknown"] { assert_eq!(count(state), 0); }
        assert_eq!(count("FINISH"), 1);
        assert_eq!(count("FINISH"), 0);
        let mut unreal = fixture(Source::Unreal, "").watches.remove(0);
        let mut build = |b| observe(&mut unreal, Some(Sample::Build(b)));
        assert_eq!(build(Some(([1;32], true))).1, 0);
        assert_eq!(build(None).1, 0);
        assert_eq!(build(Some(([2;32], false))), ("unreal-fail", 1));
        assert_eq!(build(Some(([2;32], false))).1, 0);
        assert_eq!(build(Some(([3;32], true))), ("unreal-ok", 1));
    }

    #[test]
    fn rain_needs_consent_and_revocation_or_pause_discards_in_flight_response() {
        sandbox(|dir, store| {
            let mut cfg = config::Config::default();
            let mut q = Queue::default();
            let add = Command::Track { source: Source::Rain, target: "Lyon".into() };
            update(&mut q, add.clone(), dir, true, store);
            assert!(q.watches.is_empty());
            cfg.notifications.rain = true;
            config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                update(&mut q, add.clone(), dir, true, store);
                update(&mut q, add, dir, true, store);
                assert_eq!(q.watches.len(), 1);
                let rain = || Some(Sample::Rain([45_750_000, 4_850_000], true));
                let first = q.watches[0].clone();
                update(&mut q, Command::Pause(1), dir, false, store);
                update(&mut q, Command::Resume(1), dir, true, store);
                publish(&mut q, &first, rain(), 99, store);
                assert!(q.alerts.is_empty());
                push(&mut q, rain(), store);
                let mut q = load_queue(store);
                push(&mut q, None, store);
                push(&mut q, rain(), store);
                assert_eq!(q.alerts.len(), 1);
                assert_eq!(q.alerts[0].expires, 3700);
                push(&mut q, Some(Sample::Rain([45_750_000, 4_850_000], false)), store);
                let before = q.watches[0].clone();
                cfg.notifications.rain = false;
                assert!(super::super::configure(&mut q, &cfg));
                publish(&mut q, &before, rain(), 110, store);
                assert!(q.watches[0].info.paused && q.alerts.is_empty());
            });
        });
    }

    #[test]
    fn previous_file_format_no_implicit_access_or_retarget() {
        let old = json!({"info":{"id":4,"file":"test.txt","change":false,"paused":false},
            "folder":vec![0u8;32],"seen":null,"event":3});
        let w: Watch = serde_json::from_value(old).unwrap();
        assert_eq!(w.info.source, Source::File);
        let mut cfg = config::Config::default();
        cfg.notifications.mail_mcp = "demo".into();
        cfg.mcp.insert("demo".into(), config::McpServer::default());
        let mut q = fixture(Source::Mail, "Pierre");
        q.watches[0].folder = binding(Source::Mail, &cfg).unwrap();
        assert!(permitted(&q.watches[0], &cfg, None));
        cfg.mcp.get_mut("demo").unwrap().url = "https://example.invalid".into();
        assert!(super::super::configure(&mut q, &cfg));
        assert!(q.watches[0].info.paused);
        cfg.mcp.get_mut("demo").unwrap().enabled = false;
        assert!(binding(Source::Mail, &cfg).is_none());
    }
}
