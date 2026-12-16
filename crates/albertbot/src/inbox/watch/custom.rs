//! Règle MCP générique choisie par l’utilisateur. Seuls l’outil, la condition et
//! la fréquence sont conservés ; jamais la réponse lue, ni un argument d’appel.
use super::{Command, Source, Status, Watch, commit, config, events, forget, lock, now, path, tr, update_with, work_dir};
use crate::tr_fmt;
use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, time::{Duration, Instant}};

/// Partie synchrone du registre : liste et empreinte de liaison des lecteurs.
pub(super) trait Reader {
    fn tools(&self) -> Vec<String>;
    fn identity(&self, name: &str) -> Option<[u8; 32]>;
}

impl Reader for crate::tools::Registry {
    fn tools(&self) -> Vec<String> { self.watch_tools() }
    fn identity(&self, name: &str) -> Option<[u8; 32]> { self.watch_identity(name) }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Op { Changed, Equals, Above, Below }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    pub(super) tool: String,
    path: String,
    op: Op,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
    interval_seconds: u64,
}

// Une règle ne doit jamais servir à suivre un secret, même par empreinte.
const SENSITIVE: [&str; 12] = ["password", "passwd", "secret", "token", "apikey", "api_key", "authorization",
    "cookie", "credential", "private", "session", "otp"];

fn number(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().parse().ok()).filter(|n: &f64| n.is_finite())
}

impl Rule {
    fn check(mut self) -> Option<Self> {
        if self.value.as_ref().is_some_and(Value::is_null) { self.value = None; }
        let tool_ok = !self.tool.is_empty() && self.tool.len() <= 128
            && self.tool.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c));
        let path_ok = self.path.len() <= 256 && (self.path.is_empty() || self.path.starts_with('/'))
            && self.path.split('/').count() <= 17
            && !SENSITIVE.iter().any(|s| self.path.to_lowercase().contains(s));
        let value_ok = match (self.op, &self.value) {
            (Op::Changed, None) => true,
            (Op::Equals, Some(Value::String(s))) => !s.trim().is_empty() && s.chars().count() <= 100,
            (Op::Equals, Some(Value::Bool(_))) => true,
            (Op::Equals | Op::Above | Op::Below, Some(v @ Value::Number(_))) => number(v).is_some(),
            _ => false,
        };
        let text = serde_json::to_string(&self).ok()?;
        (tool_ok && path_ok && value_ok && (30..=3600).contains(&self.interval_seconds)
            && crate::confirm::safe_text(&self.path) && crate::confirm::safe_text(&text)).then_some(self)
    }

    /// Règle persistée dans `Info::file` : JSON canonique, revalidé à chaque lecture.
    pub(super) fn from_target(text: &str) -> Option<Self> {
        let rule: Self = serde_json::from_str(text).ok()?;
        let rule = rule.check()?;
        (serde_json::to_string(&rule).ok()? == text).then_some(rule)
    }

    fn target(&self) -> String { serde_json::to_string(self).expect("règle sérialisable") }

    fn verified(args: &Value, reader: &dyn Reader) -> anyhow::Result<Self> {
        let rule = serde_json::from_value::<Self>(args.clone()).ok().and_then(Self::check).ok_or_else(|| anyhow!(tr(
            "Règle invalide. Attendu : tool, path (JSON Pointer, sans champ sensible), op (changed, equals, above, below), value si requise, interval_seconds entre 30 et 3600.",
            "Invalid rule. Expected: tool, path (JSON Pointer, no sensitive field), op (changed, equals, above, below), value when required, interval_seconds between 30 and 3600.")))?;
        if !reader.tools().contains(&rule.tool) || reader.identity(&rule.tool).is_none() {
            bail!(tr("Cet outil n’est pas un lecteur MCP autorisé pour la surveillance.",
                     "This tool is not an MCP reader allowed for watching."));
        }
        Ok(rule)
    }

    fn condition(&self) -> String {
        let field = if self.path.is_empty() { tr("la réponse", "the response").to_owned() } else { self.path.clone() };
        let value = match &self.value { Some(Value::String(s)) => format!("« {s} »"), Some(v) => v.to_string(), None => String::new() };
        match self.op {
            Op::Changed => tr_fmt!("{field} change", "{field} changes"),
            Op::Equals => tr_fmt!("{field} devient égal à {value}", "{field} becomes equal to {value}"),
            Op::Above => tr_fmt!("{field} passe au-dessus de {value}", "{field} rises above {value}"),
            Op::Below => tr_fmt!("{field} passe en dessous de {value}", "{field} falls below {value}"),
        }
    }

    pub(super) fn short(&self) -> String { format!("{} · {}", self.tool, self.condition()) }

    pub(super) fn details(&self) -> String {
        let (tool, cond, every) = (&self.tool, self.condition(), self.interval_seconds);
        tr_fmt!("Outil : {tool} · Condition : {cond} · Fréquence : toutes les {every} s · Appel sans argument",
                "Tool: {tool} · Condition: {cond} · Frequency: every {every} s · Call without arguments")
    }

    /// Réponse lue → condition. `Some(fp)` uniquement pour `changed`, gardé en mémoire.
    pub(super) fn sample(&self, json: &Value) -> Option<events::Sample> {
        if json.get("error").is_some_and(|e| !e.is_null()) { return None; }
        let v = json.pointer(&self.path)?;
        if v.is_array() || v.is_object() { return None; }
        let target = self.value.as_ref();
        let hit = match self.op {
            Op::Changed => return Some(events::Sample::Custom(Some(Sha256::digest(serde_json::to_vec(v).ok()?).into()), false)),
            Op::Equals => match target? {
                Value::Number(_) => number(v)? == number(target?)?,
                Value::String(s) => v.as_str()?.trim() == s.trim(),
                t => v == t,
            },
            Op::Above => number(v)? > number(target?)?,
            Op::Below => number(v)? < number(target?)?,
        };
        Some(events::Sample::Custom(None, hit))
    }
}

