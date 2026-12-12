//! Réception privée. Une seule réservation avant l'affichage Windows ; la
//! consultation vocale est une action locale distincte, jamais un tour du modèle.
use crate::config::{self, Notifications};
use chrono::{Local, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock, atomic::{AtomicUsize, Ordering}};

const DAY: i64 = 86_400;
const GROUP: i64 = 5;
static COUNT: AtomicUsize = AtomicUsize::new(0);
static QUEUE: OnceLock<Mutex<Queue>> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Kind { Agenda, Reminder, Done, Failed, Blocked, Update }

#[derive(Serialize, Deserialize, Clone)]
struct Alert {
    key: String,
    kind: Kind,
    due: i64,
    expires: i64,
    shown: Option<i64>,
    read: Option<i64>,
    /// Libellé fourni uniquement pour un minuteur local, jamais pour l'agenda.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    message: String,
    // Les rappels doivent être revalidés après un redémarrage ou une veille.
    #[serde(skip)]
    confirmed: bool,
}

impl Alert {
    fn current(&self, now: i64) -> bool {
        self.due <= now && self.expires > now && (self.kind != Kind::Agenda || self.confirmed)
    }

    fn label(&self, now: i64) -> String {
        let id = self.key.split(':').next().unwrap_or_default();
        match self.kind {
            Kind::Agenda => {
                let left = self.expires - now;
                if left < 60 { "Rendez-vous dans moins d’une minute".into() }
                else if left == 60 { "Rendez-vous dans une minute".into() }
                else { format!("Rendez-vous dans {} minutes", (left + 59) / 60) }
            }
            Kind::Reminder if self.message.is_empty() => "C’est l’heure de ton rappel".into(),
            Kind::Reminder => format!("Rappel : {}", self.message),
            Kind::Done => format!("Mission {id} terminée"),
            Kind::Failed => format!("Mission {id} en échec"),
            Kind::Blocked => format!("Mission {id} bloquée"),
            Kind::Update => format!("Message de la mission {id}"),
        }
    }
}

#[derive(Default, Serialize, Deserialize, Clone)]
struct Queue {
    alerts: Vec<Alert>,
    paused_until: i64,
    last_sound: i64,
    #[serde(skip)]
    deferred: Option<i64>,
    #[serde(skip)]
    visible: bool,
}

impl Queue {
    fn add(&mut self, key: String, kind: Kind, now: i64, expires: i64) -> bool {
        if expires <= now || self.alerts.iter().any(|a| a.key == key) { return false; }
        let due = if kind == Kind::Agenda { expires - crate::agenda_watch::LEAD } else { now };
        self.alerts.push(Alert { key, kind, due, expires, shown: None, read: None, message: String::new(), confirmed: true });
        true
    }

    /// Minuteur demandé à Albert. Ne dépend ni du calendrier ni du prochain
    /// sondage MCP. La clé reste identique si le modèle réessaie le même appel.
    fn schedule(&mut self, requested: i64, due: i64, label: &str) -> anyhow::Result<bool> {
        use sha2::{Digest, Sha256};
        let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
        anyhow::ensure!(label.chars().count() <= 180, "texte du rappel trop long (180 caractères maximum)");
        anyhow::ensure!(due > requested && due <= requested + 366 * DAY, "échéance hors limites");
        let key = format!("local:{due}:{:x}", Sha256::digest(label.to_lowercase().as_bytes()));
        if !self.add(key, Kind::Reminder, due, due + DAY) { return Ok(false); }
        self.alerts.last_mut().expect("rappel ajouté").message = label;
        Ok(true)
    }

    fn sync(&mut self, now: i64, known: &[String], complete: bool, due: Vec<(String, i64)>) {
        if complete {
            self.alerts.retain(|a| a.kind != Kind::Agenda || a.read.is_some() || known.contains(&a.key));
        }
        for a in &mut self.alerts {
            if a.kind == Kind::Agenda && known.contains(&a.key) && now >= a.due { a.confirmed = true; }
        }
        for (key, start) in due {
            if start <= now + crate::agenda_watch::LEAD { self.add(key, Kind::Agenda, now, start); }
        }
    }

