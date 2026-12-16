//! Page « Journal » : derniers événements de `logs/albertbot-latency.jsonl` et
//! envoi d'une demande texte à AlbertBot.
use super::ui::{self, c, Kind};
use super::{field_on, input, line, set, Settings};
use crate::config;
use crate::orchestrator::{Erase, Erased};
use crate::i18n::tr;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};

const MAX_EVENTS: usize = 200;
/// Fin du fichier lue à chaque rafraîchissement : assez pour 200 lignes.
const TAIL_BYTES: u64 = 256 * 1024;
const MAX_VALUE_CHARS: usize = 80;

#[derive(Debug, PartialEq)]
pub struct Event {
    epoch_ms: i64,
    name: String,
    /// Résumé sur une ligne, valeurs abrégées.
    fields: String,
    /// Tous les champs en entier, un par ligne, pour la rangée dépliée.
    full: String,
}

pub struct Journal {
    /// Le plus récent d'abord.
    events: Vec<Event>,
    /// Rangée dépliée, désignée par son horodatage et son nom : la liste est
    /// relue chaque seconde, donc un numéro de rangée ne suffirait pas.
    open: Option<(i64, String)>,
    missing: bool,
    pub(super) confirm: Option<Erase>,
    outcome: Option<(Erase, Erased)>,
    busy: bool,
    pub(super) inject: Entity<InputState>,
}

impl Journal {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            events: Vec::new(),
            open: None,
            missing: false,
            confirm: None,
            outcome: None,
            busy: false,
            inject: field_on(window, cx, tr("Ouvre le bloc-notes", "Open Notepad"), line, |s, ev, _, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    send(s, window, cx);
                }
            }),
        }
    }

    pub fn reload(&mut self) {
        let path = config::root().join("logs").join("albertbot-latency.jsonl");
        match tail(&path) {
            Ok(text) => {
                self.missing = false;
                self.events = text.lines().rev().filter_map(parse_event).take(MAX_EVENTS).collect();
            }
            Err(_) => {
                self.missing = true;
                self.events.clear();
            }
        }
    }
}

/// Fin du fichier, sans la première ligne si elle est coupée.
fn tail(path: &std::path::Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let start = f.metadata()?.len().saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(match (start, text.find('\n')) {
        (s, Some(i)) if s > 0 => text[i + 1..].to_string(),
        _ => text.into_owned(),
    })
}

/// Une ligne JSONL : nom, horodatage et champs restants `clé=valeur`.
pub fn parse_event(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line).ok()?;
    let obj = v.as_object()?;
    let values: Vec<(&String, String)> = obj
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "event" | "epoch_ms" | "t_rel_ms"))
        .map(|(k, v)| match v {
            Value::String(s) => (k, s.clone()),
            other => (k, other.to_string()),
        })
        .collect();
    let full = values.iter().map(|(k, v)| format!("{k} = {v}")).collect::<Vec<_>>().join("\n");
    let fields = values
        .iter()
        .map(|(k, v)| {
            // Une valeur sur plusieurs lignes (sortie de commande) déborderait
            // de sa rangée : tout tient sur une ligne.
            let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
            let short: String = v.chars().take(MAX_VALUE_CHARS).collect();
            let more = if short.len() < v.len() { "…" } else { "" };
            format!("{k}={short}{more}")
        })
        .collect::<Vec<_>>()
        .join(" · ");
    Some(Event {
        epoch_ms: obj.get("epoch_ms")?.as_i64()?,
        name: obj.get("event")?.as_str()?.to_string(),
        fields,
        full,
    })
}

fn clock(epoch_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(epoch_ms)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

/// Soumet le texte à AlbertBot, comme une phrase dictée.
fn send(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let text = s.journal.inject.read(cx).value().trim().to_string();
    if text.is_empty() {
        return;
    }
    s.note = if crate::orchestrator::inject(text.clone()) {
        set(&s.journal.inject, "", window, cx);
        crate::tr_fmt!("Demande en file : « {text} ».", "Request queued: \"{text}\".")
    } else {
        // Garder le brouillon pour le copier avant la relance.
        s.voice.speaker.faults.message().unwrap_or_else(|| tr(
            "AlbertBot n'a pas fini de démarrer.", "AlbertBot has not finished starting."
        )).into()
    };
}

/// Le choix d'effacer n'est ni un réglage persistant ni un appel du modèle.
fn erase(s: &mut Settings, kind: Erase, cx: &mut Context<Settings>) {
    if s.journal.busy || s.journal.confirm.take() != Some(kind) { return; }
    s.journal.busy = true;
    s.journal.outcome = None;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = crate::orchestrator::erase(kind).await;
        let _ = this.update(cx, |s, cx| {
            s.journal.busy = false;
            s.journal.outcome = Some((kind, result));
            s.journal.open = None;
            s.journal.reload();
            s.subagents.reload();
            cx.notify();
        });
    }).detach();
}