/// `approve` faux : validation sans effet et texte à confirmer. Vrai : revalidation et enregistrement.
pub(crate) fn custom_rule(args: &Value, tools: &crate::tools::Registry, approve: bool) -> anyhow::Result<String> {
    let rule = Rule::verified(args, tools)?;
    if !approve { return Ok(confirmation(&rule)); }
    if !crate::hud::session_unlocked() { bail!(tr("Session verrouillée.", "Session locked.")); }
    let mut q = lock();
    let cmd = Command::Track { source: Source::Custom, target: rule.target() };
    let answer = update_with(&mut q, cmd, &work_dir(), config::get().notifications.enabled, &path(), Some(tools));
    super::super::COUNT.store(q.entries(now(), false).len(), super::super::Ordering::Relaxed);
    Ok(answer)
}

fn confirmation(rule: &Rule) -> String {
    let (tool, cond, every) = (&rule.tool, rule.condition(), rule.interval_seconds);
    tr_fmt!("À confirmer : lire {tool} toutes les {every} s, sans argument, et prévenir quand {cond}. Seul l’état de la condition est conservé, jamais la réponse.",
            "To confirm: read {tool} every {every} s, without arguments, and notify when {cond}. Only the condition state is kept, never the response.")
}

// Droits ou serveur modifiés : la règle s’arrête et ses alertes disparaissent.
fn revoke(before: &Watch) {
    let mut q = lock();
    let Some(index) = q.watches.iter().position(|w| w == before) else { return };
    let mut next = q.clone();
    let w = &mut next.watches[index];
    w.info.paused = true;
    w.revision = w.revision.wrapping_add(1);
    forget(&mut next.alerts, &mut next.heard, before.info.id);
    if !commit(&mut q, next, &path()) { crate::note!(WatchSave); }
}

