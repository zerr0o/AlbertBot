//! Rappels locaux déjà programmés : liste paginée, modification et
//! suppression par identifiant listé. Jamais l'agenda, jamais de création implicite.
use super::{deadline, save, set_reminder, tl, Kind, Queue, DAY};
use crate::i18n::Language;
use crate::mission_report::safe_line;
use anyhow::{bail, ensure};
use serde_json::{json, Value};
use std::sync::Mutex;

const PAGE: usize = 10;

pub(crate) fn reminder(args: &Value, requested: i64, listed: &Mutex<Vec<String>>) -> anyhow::Result<String> {
    let lang = crate::i18n::language();
    let action = check(args, lang)?;
    if action == "create" { return set_reminder(args, requested); }
    let enabled = crate::config::get().notifications.enabled;
    let mut listed = listed.lock().unwrap_or_else(|e| e.into_inner());
    let mut q = super::lock();
    manage(&mut q, action, args, requested, super::now(), &mut listed, lang, enabled, save)
}

/// Tout champ hors contrat est refusé, au lieu d'être ignoré.
fn check(args: &Value, lang: Language) -> anyhow::Result<&'static str> {
    let fields = args.as_object().ok_or_else(|| anyhow::anyhow!("{}", tl(lang, "paramètres de rappel invalides", "invalid reminder parameters")))?;
    let (action, allowed): (&'static str, &[&str]) = match fields.get("action").and_then(Value::as_str) {
        Some("create") => ("create", &["message", "at", "delay_seconds"][..]),
        Some("list") => ("list", &["offset"][..]),
        Some("update") => ("update", &["id", "message", "at", "delay_seconds", "shift_seconds"][..]),
        Some("delete") => ("delete", &["id"][..]),
        _ => bail!("{}", tl(lang, "action obligatoire : create, list, update ou delete", "action required: create, list, update or delete")),
    };
    if let Some(k) = fields.keys().find(|k| *k != "action" && !allowed.contains(&k.as_str())) {
        bail!("{} {action} : {}", tl(lang, "champ non accepté pour", "field not accepted for"), safe_line(k, 40));
    }
    ensure!(fields.get("message").is_none_or(Value::is_string), "{}", tl(lang, "message : texte attendu", "message: text expected"));
    Ok(action)
}

/// Identifiant court dérivé de la clé et du texte : il change à chaque modification.
fn short_id(key: &str, message: &str) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(format!("{key}\n{message}").as_bytes()))[..8].to_string()
}

fn local(due: i64) -> Option<chrono::DateTime<chrono::Local>> {
    chrono::DateTime::from_timestamp(due, 0).map(|d| d.with_timezone(&chrono::Local))
}