    fn clean(&mut self, now: i64, cfg: &Notifications) -> bool {
        let before = self.alerts.len();
        self.alerts.retain(|a| {
            let enabled = cfg.enabled && match a.kind {
                Kind::Agenda => cfg.agenda,
                Kind::Reminder => true,
                _ => cfg.missions,
            };
            enabled && a.read.map_or(a.expires > now, |t| t + 7 * DAY > now)
        });
        before != self.alerts.len()
    }

    fn entries(&self, now: i64, last: bool) -> Vec<&Alert> {
        if !self.visible || self.paused_until > now { return Vec::new(); }
        let latest = if last { self.alerts.iter().filter_map(|a| a.read).max() } else { None };
        let mut items: Vec<_> = self.alerts.iter().filter(|a| a.current(now) && a.read == latest).collect();
        items.sort_by_key(|a| (match a.kind { Kind::Agenda => 0, Kind::Reminder => 1, _ => 2 }, a.due));
        items
    }

    // Une seule bulle pour les fins rapprochées. Le compteur, lui, indique
    // toujours le nombre exact d'éléments consultables.
    fn reserve(&mut self, now: i64, unlocked: bool, sound: bool) -> Option<(usize, bool)> {
        self.visible = unlocked && self.paused_until <= now;
        let pending = self.entries(now, false);
        let count = pending.len();
        if !pending.iter().any(|a| a.shown.is_none() && (matches!(a.kind, Kind::Agenda | Kind::Reminder) || a.due + GROUP <= now)) {
            return None;
        }
        for alert in &mut self.alerts {
            if alert.current(now) && alert.read.is_none() && alert.shown.is_none() { alert.shown = Some(now); }
        }
        // Les 60 s de la spécification concernent la voix, pas le carillon.
        let beep = sound && now >= self.last_sound + GROUP;
        if beep { self.last_sound = now; }
        Some((count, beep))
    }

    /// Si le bilan est arrivé avant la fin d'une réponse, attendre une brève
    /// accalmie. Ne pas rejouer le son à la reprise ou après consultation.
    fn deferred_chime(&mut self, now: i64, new: bool, policy: Sound) -> bool {
        if !self.visible || !matches!(policy, Sound::Busy | Sound::Play) {
            self.deferred = None;
            return false;
        }
        if new {
            self.deferred = (policy == Sound::Busy).then_some(now);
            return false;
        }
        let Some(at) = self.deferred else { return false };
        if !(0..=20).contains(&(now - at)) || !self.alerts.iter().any(|a| {
            a.shown == Some(at) && a.current(now) && a.read.is_none()
        }) {
            self.deferred = None;
            return false;
        }
        if policy == Sound::Play && now >= self.last_sound + GROUP {
            self.deferred = None;
            self.last_sound = now;
            return true;
        }
        false
    }

    fn acknowledge(&mut self, keys: &[String], now: i64) {
        for a in &mut self.alerts {
            if a.read.is_none() && keys.contains(&a.key) { a.read = Some(now); }
        }
    }
}

fn path() -> std::path::PathBuf { config::root().join("logs/notifications.json") }
fn lock() -> std::sync::MutexGuard<'static, Queue> {
    QUEUE.get_or_init(|| {
        let q = std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Mutex::new(q)
    }).lock().unwrap_or_else(|e| e.into_inner())
}
fn save(q: &Queue) -> bool {
    if crate::storage::save(&path(), q).is_ok() { true } else {
        crate::note!("[notifications] écriture impossible, envoi différé");
        false
    }
}
fn now() -> i64 { Utc::now().timestamp() }

