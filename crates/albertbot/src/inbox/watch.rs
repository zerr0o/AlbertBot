//! Surveillances indépendantes des missions. Les sources sont lues sans modèle.
//! Une alerte et son état de référence partagent la sauvegarde atomique de la boîte.
mod custom;
mod events;
mod native;
pub(crate) use custom::custom_rule;
use super::{Alert, DAY, Kind, Queue, config, lock, now, path, save_to, tl};
use crate::{i18n::{Language, tr}, storage, tr_fmt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io, os::windows::fs::MetadataExt, path::{Path, PathBuf}, time::Duration};

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) enum Source { #[default] File, Rain,
    /// Règle MCP générique ; `Info::file` contient sa règle JSON canonique validée.
    Custom,
    /// Ancienne source spécifique retirée (Unreal, imprimante, e-mail, Stripe) : ignorée au chargement.
    #[serde(other)]
    Legacy }

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub(crate) enum Status { Pending, #[default] Active, Unavailable }

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Command {
    Add { file: String, change: bool }, Track { source: Source, target: String },
    Pause(u64), Resume(u64), Remove(u64), List, Help,
}
use Command::*;

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Info {
    pub id: u64,
    // Ancienne clé de la file 0.9 : nom du fichier, ville ou expéditeur dicté.
    pub file: String,
    pub change: bool,
    pub paused: bool,
    #[serde(default)]
    pub source: Source,
    #[serde(default)]
    pub status: Status,
}

impl Info {
    pub(crate) fn description(&self) -> String {
        let name = &self.file;
        match self.source {
            Source::File => format!("{name} · {}", if self.change { tr("modification", "change") } else { tr("arrivée", "arrival") }),
            Source::Rain => tr_fmt!("Pluie dans l’heure · {name}", "Rain in the next hour · {name}"),
            Source::Legacy => tr("Source retirée", "Removed source").into(),
            Source::Custom => custom::Rule::from_target(name).map_or_else(
                || tr("Règle MCP invalide", "Invalid MCP rule").into(),
                |r| tr_fmt!("Règle MCP · {}", "MCP rule · {}", r.short())),
        }
    }

    /// Détail lisible pour les réglages : outil, condition et fréquence, jamais le JSON brut.
    pub(crate) fn custom_summary(&self) -> String {
        match (self.source, custom::Rule::from_target(&self.file)) {
            (Source::Custom, Some(rule)) => rule.details(),
            _ => self.description(),
        }
    }

    fn summary(&self) -> String {
        let state = match (self.paused, self.status) {
            (true, _) => tr(", en pause", ", paused"),
            (_, Status::Pending) => tr(", première vérification en attente", ", first check pending"),
            (_, Status::Unavailable) => tr(", source indisponible", ", source unavailable"),
            _ => "",
        };
        tr_fmt!("Surveillance {} : {}{state}.", "Watch {}: {}{state}.", self.id, self.description())
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Stamp { created: u64, written: u64, size: u64 }

#[derive(Default, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Watch {
    pub(super) info: Info,
    folder: [u8; 32],
    seen: Option<Stamp>,
    event: u64,
    #[serde(default)]
    cursor: events::Cursor,
    // Invalide une observation en vol même si une pause est immédiatement annulée.
    #[serde(skip)]
    revision: u64,
}

fn work_dir() -> PathBuf {
    crate::access::work_dir(&config::get().files.allowed_dirs)
}

// Ne pas persister le chemin personnel, ni suivre un homonyme si le dossier change.
fn identity(dir: &Path) -> [u8; 32] {
    Sha256::digest(dir.to_string_lossy().to_lowercase().as_bytes()).into()
}

fn valid(file: &str) -> bool {
    let stem = file.split('.').next().unwrap_or("").trim_end().to_uppercase();
    !file.is_empty() && file.chars().count() <= 80 && !file.ends_with(['.', ' '])
        && file != "." && file != ".." && crate::confirm::safe_text(file)
        && !file.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !matches!(stem.as_str(), "CON" | "CONIN$" | "CONOUT$" | "PRN" | "AUX" | "NUL")
        && !((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.chars().count() == 4
            && stem.ends_with(char::is_numeric))
}

fn sample(dir: &Path, file: &str) -> io::Result<Option<Stamp>> {
    if !valid(file) || !matches!(dir.components().next(), Some(std::path::Component::Prefix(p))
        if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))) || !dir.is_absolute() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let target = dir.join(file);
    storage::check_erase_path(&target)?;
    if !dir.is_dir() { return Err(io::ErrorKind::NotFound.into()); }
    match fs::symlink_metadata(target) {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => Ok(Some(Stamp {
            created: m.creation_time(), written: m.last_write_time(), size: m.file_size(),
        })),
        Ok(_) => Err(io::ErrorKind::InvalidInput.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub(crate) fn snapshot() -> Vec<Info> {
    if !crate::hud::session_unlocked() { return vec![]; }
    lock().watches.iter().map(|w| w.info.clone()).collect()
}

pub(super) fn reference(alert: &Alert, lang: Language) -> String {
    let id = alert.key.split(':').nth(1).and_then(|n| n.parse::<u64>().ok()).unwrap_or_default();
    let event = match alert.key.split(':').nth(2) {
        Some("change") => tl(lang, "fichier modifié", "file changed"),
        Some("rain") => tl(lang, "pluie prévue dans l’heure", "rain expected in the next hour"),
        Some("custom") => tl(lang, "règle MCP déclenchée", "MCP rule triggered"),
        _ => tl(lang, "fichier arrivé", "file arrived"),
    };
    format!("{} {id} : {event}", tl(lang, "Surveillance", "Watch"))
}

pub(super) fn label(alert: &Alert, lang: Language) -> String {
    let text = reference(alert, lang);
    if alert.message.is_empty() { text } else { format!("{text} · {}", alert.message) }
}

fn commit(q: &mut Queue, next: Queue, store: &Path) -> bool {
    if storage::check_erase_path(store).is_err() || !save_to(&next, store) { return false; }
    *q = next;
    true
}

/// Anciennes surveillances spécifiques : règles et alertes retirées, rappels, historique et autres notifications intacts.
pub(super) fn drop_legacy(q: &mut Queue) {
    const OLD: [&str; 5] = ["unreal-ok", "unreal-fail", "print", "mail", "paid"];
    q.alerts.retain(|a| !(a.key.starts_with("watch:") && a.key.split(':').nth(2).is_some_and(|k| OLD.contains(&k))));
    q.heard.retain(|key| q.alerts.iter().any(|a| a.key == *key));
    q.watches.retain(|w| w.info.source != Source::Legacy);
}

fn forget(alerts: &mut Vec<Alert>, heard: &mut Vec<String>, id: u64) {
    let prefix = format!("watch:{id}:");
    alerts.retain(|a| !a.key.starts_with(&prefix));
    heard.retain(|key| !key.starts_with(&prefix));
}

/// Une source coupée ou remplacée ne redémarre jamais une ancienne surveillance.
pub(super) fn configure(q: &mut Queue, cfg: &config::Config) -> bool {
    let mut changed = false;
    let held = q.readers.upgrade();
    let reader = held.as_deref().map(|r| r as &dyn custom::Reader);
    for w in &mut q.watches {
        let revoked = w.info.source != Source::File && !events::permitted(w, cfg, reader);
        if !w.info.paused && (!cfg.notifications.enabled || revoked) {
            w.info.paused = true;
            w.revision = w.revision.wrapping_add(1);
            forget(&mut q.alerts, &mut q.heard, w.info.id);
            changed = true;
        }
    }
    changed
}

pub(crate) fn apply(cmd: Command) -> String {
    if !crate::hud::session_unlocked() { return tr("Session verrouillée.", "Session locked.").into(); }
    let mut q = lock();
    let answer = update(&mut q, cmd, &work_dir(), config::get().notifications.enabled, &path());
    super::COUNT.store(q.entries(now(), false).len(), super::Ordering::Relaxed);
    answer
}

fn update(q: &mut Queue, cmd: Command, dir: &Path, enabled: bool, store: &Path) -> String {
    update_with(q, cmd, dir, enabled, store, None)
}

/// `reader` absent : le registre courant de la file.
fn update_with(q: &mut Queue, cmd: Command, dir: &Path, enabled: bool, store: &Path, reader: Option<&dyn custom::Reader>) -> String {
    if !enabled && matches!(cmd, Add { .. } | Track { .. } | Resume(_)) {
        return tr("Active les notifications avant de créer ou reprendre une surveillance.",
                  "Enable notifications before creating or resuming a watch.").into();
    }
    let invalid = tr("Donne un nom de fichier simple du dossier de travail, sans chemin.",
                     "Give a file name in the working folder, not a path.");
    let mut next = q.clone();
    let answer = match cmd {
        Help => return tr("Je peux surveiller un fichier, la pluie dans une ville ou un lecteur MCP autorisé. Active la pluie dans Réglages, Notifications ; autorise les lecteurs dans Serveurs MCP.",
                          "I can watch a file, rain in a city or an allowed MCP reader. Enable rain in Settings, Notifications; allow readers in MCP servers.").into(),
        List => {
            if q.watches.is_empty() { return tr("Aucune surveillance.", "No watches.").into(); }
            return q.watches.iter().map(|w| w.info.summary()).collect::<Vec<_>>().join(" ");
        }
        Add { .. } | Track { .. } => {
            let Some(id) = q.last_watch_id.checked_add(1) else { return invalid.into() };
            let mut w = Watch::default();
            match cmd {
                Add { file, change } => {
                    w.folder = identity(dir);
                    w.info = Info { id, file, change, ..Default::default() };
                }
                Track { source, target } => {
                    w.info = Info { id, source, file: target, status: Status::Pending, ..Default::default() };
                    if let Err(message) = events::prepare(&mut w, q, false, reader) { return message.into(); }
                }
                _ => unreachable!(),
            }
            let i = &w.info;
            if let Some(old) = q.watches.iter().find(|old| old.folder == w.folder && old.info.source == i.source
                    && old.info.change == i.change && old.info.file.to_lowercase() == i.file.to_lowercase()) {
                return tr_fmt!("Cette surveillance existe déjà. {}", "This watch already exists. {}", old.info.summary());
            }
            if q.watches.len() >= 16 { return tr("Limite de 16 surveillances.", "Limit of 16 watches.").into(); }
            if i.source == Source::File {
                let Ok(seen) = sample(dir, &i.file) else { return invalid.into() };
                w.seen = seen;
            }
            let reply = if !i.change && w.seen.is_some() {
                tr_fmt!("{} est déjà là. Surveillance {id} : prochaine arrivée.", "{} is already here. Watch {id}: next arrival.", i.file)
            } else { i.summary() };
            next.last_watch_id = id;
            next.watches.push(w);
            reply
        }
        Pause(id) | Resume(id) | Remove(id) => {
            let Some(w) = next.watches.iter_mut().find(|w| w.info.id == id) else {
                return tr_fmt!("Surveillance {id} inconnue.", "Unknown watch {id}.");
            };
            w.revision = w.revision.wrapping_add(1);
            if cmd == Resume(id) {
                if !w.info.paused { return tr_fmt!("Surveillance {id} déjà active.", "Watch {id} already active."); }
                if w.info.source == Source::File {
                    if w.folder != identity(dir) { return tr("Le dossier de travail a changé. Recrée la surveillance.", "Working folder changed. Create a new watch.").into(); }
                    let Ok(seen) = sample(dir, &w.info.file) else { return invalid.into() };
                    w.seen = seen;
                } else if let Err(message) = events::prepare(w, q, true, reader) { return message.into(); }
                w.info.paused = false;
                tr_fmt!("Surveillance {id} reprise.", "Watch {id} resumed.")
            } else {
                forget(&mut next.alerts, &mut next.heard, id);
                if cmd == Pause(id) {
                    w.info.paused = true;
                    tr_fmt!("Surveillance {id} en pause.", "Watch {id} paused.")
                } else {
                    let file = w.info.source == Source::File;
                    next.watches.retain(|w| w.info.id != id);
                    if file { tr_fmt!("Surveillance {id} supprimée. Fichier conservé.", "Watch {id} removed. File kept.") }
                    else { tr_fmt!("Surveillance {id} supprimée.", "Watch {id} removed.") }
                }
            }
        }
    };
    if commit(q, next, store) { answer } else { tr("Enregistrement impossible. Aucun changement.", "Could not save. Nothing changed.").into() }
}

// Les accès au dossier se font hors verrou, hors de la boucle du micro et de GPUI.
fn scan(previous: &[Watch], dir: &Path) -> Vec<Watch> {
    let folder = identity(dir);
    let mut next = previous.to_vec();
    for w in next.iter_mut().filter(|w| w.info.source == Source::File && !w.info.paused) {
        if folder != w.folder { w.info.paused = true; continue; }
        let Ok(current) = sample(dir, &w.info.file) else { w.info.paused = true; continue };
        let fire = match (w.seen, current) {
            (None, Some(_)) => !w.info.change,
            (Some(old), Some(new)) if w.info.change => old != new,
            (Some(old), Some(new)) => old.created != new.created,
            _ => false,
        };
        if fire { w.event = w.event.saturating_add(1); }
        w.seen = current;
    }
    next
}

fn publish(q: &mut Queue, previous: &[Watch], observed: Vec<Watch>, t: i64, store: &Path) {
    // Une suppression, pause ou reprise pendant le sondage a toujours priorité.
    if q.watches != previous || q.paused_until > t || observed == previous { return; }
    let mut next = q.clone();
    for (old, w) in previous.iter().zip(&observed) {
        if old.event == w.event { continue; }
        let kind = if w.info.change { "change" } else { "arrival" };
        let key = format!("watch:{}:{kind}:{}", w.info.id, w.event);
        if next.add(key, Kind::Reminder, t, t + DAY) {
            next.alerts.last_mut().expect("alerte ajoutée").message = w.info.file.clone();
        }
    }
    next.watches = observed;
    if !commit(q, next, store) { crate::note!(WatchSave); }
}

fn poll() {
    let dir = work_dir();
    let previous = {
        let q = lock();
        if q.write_blocked || q.paused_until > now() || q.watches.iter().all(|w| w.info.source != Source::File || w.info.paused) { return; }
        q.watches.clone()
    };
    if !config::get().notifications.enabled || !crate::hud::session_unlocked() { return; }
    let observed = scan(&previous, &dir);
    if observed == previous { return; }
    let mut q = lock();
    if config::get().notifications.enabled && dir == work_dir() && crate::hud::session_unlocked() {
        publish(&mut q, &previous, observed, now(), &path());
    }
}

pub(crate) async fn run() {
    tokio::join!(files(), events::run());
}

async fn files() {
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if lock().watches.iter().any(|w| w.info.source == Source::File && !w.info.paused) && config::get().notifications.enabled {
            let _ = tokio::task::spawn_blocking(poll).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{load_queue, summary, sound_policy, Sound};

    pub(super) fn sandbox(test: impl FnOnce(&Path, &Path)) {
        let dir = std::env::temp_dir().join(format!("ab-watch-{}-{}", std::process::id(), Utc::now().timestamp_micros()));
        fs::create_dir_all(&dir).unwrap();
        test(&dir, &dir.join("notifications.json"));
        fs::remove_dir_all(dir).unwrap();
    }

    use chrono::Utc;
    fn register(q: &mut Queue, dir: &Path, store: &Path, change: bool) {
        update(q, Add { file: "rapport.pdf".into(), change }, dir, true, store);
    }

    fn poll_at(q: &mut Queue, dir: &Path, store: &Path, t: i64) {
        let before = q.watches.clone();
        publish(q, &before, scan(&before, dir), t, store);
    }

    #[test]
    fn arrival_once_across_restart_and_only_metadata_leave_the_file() {
        sandbox(|dir, store| {
            let mut q = Queue::default();
            register(&mut q, dir, store, false);
            register(&mut q, dir, store, false);
            assert_eq!(q.watches.len(), 1);
            let target = dir.join("rapport.pdf");
            fs::write(&target, b"ignored-private-instruction").unwrap();
            let mut q = load_queue(store); // arrivé pendant la fermeture
            poll_at(&mut q, dir, store, 100);
            assert_eq!(q.alerts.len(), 1);
            assert!(q.reserve(100, false, true).is_none());
            assert!(summary(&q, 100, Language::Fr).is_none());
            assert_eq!(q.reserve(101, true, true), Some((1, true)));
            assert!(save_to(&q, store));
            let raw = fs::read_to_string(store).unwrap();
            assert!(!raw.contains("ignored-private-instruction") && !raw.contains("ab-watch-"));
            let mut q = load_queue(store);
            fs::write(&target, b"same arrival").unwrap();
            poll_at(&mut q, dir, store, 110);
            assert_eq!(q.alerts.len(), 1);
            assert!(q.reserve(110, true, true).is_none());
            for lang in [Language::Fr, Language::En] {
                let batch = summary(&q, 110, lang).unwrap();
                assert!(batch.text.contains("rapport.pdf") && batch.text.contains(tl(lang, "arrivé", "arrived")));
                assert!(!q.alerts[0].detail(110, lang).contains("rapport.pdf"));
            }
            fs::remove_file(&target).unwrap();
            poll_at(&mut q, dir, store, 120);
            fs::write(&target, b"second").unwrap();
            poll_at(&mut q, dir, store, 125);
            assert_eq!(q.alerts.len(), 2);
            assert_ne!(q.alerts[0].key, q.alerts[1].key);
            assert_eq!(q.reserve(125, true, false), Some((2, false)));
            assert!(q.reserve(126, true, true).is_none());
        });
    }

    #[test]
    fn paused_changes_are_not_replayed_and_remove_wins_over_pending_scan() {
        sandbox(|dir, store| {
            let mut q = Queue::default();
            let target = dir.join("rapport.pdf");
            fs::write(&target, b"a").unwrap();
            register(&mut q, dir, store, true);
            update(&mut q, Pause(1), dir, false, store);
            let mut q = load_queue(store);
            fs::write(&target, b"changed during pause").unwrap();
            update(&mut q, Resume(1), dir, false, store);
            assert!(q.watches[0].info.paused);
            update(&mut q, Resume(1), dir, true, store);
            poll_at(&mut q, dir, store, 100);
            assert!(q.alerts.is_empty());
            fs::write(&target, b"new").unwrap();
            q.paused_until = 120;
            poll_at(&mut q, dir, store, 110);
            assert!(q.alerts.is_empty());
            poll_at(&mut q, dir, store, 120);
            let mut q = load_queue(store);
            poll_at(&mut q, dir, store, 125);
            assert_eq!(q.alerts.len(), 1);
            let policy = sound_policy(23, &config::Notifications::default(), false, true);
            assert_eq!(policy, Sound::Night);
            assert_eq!(q.reserve(125, true, policy == Sound::Play), Some((1, false)));
            assert!(!q.deferred_chime(125, true, policy));
            let previous = q.watches.clone();
            fs::write(&target, b"next").unwrap();
            let observed = scan(&previous, dir);
            update(&mut q, Remove(1), dir, false, store);
            publish(&mut q, &previous, observed, 130, store);
            let q = load_queue(store);
            assert!(q.watches.is_empty() && q.alerts.is_empty());
            assert_eq!(fs::read(&target).unwrap(), b"next");
        });
    }

    #[test]
    fn legacy_specific_watches_are_dropped_without_losing_reminders_history_or_other_notifications() {
        sandbox(|_, store| {
            let watch = |id: u64, source: &str, file: &str| serde_json::json!({
                "info":{"id":id,"file":file,"change":false,"paused":false,"source":source,"status":"Active"},
                "folder":vec![0u8; 32],"seen":null,"event":2,
                "cursor":{"ready":true,"raised":false,"coords":null,"recent":[vec![1u8; 32]],"older":[7],"tool":"old_reader"}});
            let alert = |key: &str, kind: &str, read: Option<i64>| serde_json::json!({
                "key":key,"kind":kind,"due":100,"expires":9_000_000_000i64,"shown":null,"read":read,"message":"m"});
            let old = serde_json::json!({
                "alerts":[alert("watch:1:arrival:1", "Reminder", None), alert("watch:2:unreal-ok:1", "Reminder", None),
                    alert("watch:3:print:1", "Reminder", Some(150)), alert("watch:4:mail:2", "Reminder", None),
                    alert("watch:5:paid:1", "Reminder", None), alert("watch:6:rain:1", "Reminder", None),
                    alert("watch:9:unreal-fail:1", "Reminder", None), alert("local:500:ab", "Reminder", None),
                    alert("s3:7", "Done", Some(160)), alert("release:0.0.0:v9", "Reminder", None)],
                "watches":[watch(1, "File", "rapport.pdf"), watch(2, "Unreal", ""), watch(3, "Printer", ""),
                    watch(4, "Mail", "Pierre"), watch(5, "Stripe", ""), watch(6, "Rain", "Lyon")],
                "last_watch_id":9, "paused_until":0, "last_sound":42, "heard":["watch:3:print:1", "s3:7"]});
            fs::write(store, old.to_string()).unwrap();
            let mut q = load_queue(store);
            assert!(!q.write_blocked);
            let kept: Vec<_> = q.watches.iter().map(|w| (w.info.id, w.info.source)).collect();
            assert_eq!(kept, [(1, Source::File), (6, Source::Rain)]);
            let keys: Vec<_> = q.alerts.iter().map(|a| a.key.as_str()).collect();
            assert_eq!(keys, ["watch:1:arrival:1", "watch:6:rain:1", "local:500:ab", "s3:7", "release:0.0.0:v9"]);
            assert_eq!(q.heard, ["s3:7"]);
            assert_eq!((q.last_watch_id, q.last_sound, q.alerts[3].read), (9, 42, Some(160)));
            assert!(save_to(&q, store));
            let raw = fs::read_to_string(store).unwrap();
            for gone in ["Unreal", "Printer", "Stripe", "Pierre", "unreal", "print:", "mail:", "paid", "\"older\"", "\"recent\""] {
                assert!(!raw.contains(gone), "{gone}");
            }
            assert_eq!(load_queue(store).alerts.len(), 5);
            // Les numéros ne sont jamais réutilisés ; une source retirée n’est plus créable.
            let dir = store.parent().unwrap();
            let reply = update(&mut q, Track { source: Source::Legacy, target: String::new() }, dir, true, store);
            assert!(q.watches.len() == 2 && !reply.contains("10"), "{reply}");
            register(&mut q, dir, store, true);
            assert_eq!(q.watches[2].info.id, 10);
        });
    }

    #[test]
    fn no_watch_outside_scope_no_silent_retarget_and_no_delivery_on_failed_save() {
        sandbox(|dir, store| {
            let mut q = Queue::default();
            for file in ["../x", "NUL", "com1.xyz", "C:demo", "a:stream", "*.pdf", "dir\\x", "a.", "\u{202e}txt"] {
                update(&mut q, Add { file: file.into(), change: false }, dir, true, store);
            }
            update(&mut q, Add { file: "rapport.pdf".into(), change: false }, dir, false, store);
            assert!(!store.exists() && q.watches.is_empty());
            register(&mut q, dir, store, false);
            fs::write(dir.join("rapport.pdf"), b"ok").unwrap();
            poll_at(&mut q, dir, dir, 100); // dossier, non remplaçable
            assert!(q.alerts.is_empty() && q.watches[0].seen.is_none());
            poll_at(&mut q, dir, store, 101);
            assert_eq!(q.alerts.len(), 1);
            let other = dir.join("other");
            fs::create_dir_all(&other).unwrap();
            poll_at(&mut q, &other, store, 110);
            assert!(q.watches[0].info.paused);
            update(&mut q, Resume(1), &other, true, store);
            assert!(q.watches[0].info.paused);
        });
    }
}