#[allow(clippy::too_many_arguments)]
fn manage(q: &mut Queue, action: &str, args: &Value, requested: i64, now: i64, listed: &mut Vec<String>,
    lang: Language, enabled: bool, save: impl Fn(&Queue) -> bool) -> anyhow::Result<String> {
    // Rappels locaux futurs seulement : ni agenda, ni surveillance, ni mission.
    let mut items: Vec<(String, usize)> = q.alerts.iter().enumerate()
        .filter(|(_, a)| a.kind == Kind::Reminder && a.key.starts_with("local:") && a.due > now && a.read.is_none() && a.shown.is_none())
        .map(|(i, a)| (short_id(&a.key, &a.message), i)).collect();
    items.sort_by_key(|(_, i)| (q.alerts[*i].due, q.alerts[*i].key.clone()));
    if action == "list" {
        let offset = match args.get("offset") {
            None => 0,
            Some(v) => v.as_u64().ok_or_else(|| anyhow::anyhow!("{}", tl(lang, "offset : entier positif ou nul attendu", "offset: non-negative integer expected")))? as usize,
        };
        let page: Vec<_> = items.iter().skip(offset).take(PAGE).map(|(id, i)| {
            let a = &q.alerts[*i];
            json!({"id": id, "at": local(a.due).map(|d| d.format("%Y-%m-%dT%H:%M:%S%:z").to_string()),
                "message": safe_line(&a.message, 180)})
        }).collect();
        *listed = items.iter().skip(offset).take(PAGE).map(|(id, _)| id.clone()).collect();
        return Ok(json!({"reminders": page, "total": items.len(),
            "next_offset": offset.checked_add(PAGE).filter(|&n| n < items.len()),
            "note": tl(lang, "Rappels locaux d'Albert, pas des événements d'agenda.", "Albert local reminders, not calendar events.")}).to_string());
    }
    let id = args.get("id").and_then(Value::as_str).unwrap_or_default();
    ensure!(!id.is_empty() && listed.iter().any(|l| l == id), "{}", tl(lang,
        "id inconnu : lister les rappels puis reprendre un id exact de la dernière liste.",
        "unknown id: list reminders, then use an exact id from the latest list."));
    let index = match items.iter().filter(|(i, _)| i == id).map(|(_, i)| *i).collect::<Vec<_>>()[..] {
        [i] => i,
        [] => bail!("{}", tl(lang, "rappel modifié, échu ou supprimé depuis la liste : lister à nouveau. Rien n'a changé.",
            "reminder changed, due or deleted since the list: list again. Nothing changed.")),
        _ => bail!("{}", tl(lang, "id ambigu : lister à nouveau. Rien n'a changé.", "ambiguous id: list again. Nothing changed.")),
    };
    let backup = q.alerts.clone();
    let old = q.alerts.remove(index);
    let result = if action == "delete" { Ok(None) } else { update(q, &old, args, requested, lang, enabled).map(Some) }
        .and_then(|due| if due.is_some_and(|d| d <= now) {
            bail!("{}", tl(lang, "Échéance passée, rappel inchangé.", "Time has passed, reminder unchanged."))
        } else if save(q) { Ok(due) } else {
            bail!("{}", tl(lang, "écriture impossible, rappel inchangé", "write failed, reminder unchanged"))
        });
    let due = match result {
        Ok(due) => due,
        Err(e) => { q.alerts = backup; return Err(e); }
    };
    listed.retain(|l| l != id);
    let paused = due.is_some_and(|d| q.paused_until > d);
    let paused = if paused { tl(lang, " Notifications suspendues : diffusion à la reprise.", " Notifications paused: delivered when they resume.") } else { "" };
    Ok(match (due.and_then(local), lang) {
        (None, Language::Fr) => "Rappel local supprimé. Aucun événement d'agenda modifié.".into(),
        (None, Language::En) => "Local reminder deleted. No calendar event changed.".into(),
        (Some(d), Language::Fr) => format!("Rappel local modifié pour le {}. Aucun événement d'agenda.{paused}", d.format("%d/%m/%Y à %H:%M:%S")),
        (Some(d), Language::En) => format!("Local reminder updated for {}. No calendar event.{paused}", d.format("%Y-%m-%d at %H:%M:%S")),
    })
}

