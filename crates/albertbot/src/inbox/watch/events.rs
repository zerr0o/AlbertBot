//! Sources facultatives : pluie et règles MCP génériques. Les seuls textes affichés
//! proviennent de la commande, jamais d’une réponse lue.
use super::{DAY, Kind, Queue, Source, Status, Watch, commit, config, custom::{Reader, Rule}, lock, native, now, path, tr};
use serde::{Deserialize, Serialize};
use std::{path::Path, time::{Duration, Instant}};

type Fingerprint = [u8; 32];

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Cursor {
    ready: bool,
    raised: bool,
    coords: Option<[i32; 2]>,
    tool: String,
    // Règle `changed` : référence en mémoire seulement, jamais d’empreinte de réponse sur disque.
    #[serde(skip)]
    seen: Option<Fingerprint>,
}

// Une source coupée impose un nouveau choix.
fn binding(source: Source, cfg: &config::Config) -> Option<Fingerprint> {
    (source == Source::Rain && cfg.notifications.enabled && cfg.notifications.rain).then_some([0; 32])
}

fn valid_target(w: &Watch) -> bool {
    let text = &w.info.file;
    if !crate::confirm::safe_text(text) { return false; }
    match w.info.source {
        Source::Custom => Rule::from_target(text).is_some(),
        Source::Rain => native::valid_city(text),
        Source::File | Source::Legacy => false,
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
    if source != Source::Rain { return Err(tr("Condition non reconnue.", "Unknown condition.")); }
    if !valid_target(w) {
        return Err(tr("Précise une ville. Par exemple : préviens-moi quand il va pleuvoir à Lyon.",
                      "Name a city. For example: notify me when it will rain in Lyon."));
    }
    let scope = binding(source, &config::get()).ok_or(tr(
        "Dans Réglages, Notifications, active la pluie, puis applique.",
        "In Settings, Notifications, enable rain, then apply."))?;
    if resume && w.folder != scope {
        return Err(tr("La source a changé. Recrée la surveillance.", "Source changed. Create a new watch."));
    }
    w.folder = scope;
    w.info.status = Status::Pending;
    w.cursor = Cursor::default();
    Ok(())
}

#[derive(Debug, PartialEq)]
pub(super) enum Sample {
    Rain([i32; 2], bool),
    /// Empreinte pour `changed`, sinon état de la condition.
    Custom(Option<Fingerprint>, bool),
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

async fn rain() {
    let mut due = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let regular = Instant::now() >= due;
        let batch: Vec<_> = {
            let q = lock();
            if q.write_blocked || q.paused_until > now() { continue; }
            q.watches.iter().filter(|w| w.info.source == Source::Rain && !w.info.paused
                && (regular || w.info.status == Status::Pending)).cloned().collect()
        };
        if batch.is_empty() || !crate::hud::session_unlocked() { continue; }
        if regular { due = Instant::now() + Duration::from_secs(600); }
        futures::future::join_all(batch.iter().map(|w| async move {
            if !current(w) { return; }
            let result = native::rain(&w.info.file, w.cursor.coords, || current(w)).await;
            deliver(w, result.map(|(coords, wet)| Sample::Rain(coords, wet)));
        })).await;
    }
}

pub(super) async fn run() {
    tokio::join!(rain(), super::custom::run());
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{Info, Command, tests::sandbox, update};
    use crate::inbox::load_queue;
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
        cfg.notifications.enabled = true;
        cfg.notifications.rain = true;
        let mut q = fixture(Source::Rain, "Lyon");
        q.watches[0].folder = binding(Source::Rain, &cfg).unwrap();
        assert!(permitted(&q.watches[0], &cfg, None));
        for source in [Source::File, Source::Custom, Source::Legacy] { assert!(binding(source, &cfg).is_none()); }
        q.watches[0].info.source = Source::Legacy;
        assert!(!permitted(&q.watches[0], &cfg, None));
        q.watches[0].info.source = Source::Rain;
        cfg.notifications.rain = false;
        assert!(super::super::configure(&mut q, &cfg));
        assert!(q.watches[0].info.paused);
    }
}
