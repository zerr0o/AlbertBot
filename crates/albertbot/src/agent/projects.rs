//! Une note par projet et contexte. Ni extraction des conversations ni outil du modèle.
use super::{Ctx, LatencyLog, PROJECTS_FILE, tr};
use crate::{confirm, storage, tr_fmt};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, io::{ErrorKind, Read}, path::Path};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Note {
    project: String,
    scope: String,
    decision: String,
    next: String,
    saved_at: i64,
}

impl Note {
    fn label(&self) -> String {
        format!("{} {} {}", self.project, tr("pour", "for"), self.scope)
    }

    fn summary(&self) -> String {
        tr_fmt!("{}. Décision : {}. Suite : {}.", "{}. Decision: {}. Next: {}.", self.label(), self.decision, self.next)
    }

    fn valid(&self) -> bool {
        let fields = [&self.project, &self.scope, &self.decision, &self.next];
        fields.iter().all(|s| !s.trim().is_empty() && safe(s))
            && fields.iter().map(|s| s.chars().count()).sum::<usize>() <= 84
            && self.project.chars().count() + self.scope.chars().count() <= 42
            && chrono::DateTime::from_timestamp(self.saved_at, 0).is_some()
    }
}

pub(super) fn safe(text: &str) -> bool {
    let lower = text.to_lowercase();
    confirm::safe_text(text) && !["data:image/", "password", "mot de passe", "api key", "clé api", "api_key",
        "bearer ", "computer_use", "allowed_dirs", "always allow", "toujours autoriser"]
        .iter().any(|key| lower.contains(key))
}

fn load(path: &Path) -> Result<Vec<Note>> {
    storage::check_erase_path(path)?;
    let file = match fs::File::open(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        other => other?,
    };
    let mut bytes = vec![];
    file.take(1_048_577).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1_048_576);
    let notes: Vec<Note> = serde_json::from_slice(&bytes)?;
    let mut keys = std::collections::HashSet::new();
    ensure!(notes.len() <= 256 && notes.iter().all(|n| {
        n.valid() && keys.insert((n.project.to_lowercase(), n.scope.to_lowercase()))
    }));
    Ok(notes)
}

#[derive(Clone, Copy, PartialEq)]
enum Action { Recall, Save, Change, Forget }
use Action::*;

fn separator(c: char) -> bool { c.is_whitespace() || ",.;:!?…".contains(c) }

// Ne normaliser que les mots de commande, pas les valeurs dictées.
pub(super) fn after<'a>(s: &'a str, phrase: &str) -> Option<&'a str> {
    let mut rest = s;
    for word in phrase.split_whitespace() {
        let (head, tail) = rest.split_once(separator).unwrap_or((rest, ""));
        if head.to_lowercase() != word { return None; }
        rest = tail.trim_start_matches(separator);
    }
    Some(rest)
}

pub(super) fn split<'a>(s: &'a str, tag: &str) -> Option<(&'a str, &'a str)> {
    s.match_indices(separator).find_map(|(i, sep)| {
        let tail = after(&s[i + sep.len()..], tag)?;
        Some((s[..i].trim_end_matches(separator), tail))
    })
}

pub(super) fn request(text: &str) -> &str {
    let s = text.trim().trim_end_matches(separator);
    let s = after(s, "hey").or_else(|| after(s, "euh")).unwrap_or(s);
    let s = after(s, "albert").unwrap_or(s);
    after(s, "please").unwrap_or(s)
}

fn command(text: &str) -> Option<(Action, &str)> {
    let s = request(text);
    for (action, phrase) in [
        (Save, tr("retiens le projet", "remember project")),
        (Change, tr("corrige le projet", "correct project")),
        (Forget, tr("oublie le projet", "forget project")),
        (Recall, tr("on en était où", "where were we")),
        (Recall, tr("on en etait ou", "where did we leave off")),
        (Recall, tr("on en était ou", "where we left off")),
    ] {
        if let Some(mut tail) = after(s, phrase) {
            if action == Recall {
                tail = after(tail, tr("sur", "on")).or_else(|| after(tail, tr("pour", "with"))).unwrap_or(tail);
                tail = after(tail, tr("le projet", "project")).unwrap_or(tail);
            }
            return Some((action, tail));
        }
    }
    None
}