pub(super) async fn run() {
    let mut due: HashMap<u64, Instant> = HashMap::new();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let (batch, readers) = {
            let q = lock();
            if q.write_blocked || q.paused_until > now() { continue; }
            let batch: Vec<Watch> = q.watches.iter().filter(|w| w.info.source == Source::Custom && !w.info.paused).cloned().collect();
            (batch, q.readers.clone())
        };
        due.retain(|id, _| batch.iter().any(|w| w.info.id == *id));
        let Some(registry) = readers.upgrade() else { continue };
        if batch.is_empty() || !crate::hud::session_unlocked() || !config::get().notifications.enabled { continue; }
        // Une seule lecture par outil et par passage, quel que soit le nombre de règles.
        let mut read: HashMap<String, Option<Value>> = HashMap::new();
        for w in batch {
            let start = Instant::now();
            if w.info.status != Status::Pending && due.get(&w.info.id).is_some_and(|d| start < *d) { continue; }
            let Some(rule) = Rule::from_target(&w.info.file) else { revoke(&w); continue };
            due.insert(w.info.id, start + Duration::from_secs(rule.interval_seconds));
            match registry.watch_identity(&rule.tool) {
                Some(id) if id != w.folder => { revoke(&w); continue; }
                Some(_) => {}
                None => {
                    if crate::hud::session_unlocked() { events::publish(&mut lock(), &w, None, now(), &path()); }
                    continue;
                }
            }
            if !events::current(&w) { continue; }
            if !read.contains_key(&rule.tool) {
                let data = registry.watch_query(&rule.tool).await;
                read.insert(rule.tool.clone(), data);
            }
            if !readers.ptr_eq(&lock().readers) { break; }
            events::deliver(&w, read[&rule.tool].as_ref().and_then(|v| rule.sample(v)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Info, Queue, tests::sandbox};
    use crate::{i18n::Language, inbox::load_queue};
    use serde_json::json;
    use std::cell::Cell;

    struct Fake { id: Cell<[u8; 32]> }
    impl Reader for Fake {
        fn tools(&self) -> Vec<String> { vec!["home__sensors".into()] }
        fn identity(&self, name: &str) -> Option<[u8; 32]> { (name == "home__sensors").then(|| self.id.get()) }
    }

    fn args(op: &str, value: Value) -> Value {
        json!({"tool":"home__sensors", "path":"/temp", "op":op, "value":value, "interval_seconds":60})
    }

    fn scoped<T>(lang: Language, f: impl FnOnce() -> T) -> T {
        let mut cfg = config::Config::default();
        cfg.notifications.enabled = true;
        cfg.language = lang;
        config::TEST_CONFIG.sync_scope(cfg.into(), f)
    }

    fn push(q: &mut Queue, reading: Value, store: &std::path::Path) {
        let before = q.watches[0].clone();
        let rule = Rule::from_target(&before.info.file).unwrap();
        events::publish(q, &before, rule.sample(&reading), 100, store);
    }

    #[test]
    fn validation_rejects_unsafe_rules_and_confirmation_has_no_effect() {
        let fake = Fake { id: Cell::new([7; 32]) };
        for bad in [args("equals", Value::Null), args("above", json!("12")), args("changed", json!(3)), args("more", json!(1)),
            json!({"tool":"home__sensors", "path":"/auth/token", "op":"changed", "interval_seconds":60}),
            json!({"tool":"home__sensors", "path":"temp", "op":"changed", "interval_seconds":60}),
            json!({"tool":"home__sensors", "path":"", "op":"changed", "interval_seconds":29}),
            json!({"tool":"home__sensors", "path":"", "op":"changed", "interval_seconds":60.5}),
            json!({"tool":"home__sensors", "path":"", "op":"changed", "interval_seconds":60, "arguments":{}}),
            json!({"tool":"other__write", "path":"", "op":"changed", "interval_seconds":3600})] {
            assert!(Rule::verified(&bad, &fake).is_err(), "{bad}");
        }
        let rule = Rule::verified(&args("above", json!(25.5)), &fake).unwrap();
        assert_eq!(Rule::from_target(&rule.target()), Some(rule.clone()));
        for (lang, words) in [(Language::Fr, ["home__sensors", "60 s", "sans argument", "/temp"]),
                              (Language::En, ["home__sensors", "60 s", "without arguments", "/temp"])] {
            let text = scoped(lang, || confirmation(&rule));
            assert!(words.iter().all(|w| text.contains(w)), "{text}");
            let info = Info { id: 1, source: Source::Custom, file: rule.target(), ..Default::default() };
            let details = scoped(lang, || info.custom_summary());
            assert!(details.contains("25.5") && !details.contains('{'), "{details}");
        }
    }

    #[test]
    fn transitions_only_after_reference_and_no_response_is_persisted() {
        sandbox(|dir, store| scoped(Language::En, || {
            let fake = Fake { id: Cell::new([7; 32]) };
            let mut q = Queue::default();
            let rule = Rule::verified(&args("above", json!(20)), &fake).unwrap();
            let add = || Command::Track { source: Source::Custom, target: rule.target() };
            let reply = update_with(&mut q, add(), dir, true, store, Some(&fake));
            assert!(reply.contains("home__sensors"), "{reply}");
            update_with(&mut q, add(), dir, true, store, Some(&fake));
            assert_eq!(q.watches.len(), 1);
            push(&mut q, json!({"temp":30, "note":"private-response"}), store); // référence déjà vraie
            push(&mut q, json!({"temp":"31"}), store);
            push(&mut q, json!({"temp":[1]}), store);
            assert_eq!(q.watches[0].info.status, Status::Unavailable);
            push(&mut q, json!({"temp":10}), store);
            let mut q = load_queue(store);
            push(&mut q, json!({"temp":22.5}), store);
            push(&mut q, json!({"temp":40}), store);
            assert_eq!(q.alerts.len(), 1);
            assert!(q.alerts[0].label(100, Language::En).contains("MCP rule"));
            let disk = std::fs::read_to_string(store).unwrap();
            assert!(!disk.contains("private-response") && !disk.contains("22.5"));
        }));
    }

    #[test]
    fn changed_uses_memory_reference_and_rights_change_stops_resume() {
        sandbox(|dir, store| scoped(Language::Fr, || {
            let fake = Fake { id: Cell::new([7; 32]) };
            let mut q = Queue::default();
            let rule = Rule::verified(&json!({"tool":"home__sensors", "path":"/state", "op":"changed", "interval_seconds":30}), &fake).unwrap();
            update_with(&mut q, Command::Track { source: Source::Custom, target: rule.target() }, dir, true, store, Some(&fake));
            for state in ["idle", "idle", "busy"] { push(&mut q, json!({"state":state}), store); }
            assert_eq!(q.alerts.len(), 1);
            let mut q = load_queue(store); // l’empreinte n’est jamais écrite : nouvelle référence
            push(&mut q, json!({"state":"done"}), store);
            assert_eq!(q.alerts.len(), 1);
            push(&mut q, json!({"state":"idle"}), store);
            assert_eq!(q.alerts.len(), 2);
            assert!(!std::fs::read_to_string(store).unwrap().contains("busy"));
            assert!(events::permitted(&q.watches[0], &config::get(), Some(&fake)));
            update_with(&mut q, Command::Pause(1), dir, true, store, Some(&fake));
            assert!(q.alerts.is_empty());
            fake.id.set([8; 32]);
            assert!(!events::permitted(&q.watches[0], &config::get(), Some(&fake)));
            update_with(&mut q, Command::Resume(1), dir, true, store, Some(&fake));
            assert!(q.watches[0].info.paused);
            fake.id.set([7; 32]);
            update_with(&mut q, Command::Resume(1), dir, true, store, Some(&fake));
            assert!(!q.watches[0].info.paused);
            push(&mut q, json!({"state":"other"}), store); // reprise : référence sans alerte
            assert!(q.alerts.is_empty());
            update_with(&mut q, Command::Remove(1), dir, true, store, Some(&fake));
            assert!(load_queue(store).watches.is_empty());
        }));
    }
}