pub fn visible_count() -> usize { COUNT.load(Ordering::Relaxed) }
pub fn suspended() -> bool { lock().paused_until > now() }
pub fn suspend(hour: bool) {
    let mut q = lock();
    q.paused_until = if hour { now() + 3600 } else { 0 };
    q.deferred = None;
    if hour { q.visible = false; COUNT.store(0, Ordering::Relaxed); }
    save(&q);
}
pub fn lines() -> Vec<String> {
    let t = now();
    lock().entries(t, false).iter().map(|a| a.label(t)).collect()
}

/// Le délai part de la demande, pas de la fin de la réponse du modèle.
fn deadline(args: &serde_json::Value, requested: i64) -> anyhow::Result<i64> {
    match (args.get("delay_seconds"), args.get("at")) {
        (Some(value), None) => {
            let delay = value.as_i64().filter(|s| (1..=366 * DAY).contains(s))
                .ok_or_else(|| anyhow::anyhow!("délai invalide : secondes entières positives attendues"))?;
            Ok(requested + delay)
        }
        (None, Some(value)) => {
            let date = chrono::DateTime::parse_from_rfc3339(value.as_str().unwrap_or_default())
                .map_err(|_| anyhow::anyhow!("date invalide : heure et décalage explicites requis"))?;
            Ok(date.timestamp())
        }
        _ => anyhow::bail!("donne soit delay_seconds soit at, pas les deux"),
    }
}

pub(crate) fn set_reminder(args: &serde_json::Value, requested: i64) -> anyhow::Result<String> {
    let mut q = lock();
    anyhow::ensure!(config::get().notifications.enabled, "Notifications désactivées : aucun rappel programmé. Activer Réglages → Notifications. Ne pas utiliser l'agenda en remplacement.");
    let due = deadline(args, requested)?;
    let label = args["message"].as_str().unwrap_or_default();
    let added = q.schedule(requested, due, label)?;
    if added && !save(&q) {
        q.alerts.pop();
        anyhow::bail!("écriture impossible, rappel non programmé");
    }
    let local = chrono::DateTime::from_timestamp(due, 0).expect("échéance bornée").with_timezone(&Local);
    let status = if added { "programmé" } else { "déjà programmé" };
    let paused = if q.paused_until > due { " Notifications suspendues : diffusion à la reprise." } else { "" };
    crate::note!("[notifications] rappel local : {status} (échéance UTC {due})");
    Ok(format!("Rappel local {status} pour le {}. Aucun événement d'agenda.{}", local.format("%d/%m/%Y à %H:%M:%S"), paused))
}

pub fn mission(id: &str, run: i64, kind: Kind) {
    let cfg = config::get();
    if !cfg.notifications.enabled || !cfg.notifications.missions { return; }
    let mut q = lock();
    let t = now();
    if q.add(format!("{id}:{run}"), kind, t, t + DAY) {
        save(&q);
        crate::note!("[notifications] mission : en attente ({kind:?})");
    }
}

pub fn agenda_sync(known: &[String], complete: bool, due: Vec<(String, i64)>) {
    let cfg = config::get();
    if !cfg.notifications.enabled || !cfg.notifications.agenda { return; }
    let mut q = lock();
    let initial = q.alerts.len();
    let changed = !due.is_empty();
    q.sync(now(), known, complete, due);
    if changed || initial != q.alerts.len() {
        save(&q);
        crate::note!("[notifications] agenda : échéances actualisées (liste complète : {complete})");
    }
}

pub fn configure(cfg: &Notifications) {
    let mut q = lock();
    q.visible = false;
    q.deferred = None;
    COUNT.store(0, Ordering::Relaxed);
    let reset = !cfg.enabled && q.paused_until != 0;
    if reset { q.paused_until = 0; }
    if q.clean(now(), cfg) || reset { save(&q); }
    for a in &mut q.alerts { if a.kind == Kind::Agenda { a.confirmed = false; } }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sound { Play, Busy, Quiet, Night, Off }

impl Sound {
    fn reason(self) -> &'static str {
        match self {
            Sound::Play => "groupé",
            Sound::Busy => "conversation en cours",
            Sound::Quiet => "Windows silencieux ou état incertain",
            Sound::Night => "silence nocturne",
            Sound::Off => "désactivé",
        }
    }
}