pub(super) fn answer(text: &str, ctx: &Ctx, lat: &LatencyLog) -> Option<String> {
    let (action, query) = command(text)?;
    let path = lat.path().with_file_name(PROJECTS_FILE);
    Some(run(action, query, ctx, &path).unwrap_or_else(|_| tr(
        "Mémoire projet inaccessible ou invalide. Aucune modification.",
        "Project memory is unavailable or invalid. Nothing changed.").into()))
}

fn run(action: Action, query: &str, ctx: &Ctx, path: &Path) -> Result<String> {
    let help = tr("Dicte une note courte sans secret : Retiens le projet Atlas, décision bleu, suite tester.",
                  "Use a short note without secrets: Remember project Atlas, decision blue, next test.");
    if query.len() > 1024 || !safe(query) { return Ok(help.into()); }
    let (label, decision, next) = if matches!(action, Save | Change) {
        let Some((label, rest)) = split(query, tr("décision", "decision")).or_else(|| split(query, "decision")) else { return Ok(help.into()) };
        let Some((decision, next)) = split(rest, tr("prochaine étape", "next step")).or_else(|| split(rest, tr("suite", "next"))) else { return Ok(help.into()) };
        (label, decision, next)
    } else { (query, "", "") };
    let (project, scope) = split(label, tr("pour", "for")).map_or((label, None), |(p, s)| (p, Some(s)));
    if (action != Recall && project.is_empty()) || scope == Some("") { return Ok(help.into()); }
    let mut notes = load(path)?;
    let key = project.to_lowercase();
    let area = scope.map(str::to_lowercase);
    let mut found = notes.iter().enumerate().filter(|(_, n)| {
        (key.is_empty() || n.project.to_lowercase() == key) && area.as_ref().is_none_or(|a| n.scope.to_lowercase() == *a)
    });
    let first = found.next();
    if let (Some((_, a)), Some((_, b))) = (first, found.next()) {
        if found.next().is_some() {
            return Ok(tr("Plusieurs projets correspondent. Répète la commande avec le nom et le contexte.",
                         "Several projects match. Repeat the command with the name and context.").into());
        }
        return voiced(tr_fmt!("Précise le projet : {} ou {} ?", "Which project: {} or {}?", a.label(), b.label()));
    }
    if action != Save && first.is_none() {
        return Ok(tr("Aucune note pour ce projet.", "No note for this project.").into());
    }
    if action == Recall {
        let (_, note) = first.unwrap();
        let date = chrono::DateTime::from_timestamp(note.saved_at, 0).unwrap().with_timezone(&chrono::Local);
        let when = date.format(tr("%d/%m/%Y à %H:%M", "%Y-%m-%d at %H:%M"));
        return voiced(tr_fmt!("{} Source : ta note du {when}.", "{} Source: your note from {when}.", note.summary()));
    }
    let answer = if action == Forget {
        notes.remove(first.unwrap().0);
        tr("Note oubliée.", "Note forgotten.")
    } else {
        if action == Save && first.is_some() {
            return Ok(tr("Note existante. Dis « Corrige le projet » pour la remplacer.", "Note already saved. Say “Correct project” to replace it.").into());
        }
        let (name, scope) = match first {
            Some((_, n)) => (n.project.clone(), n.scope.clone()),
            None => (project.into(), scope.unwrap_or(tr("général", "general")).into()),
        };
        let note = Note { project: name, scope, decision: decision.into(), next: next.into(), saved_at: chrono::Utc::now().timestamp() };
        if !note.valid() { return Ok(help.into()); }
        if let Some((i, _)) = first { notes[i] = note; } else {
            if notes.len() == 256 {
                return Ok(tr("Mémoire pleine. Oublie un projet avant de réessayer.", "Memory full. Forget a project before trying again.").into());
            }
            notes.push(note);
        }
        tr("Note enregistrée.", "Note saved.")
    };
    ensure!(!ctx.stopped());
    storage::save(path, &notes)?;
    Ok(answer.into())
}

/// Voix distante : n'envoyer le texte, déjà filtré par `safe`, qu'à une origine valide sans identifiants.
fn voiced(text: String) -> Result<String> {
    let cfg = crate::config::get();
    ensure!(cfg.voice.provider != "api" || super::llm::origin(cfg.voice.api_base_url.trim()).is_some());
    Ok(text)
}