fn deletion(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let j = &s.journal;
    if j.busy { return ui::status(MUTED, tr("Effacement en cours…", "Clearing…")); }
    if let Some(kind) = j.confirm {
        let question = match kind {
            Erase::Diagnostics => tr("Effacer les mesures de cette session et les 32 derniers diagnostics ? Les nouvelles mesures continueront.",
                "Clear this session’s metrics and the last 32 diagnostics? New metrics will still be recorded."),
            Erase::History => tr("Effacer la conversation, les tours, les captures archivées, les missions, leurs alertes et les processus terminés ? Les processus actifs, rappels, événements, fichiers produits et exports restent en place. Action irréversible.",
                "Clear conversation, turns, archived images, missions, their alerts and finished process records? Active processes, reminders, events, output files and exports are kept. This cannot be undone."),
        };
        // Même identifiant que le bouton d’origine : le focus passe à Annuler,
        // jamais à la confirmation. Un second Entrée annule la demande.
        let cancel_id = match kind { Erase::History => "clear-history", Erase::Diagnostics => "clear-metrics" };
        return div().flex().flex_col().gap(px(8.)).child(ui::label(question)).child(
            div().flex().gap(px(8.))
                .child(ui::button(cancel_id, tr("Annuler", "Cancel"), Kind::Secondary)
                    .on_click(cx.listener(|s, _, _, cx| { s.journal.confirm = None; cx.notify(); })))
                .child(ui::button("confirm-clear", tr("Confirmer l’effacement", "Confirm deletion"), Kind::Danger)
                    .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
                        if e.click_count() == 1 { erase(s, kind, cx); }
                    }))));
    }
    let buttons = div().flex().flex_wrap().gap(px(8.)).children([
        (Erase::History, "clear-history", tr("Effacer l’historique…", "Clear history…")),
        (Erase::Diagnostics, "clear-metrics", tr("Effacer les diagnostics…", "Clear diagnostics…")),
    ].into_iter().map(|(kind, id, label)| ui::button(id, label, Kind::Danger)
        .on_click(cx.listener(move |s, e: &ClickEvent, _, cx| {
            if e.click_count() != 1 { return; }
            s.journal.outcome = None;
            s.journal.confirm = Some(kind);
            cx.notify();
        }))));
    let mut row = div().flex().flex_col().gap(px(6.)).child(buttons);
    if let Some((kind, result)) = j.outcome {
        let (color, message) = match result {
            Erased::Done if kind == Erase::History => (GREEN, tr("Historique local effacé. Rappels et exports conservés.", "Local history cleared. Reminders and exports kept.")),
            Erased::Done => (GREEN, tr("Diagnostics effacés.", "Diagnostics cleared.")),
            Erased::Busy => (AMBER, tr("Réessayez hors conversation ou mission, session déverrouillée.", "Retry when idle, with Windows unlocked.")),
            Erased::Failed => (RED, tr("Effacement incomplet. Vérifiez les droits, les fichiers verrouillés et les dossiers synchronisés.", "Clear incomplete. Check permissions, locked files and synced folders.")),
            Erased::Unavailable => (RED, tr("Assistant indisponible. Réessayez après le démarrage.", "Assistant unavailable. Retry after startup.")),
        };
        row = row.child(ui::status(color, message));
    }
    row
}