/// Remplace l'ancien rappel déjà retiré de la file. Les erreurs laissent le rollback à l'appelant.
fn update(q: &mut Queue, old: &super::Alert, args: &Value, requested: i64, lang: Language, enabled: bool) -> anyhow::Result<i64> {
    ensure!(enabled, "{}", tl(lang,
        "Notifications désactivées : rappel inchangé. Activer Réglages → Notifications. Ne pas utiliser l'agenda en remplacement.",
        "Notifications disabled: reminder unchanged. Enable Settings → Notifications. Do not use the calendar instead."));
    let times = ["at", "delay_seconds", "shift_seconds"].iter().filter(|k| args.get(**k).is_some()).count();
    ensure!(times <= 1, "{}", tl(lang, "donne au plus un de at, delay_seconds ou shift_seconds", "give at most one of at, delay_seconds or shift_seconds"));
    ensure!(times == 1 || args.get("message").is_some(), "{}", tl(lang, "rien à modifier : message, at, delay_seconds ou shift_seconds attendu", "nothing to update: message, at, delay_seconds or shift_seconds expected"));
    let due = match args.get("shift_seconds") {
        Some(s) => old.due + s.as_i64().filter(|s| *s != 0 && s.unsigned_abs() <= (366 * DAY) as u64)
            .ok_or_else(|| anyhow::anyhow!("{}", tl(lang, "décalage invalide : secondes entières non nulles attendues", "invalid shift: non-zero whole seconds expected")))?,
        None if times == 1 => deadline(args, requested)?,
        None => old.due,
    };
    let label = args.get("message").and_then(Value::as_str).unwrap_or(&old.message);
    ensure!(due != old.due || label.split_whitespace().collect::<Vec<_>>().join(" ") != old.message, "{}",
        tl(lang, "aucune modification : rappel identique", "no change: identical reminder"));
    ensure!(q.schedule(requested, due, label)?, "{}", tl(lang, "un rappel identique existe déjà : rien n'a changé", "an identical reminder already exists: nothing changed"));
    Ok(due)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: i64 = 1_798_000_000;

    fn run(q: &mut Queue, args: Value, listed: &mut Vec<String>) -> anyhow::Result<String> {
        let action = check(&args, Language::Fr)?;
        manage(q, action, &args, T, T, listed, Language::Fr, true, |_| true)
    }

    fn page(q: &mut Queue, offset: usize, listed: &mut Vec<String>) -> Value {
        serde_json::from_str(&run(q, json!({"action":"list","offset":offset}), listed).unwrap()).unwrap()
    }

    fn sample() -> Queue {
        let mut q = Queue::default();
        q.schedule(T - 100, T - 10, "Échu").unwrap();
        for i in 0..12 { q.schedule(T, T + 1000 - i * 10, &format!("Rappel {i}")).unwrap(); }
        q.add("agenda:rdv".into(), Kind::Agenda, T, T + 500);
        q.add("watch:1:x".into(), Kind::Reminder, T + 10, T + DAY);
        q.add("s1:1".into(), Kind::Done, T, T + DAY);
        q
    }

    #[test]
    fn list_is_local_sorted_paginated_and_non_destructive() {
        let mut q = sample();
        let before = serde_json::to_string(&q).unwrap();
        let mut listed = vec!["ancien".to_string()];
        let first = manage(&mut q, "list", &json!({"action":"list"}), T, T, &mut listed, Language::Fr, true, |_| panic!("aucune écriture")).unwrap();
        let first: Value = serde_json::from_str(&first).unwrap();
        assert_eq!(serde_json::to_string(&q).unwrap(), before);
        let items = first["reminders"].as_array().unwrap();
        assert_eq!((items.len(), first["total"].as_u64(), first["next_offset"].as_u64()), (10, Some(12), Some(10)));
        assert_eq!(items[0]["message"], "Rappel 11");
        assert!(items[0]["at"].as_str().unwrap().contains('T'));
        assert_eq!(listed, items.iter().map(|i| i["id"].as_str().unwrap()).collect::<Vec<_>>());
        let text = first.to_string();
        assert!(!text.contains("Échu") && !text.contains("agenda:") && !text.contains("watch") && !text.contains("s1"));
        let second = page(&mut q, 10, &mut listed);
        assert_eq!(second["reminders"].as_array().unwrap().len(), 2);
        assert!(second["next_offset"].is_null() && listed.len() == 2);
        assert!(page(&mut q, 50, &mut listed)["reminders"].as_array().unwrap().is_empty() && listed.is_empty());
        assert_eq!(serde_json::to_string(&q).unwrap(), before);
    }

    #[test]
    fn update_and_delete_need_an_exact_listed_id_and_never_create() {
        let mut q = sample();
        let mut listed = Vec::new();
        let id = short_id(&q.alerts[12].key, "Rappel 11");
        assert!(run(&mut q, json!({"action":"delete","id":id}), &mut listed).is_err());
        let ids: Vec<String> = page(&mut q, 0, &mut listed)["reminders"].as_array().unwrap()
            .iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
        assert!(run(&mut q, json!({"action":"delete","id":&ids[0][..6]}), &mut listed).is_err());
        let n = q.alerts.len();
        let out = run(&mut q, json!({"action":"update","id":ids[0],"message":"Appeler Léa"}), &mut listed).unwrap();
        assert!(out.contains("modifié") && out.contains("agenda"));
        assert_eq!(q.alerts.len(), n);
        assert!(q.alerts.iter().any(|a| a.message == "Appeler Léa" && a.due == T + 890));
        // Ancien id périmé, même réinjecté dans la liste : aucun effet.
        let before = serde_json::to_string(&q).unwrap();
        assert!(run(&mut q, json!({"action":"update","id":ids[0],"message":"Autre"}), &mut listed).is_err());
        listed.push(ids[0].clone());
        let err = run(&mut q, json!({"action":"delete","id":ids[0]}), &mut listed).unwrap_err();
        assert!(err.to_string().contains("lister à nouveau"));
        assert_eq!(serde_json::to_string(&q).unwrap(), before);
        assert!(run(&mut q, json!({"action":"delete","id":ids[1]}), &mut listed).unwrap().contains("supprimé"));
        assert_eq!(q.alerts.len(), n - 1);
        // Casse seule : la clé reste, l'id change quand même.
        let new = page(&mut q, 0, &mut listed)["reminders"][0]["id"].as_str().unwrap().to_string();
        run(&mut q, json!({"action":"update","id":new,"message":"appeler léa"}), &mut listed).unwrap();
        assert_ne!(page(&mut q, 0, &mut listed)["reminders"][0]["id"], new.as_str());
    }

    #[test]
    fn time_changes_follow_request_or_old_due() {
        let mut q = Queue::default();
        q.schedule(T, T + 600, "Café").unwrap();
        let mut listed = Vec::new();
        let id = |q: &mut Queue, l: &mut Vec<String>| page(q, 0, l)["reminders"][0]["id"].as_str().unwrap().to_string();
        let i = id(&mut q, &mut listed);
        run(&mut q, json!({"action":"update","id":i,"shift_seconds":-300}), &mut listed).unwrap();
        assert_eq!(q.alerts[0].due, T + 300);
        let i = id(&mut q, &mut listed);
        run(&mut q, json!({"action":"update","id":i,"delay_seconds":120}), &mut listed).unwrap();
        assert_eq!((q.alerts[0].due, q.alerts[0].message.as_str()), (T + 120, "Café"));
        let i = id(&mut q, &mut listed);
        let at = chrono::DateTime::from_timestamp(T + 7200, 0).unwrap().to_rfc3339();
        run(&mut q, json!({"action":"update","id":i,"at":at}), &mut listed).unwrap();
        assert_eq!(q.alerts[0].due, T + 7200);
        let i = id(&mut q, &mut listed);
        let before = serde_json::to_string(&q).unwrap();
        for bad in [json!({"shift_seconds":-7200}), json!({"shift_seconds":0}), json!({"shift_seconds":1.5}),
            json!({"delay_seconds":0}), json!({"at":"2026-12-12T04:46:00"}), json!({"at":at, "shift_seconds":60}),
            json!({}), json!({"message":"  Café "})] {
            let mut args = bad.clone();
            args["action"] = json!("update");
            args["id"] = json!(i);
            assert!(run(&mut q, args, &mut listed).is_err(), "{bad}");
        }
        assert_eq!(serde_json::to_string(&q).unwrap(), before);
        assert!(listed.contains(&i));
    }

    #[test]
    fn strict_fields_and_no_calendar_confusion() {
        for bad in [json!({}), json!([]), json!({"message":"x"}), json!({"action":"agenda"}),
            json!({"action":"create","message":"x","delay_seconds":60,"calendar_id":"c"}),
            json!({"action":"create","message":5,"delay_seconds":60}),
            json!({"action":"list","id":"a"}), json!({"action":"delete","id":"a","message":"x"}),
            json!({"action":"update","id":"a","end":"x"}), json!({"action":"update","id":"a","title":"x"})] {
            assert!(check(&bad, Language::En).is_err(), "{bad}");
        }
        let mut q = sample();
        let mut listed = Vec::new();
        assert!(run(&mut q, json!({"action":"list","offset":-1}), &mut listed).is_err());
        assert!(run(&mut q, json!({"action":"list","offset":"1"}), &mut listed).is_err());
        page(&mut q, 0, &mut listed);
        // Un id d'agenda ou de surveillance n'est jamais adressable.
        for key in ["agenda:rdv", "watch:1:x"] {
            listed.push(short_id(key, ""));
            assert!(run(&mut q, json!({"action":"delete","id":short_id(key, "")}), &mut listed).is_err());
        }
        assert!(q.alerts.iter().any(|a| a.key == "agenda:rdv") && q.alerts.iter().any(|a| a.key == "watch:1:x"));
    }

    #[test]
    fn disk_errors_and_duplicates_roll_back_everything() {
        let mut q = Queue::default();
        q.schedule(T, T + 100, "Pain").unwrap();
        q.schedule(T, T + 200, "Pain").unwrap();
        let mut listed = Vec::new();
        let ids: Vec<String> = page(&mut q, 0, &mut listed)["reminders"].as_array().unwrap()
            .iter().map(|i| i["id"].as_str().unwrap().to_string()).collect();
        let before = serde_json::to_string(&q).unwrap();
        let dup = run(&mut q, json!({"action":"update","id":ids[1],"shift_seconds":-100}), &mut listed).unwrap_err();
        assert!(dup.to_string().contains("existe déjà"));
        q.write_blocked = true;
        let path = std::env::temp_dir().join("albert-reminder-test-never-written.json");
        for args in [json!({"action":"delete","id":ids[0]}), json!({"action":"update","id":ids[0],"message":"Lait"})] {
            let action = check(&args, Language::En).unwrap();
            let err = manage(&mut q, action, &args, T, T, &mut listed, Language::En, true, |q| super::super::save_to(q, &path)).unwrap_err();
            assert!(err.to_string().contains("write failed"));
        }
        assert!(!path.exists());
        assert_eq!(serde_json::to_string(&q).unwrap(), before);
        assert_eq!(listed, ids);
        // Notifications coupées : suppression possible, modification refusée.
        q.write_blocked = false;
        let args = json!({"action":"update","id":ids[0],"message":"Lait"});
        assert!(manage(&mut q, "update", &args, T, T, &mut listed, Language::Fr, false, |_| true).is_err());
        assert_eq!(serde_json::to_string(&q).unwrap(), before);
        let args = json!({"action":"delete","id":ids[0]});
        assert!(manage(&mut q, "delete", &args, T, T, &mut listed, Language::En, false, |_| true).unwrap().contains("No calendar event"));
        assert_eq!(listed, [ids[1].clone()]);
    }

    #[test]
    fn old_reminders_without_text_are_listed_and_shifted() {
        let old = format!(r#"{{"alerts":[{{"key":"local:{}:abc","kind":"Reminder","due":{},"expires":{},"shown":null,"read":null}}],"paused_until":0,"last_sound":0}}"#, T + 60, T + 60, T + 60 + DAY);
        let mut q: Queue = serde_json::from_str(&old).unwrap();
        let mut listed = Vec::new();
        let list = page(&mut q, 0, &mut listed);
        assert_eq!(list["reminders"][0]["message"], "");
        let id = list["reminders"][0]["id"].as_str().unwrap();
        run(&mut q, json!({"action":"update","id":id,"shift_seconds":60}), &mut listed).unwrap();
        assert_eq!((q.alerts.len(), q.alerts[0].due, q.alerts[0].message.as_str()), (1, T + 120, ""));
    }
}
