//! Surveillances locales : uniquement les métadonnées des fichiers nommés.
//! Une alerte et son état de référence partagent la sauvegarde atomique de la boîte.
use super::{Alert, DAY, Kind, Queue, config, lock, now, path, save_to, tl};
use crate::{i18n::{Language, tr}, storage, tr_fmt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io, os::windows::fs::MetadataExt, path::{Path, PathBuf}, time::Duration};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Command {
    Add { file: String, change: bool }, Pause(u64), Resume(u64), Remove(u64), List, Help,
}
use Command::*;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Info {
    pub id: u64,
    pub file: String,
    pub change: bool,
    pub paused: bool,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Stamp { created: u64, written: u64, size: u64 }

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Watch {
    pub(super) info: Info,
    folder: [u8; 32],
    seen: Option<Stamp>,
    event: u64,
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
    let event = if alert.key.contains(":change:") { tl(lang, "fichier modifié", "file changed") }
                else { tl(lang, "fichier arrivé", "file arrived") };
    format!("{} {id} : {event}", tl(lang, "Surveillance", "Watch"))
}

pub(super) fn label(alert: &Alert, lang: Language) -> String {
    format!("{} · {}", reference(alert, lang), alert.message)
}

fn commit(q: &mut Queue, next: Queue, store: &Path) -> bool {
    if storage::check_erase_path(store).is_err() || !save_to(&next, store) { return false; }
    *q = next;
    true
}

pub(crate) fn apply(cmd: Command) -> String {
    if !crate::hud::session_unlocked() { return tr("Session verrouillée.", "Session locked.").into(); }
    let mut q = lock();
    let answer = update(&mut q, cmd, &work_dir(), config::get().notifications.enabled, &path());
    super::COUNT.store(q.entries(now(), false).len(), super::Ordering::Relaxed);
    answer
}

fn update(q: &mut Queue, cmd: Command, dir: &Path, enabled: bool, store: &Path) -> String {
    if !enabled && matches!(cmd, Add { .. } | Resume(_)) {
        return tr("Active les notifications avant de surveiller un fichier.", "Enable notifications before watching a file.").into();
    }
    let invalid = tr("Donne un nom de fichier simple du dossier de travail, sans chemin.",
                     "Give a file name in the working folder, not a path.");
    let mut next = q.clone();
    let answer = match cmd {
        Help => return tr("Je surveille les fichiers du dossier de travail. Dis : préviens-moi quand le fichier rapport point pdf arrive.",
                          "I can watch files in the working folder. Say: notify me when the file report dot pdf arrives.").into(),
        List => {
            if q.watches.is_empty() { return tr("Aucune surveillance.", "No watches.").into(); }
            return q.watches.iter().map(|w| {
                let i = &w.info;
                let condition = if i.change { tr("modification", "change") } else { tr("arrivée", "arrival") };
                let pause = if i.paused { tr(", en pause", ", paused") } else { "" };
                format!("{} : {}, {condition}{pause}.", i.id, i.file)
            }).collect::<Vec<_>>().join(" ");
        }
        Add { file, change } => {
            if let Some(w) = q.watches.iter().find(|w| w.folder == identity(dir) && w.info.change == change
                    && w.info.file.to_lowercase() == file.to_lowercase()) {
                return tr_fmt!("La surveillance {} existe déjà.", "Watch {} already exists.", w.info.id);
            }
            if q.watches.len() >= 16 { return tr("Limite de 16 surveillances.", "Limit of 16 watches.").into(); }
            let Ok(seen) = sample(dir, &file) else { return invalid.into() };
            let Some(id) = q.last_watch_id.checked_add(1) else { return invalid.into() };
            next.last_watch_id = id;
            next.watches.push(Watch { info: Info { id, file: file.clone(), change, paused: false }, folder: identity(dir), seen, event: 0 });
            if change { tr_fmt!("Surveillance {id} : modifications de {file}.", "Watch {id}: changes to {file}.") }
            else if seen.is_some() { tr_fmt!("{file} est déjà là. Surveillance {id} : prochaine arrivée.", "{file} is already here. Watch {id}: next arrival.") }
            else { tr_fmt!("Surveillance {id} : arrivée de {file}.", "Watch {id}: arrival of {file}.") }
        }
        Pause(id) | Resume(id) | Remove(id) => {
            let Some(w) = next.watches.iter_mut().find(|w| w.info.id == id) else {
                return tr_fmt!("Surveillance {id} inconnue.", "Unknown watch {id}.");
            };
            if cmd == Resume(id) {
                if w.folder != identity(dir) { return tr("Le dossier de travail a changé. Recrée la surveillance.", "Working folder changed. Create a new watch.").into(); }
                if !w.info.paused { return tr_fmt!("Surveillance {id} déjà active.", "Watch {id} already active."); }
                let Ok(seen) = sample(dir, &w.info.file) else { return invalid.into() };
                w.seen = seen; // Ne pas rattraper les changements survenus pendant cette pause.
                w.info.paused = false;
                tr_fmt!("Surveillance {id} reprise.", "Watch {id} resumed.")
            } else {
                let prefix = format!("watch:{id}:");
                next.alerts.retain(|a| !a.key.starts_with(&prefix));
                next.heard.retain(|key| !key.starts_with(&prefix));
                if cmd == Pause(id) {
                    w.info.paused = true;
                    tr_fmt!("Surveillance {id} en pause.", "Watch {id} paused.")
                } else {
                    next.watches.retain(|w| w.info.id != id);
                    tr_fmt!("Surveillance {id} supprimée. Fichier conservé.", "Watch {id} removed. File kept.")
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
    for w in next.iter_mut().filter(|w| !w.info.paused) {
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
    if !commit(q, next, store) { crate::note!("[notifications] surveillance : sauvegarde différée"); }
}

fn poll() {
    let dir = work_dir();
    let previous = {
        let q = lock();
        if q.write_blocked || q.paused_until > now() || q.watches.iter().all(|w| w.info.paused) { return; }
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
    loop {
        tokio::time::sleep(Duration::from_secs(5)).await;
        if !lock().watches.is_empty() && config::get().notifications.enabled {
            let _ = tokio::task::spawn_blocking(poll).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::{load_queue, summary, sound_policy, Sound};

    fn sandbox(test: impl FnOnce(&Path, &Path)) {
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