fn privacy(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let keep = s.cfg.agent.keep_history;
    let folder = config::root().join("logs");
    ui::section(tr("Données locales", "Local data"), Some(tr(
        "Les diagnostics excluent les textes et arguments. Mesures : session en cours. Erreurs du modèle : les 32 dernières.",
        "Diagnostics exclude text and arguments. Metrics: current session. Model errors: last 32.")))
        .child(ui::mono(folder.display().to_string()))
        .child(ui::setting_row(tr("Conserver l’historique", "Keep history"), tr(
            "Activé par défaut : conversation, 50 derniers tours et missions jusqu’à effacement. Désactiver puis Appliquer masque les archives sans les supprimer et vide la conversation en mémoire.",
            "On by default: conversation, last 50 turns and missions until cleared. Turning this off and applying hides existing archives without deleting them and resets the in-memory conversation."),
            ui::toggle("keep-history", keep, false, cx.listener(|s, on: &bool, _, cx| {
                s.cfg.agent.keep_history = *on;
                if !*on { s.cfg.agent.keep_images = false; }
                s.journal.confirm = None;
                cx.notify();
            }))))
        .when(keep, |section| section.child(ui::setting_row(tr("Conserver les captures", "Keep screenshots"), tr(
            "Activé par défaut. Les images peuvent contenir des données privées. Désactivez puis appliquez pour ne plus en conserver. Les exports configurés dans Comportement ne sont ni limités ni effacés ici.",
            "On by default. Images may contain private data. Turn off and apply to stop keeping them. Exports configured under Behavior are not limited or cleared here."),
            ui::toggle("keep-images", s.cfg.agent.keep_images, false, cx.listener(|s, on: &bool, _, cx| {
                s.cfg.agent.keep_images = *on;
                s.journal.confirm = None;
                cx.notify();
            })))))
        .child(ui::help(tr("Fichiers non chiffrés. Le modèle choisi reçoit le contenu nécessaire, même sans historique. Les rappels et le suivi des processus actifs restent enregistrés même sans historique.",
            "Files are not encrypted. The selected model receives the required content even with history off. Reminders and active process records are saved even with history off.")))
        .child(deletion(s, cx))
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let j = &s.journal;
    let events = if j.missing {
        ui::status(FAINT, tr("Aucun journal pour l'instant.", "No log yet."))
    } else {
        div().flex().flex_col().children(j.events.iter().enumerate().map(|(i, e)| {
            let key = (e.epoch_ms, e.name.clone());
            let open = j.open.as_ref() == Some(&key);
            let row = ui::control(("event", i))
                .h(px(26.))
                .flex()
                .items_center()
                .gap(px(12.))
                .overflow_hidden()
                .cursor_pointer()
                .hover(|d| d.bg(c(SURFACE)))
                .child(div().w(px(10.)).flex_none().text_color(c(FAINT)).child(if open { "▾" } else { "▸" }))
                .child(div().w(px(60.)).flex_none().text_color(c(FAINT)).child(clock(e.epoch_ms)))
                .child(div().w(px(150.)).flex_none().truncate().text_color(c(TEXT)).child(e.name.clone()))
                .child(div().flex_1().min_w(px(0.)).truncate().text_color(c(MUTED)).child(e.fields.clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let j = &mut this.journal;
                    j.open = if j.open.as_ref() == Some(&key) { None } else { Some(key.clone()) };
                    cx.notify();
                }));
            div()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(c(LINE_SOFT))
                .font_family(FONT_MONO)
                .text_size(px(TEXT_META))
                .child(row)
                .when(open, |d| {
                    // Une ligne de texte par élément : le texte se replie dans la
                    // largeur et rien ne déborde sur les rangées voisines.
                    d.child(
                        div()
                            .ml(px(22.))
                            .mb(px(8.))
                            .p(px(10.))
                            .rounded(px(RADIUS))
                            .bg(c(SURFACE))
                            .text_color(c(TEXT))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(e.full.lines().map(|l| div().w_full().child(l.to_string()))),
                    )
                })
        }))
    };
    div()
        .child(ui::page_title(
            tr("Journal", "Log"),
            tr(
                "200 derniers événements · relu chaque seconde · le plus récent en haut · cliquer une ligne pour la déplier",
                "Last 200 events · reloaded every second · newest first · click a row to expand it",
            ),
        ))
        .child(
            ui::section(
                tr("Envoyer une demande", "Send a request"),
                Some(tr("Le texte arrive à AlbertBot comme une phrase dictée.", "The text reaches AlbertBot like a dictated sentence.")),
            )
            .child(
                div().flex().gap(px(8.)).child(input(&j.inject, false).flex_1().min_w(px(0.))).child(
                    ui::button("inject", tr("Envoyer", "Send"), Kind::Secondary)
                        .on_click(cx.listener(|this, _, window, cx| send(this, window, cx))),
                ),
            ),
        )
        .child(privacy(s, cx))
        .child(ui::section(tr("Événements", "Events"), None).child(events))
}

#[cfg(test)]
mod tests {
    use super::{parse_event, MAX_VALUE_CHARS};

    #[test]
    fn event_keeps_useful_fields() {
        let e = parse_event(r#"{"event":"boot","t_rel_ms":5,"epoch_ms":1000,"ms":812,"tools":["a"],"err":"x"}"#).unwrap();
        assert_eq!(e.name, "boot");
        assert_eq!(e.epoch_ms, 1000);
        // L'ordre dépend de la fonction « preserve_order » de serde_json : on trie.
        let mut parts: Vec<&str> = e.fields.split(" · ").collect();
        parts.sort();
        assert_eq!(parts, ["err=x", "ms=812", r#"tools=["a"]"#]);
    }

    #[test]
    fn long_values_are_clipped_and_bad_lines_skipped() {
        let line = format!(r#"{{"event":"e","epoch_ms":1,"text":"{}"}}"#, "é".repeat(100));
        let e = parse_event(&line).unwrap();
        assert_eq!(e.fields.chars().count(), "text=".len() + MAX_VALUE_CHARS + 1);
        let multi = parse_event(r#"{"event":"e","epoch_ms":1,"result":"[code 0]\r\n\r\nName   Mode"}"#).unwrap();
        assert_eq!(multi.fields, "result=[code 0] Name Mode");
        assert!(parse_event("pas du json").is_none());
        assert!(parse_event(r#"{"epoch_ms":1}"#).is_none());
    }
}