fn sound_policy(hour: u32, cfg: &Notifications, busy: bool, windows: bool) -> Sound {
    if !cfg.sound { Sound::Off }
    else if !(8..22).contains(&hour) && !cfg.night_sound { Sound::Night }
    else if !windows { Sound::Quiet }
    else if busy { Sound::Busy }
    else { Sound::Play }
}

/// Tick du consommateur unique, sans appel au modèle, au micro ou à la voix.
pub fn tick(busy: bool, discontinuity: bool, voice: &crate::voice::Voice) -> bool {
    let cfg = config::get();
    if !cfg.notifications.enabled { return false; }
    let unlocked = crate::hud::session_unlocked();
    let mut q = lock();
    let t = now();
    let dirty = q.clean(t, &cfg.notifications);
    let was_visible = q.visible;
    // Lors d'une reprise, attendre une lecture de la source avant toute bulle.
    let revalidate = (discontinuity || (!was_visible && unlocked && q.paused_until <= t))
        && q.alerts.iter().any(|a| a.kind == Kind::Agenda && a.read.is_none());
    if revalidate {
        for a in &mut q.alerts { if a.kind == Kind::Agenda { a.confirmed = false; } }
    }
    let pending = q.visible && q.deferred.is_some() || q.alerts.iter().any(|a| a.shown.is_none() && a.current(t));
    let policy = sound_policy(Local::now().hour(), &cfg.notifications, busy,
        pending && unlocked && crate::hud::sound_allowed());
    let before = q.clone();
    let notice = q.reserve(t, unlocked, policy == Sound::Play);
    let deferred = q.deferred_chime(t, notice.is_some(), policy);
    COUNT.store(q.entries(t, false).len(), Ordering::Relaxed);
    if (dirty || notice.is_some() || deferred) && !save(&q) {
        *q = before;
        return revalidate;
    }
    drop(q);
    // La bulle est toujours silencieuse. Un refus par le Shell ne peut pas
    // supprimer le son local, et une bulle acceptée ne le double pas.
    if deferred || notice.is_some_and(|(_, beep)| beep) {
        voice.notification_chime();
    }
    if let Some((count, beep)) = notice {
        let accepted = crate::hud::notify_count(count);
        let reason = if beep { "en file audio" } else { policy.reason() };
        crate::note!("[notifications] Windows : accepté={accepted}, bip local : {reason}");
    } else if deferred {
        crate::note!("[notifications] bip local différé : en file audio");
    }
    revalidate
}

pub struct Reading {
    keys: Vec<String>,
    pub text: String,
}

fn summary(q: &Queue, t: i64) -> Option<Reading> {
    let items = q.entries(t, false);
    if items.is_empty() { return None; }
    let keys = items.iter().map(|a| a.key.clone()).collect();
    let mut parts = Vec::new();
    for a in items.iter().filter(|a| matches!(a.kind, Kind::Agenda | Kind::Reminder)) { parts.push(a.label(t)); }
    if items.len() <= 4 {
        for a in items.iter().filter(|a| !matches!(a.kind, Kind::Agenda | Kind::Reminder)) { parts.push(a.label(t)); }
    } else {
        for (kind, one, many) in [
            (Kind::Blocked, "mission bloquée", "missions bloquées"),
            (Kind::Failed, "mission en échec", "missions en échec"),
            (Kind::Done, "mission terminée", "missions terminées"),
            (Kind::Update, "message de mission", "messages de missions"),
        ] {
            let n = items.iter().filter(|a| a.kind == kind).count();
            if n > 0 { parts.push(format!("{n} {}", if n == 1 { one } else { many })); }
        }
    }
    Some(Reading { keys, text: format!("{}.", parts.join(". ")) })
}

pub fn read() -> Option<Reading> {
    if !config::get().notifications.enabled || !crate::hud::session_unlocked() { return None; }
    summary(&lock(), now())
}

pub fn finish(reading: Reading) {
    let mut q = lock();
    let t = now();
    q.acknowledge(&reading.keys, t);
    COUNT.store(q.entries(t, false).len(), Ordering::Relaxed);
    save(&q);
}
pub fn mark_all_read() { if let Some(batch) = read() { finish(batch); } }

/// Données minimales pour « détail de la deuxième », jamais de contenu privé.
pub fn index() -> String {
    let q = lock();
    let t = now();
    let mut out = String::new();
    for (last, heading) in [(false, "Non lues"), (true, "Dernière consultation")] {
        if last && !q.alerts.iter().any(|a| a.read.is_some()) { continue; }
        for (i, a) in q.entries(t, last).iter().enumerate() {
            out.push_str(&format!("{heading} {} : {}.\n", i + 1, a.label(t)));
        }
    }
    if out.is_empty() { "Aucune notification disponible.".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enabled() -> Notifications { Notifications { enabled: true, ..Default::default() } }

    #[test]
    fn two_minutes_means_120_seconds_even_after_restart_and_without_agenda() {
        let t = 1_798_000_000;
        let due = deadline(&serde_json::json!({"delay_seconds":120}), t).unwrap();
        assert_eq!(due, t+120);
        let mut q = Queue::default();
        assert!(q.schedule(t,due,"Vérifier le café").unwrap());
        assert!(!q.schedule(t,due,"Vérifier le café").unwrap());
        let cfg = Notifications { enabled: true, agenda: false, missions: false, ..Default::default() };
        q.clean(t+10,&cfg);
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        q.sync(t+60,&[],true,vec![]);
        assert_eq!(q.reserve(due-1,true,true),None);
        assert!(summary(&q,due-1).is_none());
        assert_eq!(q.reserve(due,true,true),Some((1,true)));
        assert_eq!(q.reserve(due+1,true,true),None);
        let batch = summary(&q,due+1).unwrap();
        assert_eq!(batch.text,"Rappel : Vérifier le café.");
        q.acknowledge(&batch.keys,due+2);
        assert!(summary(&q,due+2).is_none());
    }

    #[test]
    fn reminder_handles_pause_recent_missions_and_invalid_dates() {
        let mut q = Queue::default();
        let due = deadline(&serde_json::json!({"at":"2026-12-12T04:46:00+01:00"}),0).unwrap();
        let t = due - 120;
        q.schedule(t,due,"").unwrap();
        for i in 0..5 { q.add(format!("s{i}:1"), Kind::Done, t, t+DAY); }
        q.paused_until = due+20;
        assert_eq!(q.reserve(due,true,true),None);
        assert_eq!(q.reserve(due+20,true,true),Some((6,true)));
        assert!(summary(&q,due+20).unwrap().text.contains("heure de ton rappel"));
        assert!(q.clean(due+DAY,&enabled()));
        assert!(q.alerts.is_empty());
        assert!(deadline(&serde_json::json!({"delay_seconds":-1}),t).is_err());
        assert!(deadline(&serde_json::json!({"delay_seconds":120,"at":"invalide"}),t).is_err());
        assert!(deadline(&serde_json::json!({"at":"2026-12-12T04:46:00"}),t).is_err());
        assert!(q.schedule(t,t-1,"avant").is_err());
    }

    #[test]
    fn chime_deferred_until_idle_only_for_still_unread_batch() {
        let mut q = Queue::default();
        q.add("s2:2".into(),Kind::Done,100,100+DAY);
        assert_eq!(q.reserve(105,true,false),Some((1,false)));
        assert!(!q.deferred_chime(105,true,Sound::Busy));
        let mut already_read = q.clone();
        already_read.acknowledge(&["s2:2".into()],106);
        assert!(!already_read.deferred_chime(107,false,Sound::Play));
        assert!(q.deferred_chime(107,false,Sound::Play));
        assert!(!q.deferred_chime(108,false,Sound::Play));
        assert!(q.add("s2:3".into(), Kind::Done,157,157+DAY));
        assert_eq!(q.reserve(162,true,true),Some((2,true)));
    }

    #[test]
    fn grouped_once_even_after_restart_and_resume_is_new() {
        let mut q = Queue::default();
        for (i,k) in [Kind::Done, Kind::Failed, Kind::Blocked].into_iter().enumerate() {
            assert!(q.add(format!("s{i}:1"), k, 100+i as i64, 100+DAY));
            assert!(!q.add(format!("s{i}:1"), k, 104, 100+DAY));
        }
        assert_eq!(q.reserve(104,true,true),None);
        assert_eq!(q.reserve(105,true,true),Some((3,true)));
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert_eq!(q.reserve(106,true,true),None);
        let interrupted = summary(&q,106).unwrap();
        assert!(interrupted.text.contains("bloquée"));
        assert_eq!(summary(&q,106).unwrap().keys.len(),3);
        assert!(q.add("s2:2".into(),Kind::Done,107,107+DAY));
        q.acknowledge(&interrupted.keys,110);
        assert_eq!(q.reserve(112,true,true),Some((1,true)));
        assert_eq!(q.entries(112,true).len(),3);
        assert_eq!(q.entries(112,false)[0].key,"s2:2");
        q.clean(DAY+108,&enabled());
        assert_eq!(q.alerts.len(),3);
        q.clean(DAY*7+111,&enabled());
        assert!(q.alerts.is_empty());
    }

    #[test]
    fn silence_lock_pause_and_disabled_sources() {
        let mut q = Queue::default();
        q.add("s1:1".into(),Kind::Done,100,100+DAY);
        assert_eq!(q.reserve(110,false,true),None);
        assert!(summary(&q,110).is_none());
        q.paused_until = 200;
        assert_eq!(q.reserve(120,true,true),None);
        let mut cfg = enabled();
        assert_eq!(sound_policy(3,&cfg,false,true), Sound::Night);
        assert_eq!(sound_policy(22,&cfg,false,true), Sound::Night);
        assert_eq!(sound_policy(8,&cfg,false,true), Sound::Play);
        cfg.night_sound = true;
        assert_eq!(sound_policy(4,&cfg,false,true), Sound::Play);
        assert_ne!(sound_policy(4,&cfg,true,true), Sound::Play);
        assert_ne!(sound_policy(4,&cfg,false,false), Sound::Play);
        cfg.sound = false;
        assert_ne!(sound_policy(4,&cfg,false,true), Sound::Play);
        assert_eq!(q.reserve(200,true,false),Some((1,false)));
        assert!(q.clean(201,&Notifications::default()));
        assert!(q.alerts.is_empty());
    }

    #[test]
    fn calendar_priority_revalidation_moved_and_expired() {
        let mut q = Queue::default();
        let key = "agenda:opaque".to_string();
        q.add("s4:1".into(),Kind::Done,100,100+DAY);
        q.sync(100,&[key.clone()],true,vec![(key.clone(),700)]);
        assert_eq!(q.reserve(100,true,false),Some((2,false)));
        assert!(summary(&q,100).unwrap().text.starts_with("Rendez-vous dans 10 minutes"));
        let mut q: Queue = serde_json::from_slice(&serde_json::to_vec(&q).unwrap()).unwrap();
        assert_eq!(q.reserve(460,true,true),None);
        assert!(!summary(&q,460).unwrap().text.contains("Rendez-vous"));
        q.sync(460,&[key],true,vec![]);
        assert!(summary(&q,460).unwrap().text.starts_with("Rendez-vous dans 4 minutes"));
        q.sync(461,&[],false,vec![]);
        assert_eq!(q.entries(461,false).len(),2);
        assert_eq!(q.entries(700,false).len(),1);
        q.sync(462,&[],true,vec![]);
        assert_eq!(q.entries(462,false).len(),1);
    }
}
