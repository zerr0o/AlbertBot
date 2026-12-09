//! Page « Journal » : derniers événements de `logs/albertbot-latency.jsonl` et
//! envoi d'une demande texte à AlbertBot.
use super::ui::{self, c, Kind};
use super::{field_on, input, line, set, Settings};
use crate::config;
use crate::orchestrator::INJECT_PORT;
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
    inject: Entity<InputState>,
}

impl Journal {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            events: Vec::new(),
            open: None,
            missing: false,
            inject: field_on(window, cx, "Ouvre le bloc-notes", line, |s, ev, _, window, cx| {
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

/// Envoie le texte en UDP au port d'injection, comme une phrase dictée.
fn send(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let text = s.journal.inject.read(cx).value().trim().to_string();
    if text.is_empty() {
        return;
    }
    let sent = std::net::UdpSocket::bind("127.0.0.1:0").and_then(|sock| sock.send_to(text.as_bytes(), ("127.0.0.1", INJECT_PORT)));
    s.note = match sent {
        Ok(_) => format!("Demande envoyée : « {text} »."),
        Err(e) => format!("Envoi impossible : {e}"),
    };
    set(&s.journal.inject, "", window, cx);
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let j = &s.journal;
    let events = if j.missing {
        ui::status(FAINT, "Aucun journal pour l'instant.")
    } else {
        div().flex().flex_col().children(j.events.iter().enumerate().map(|(i, e)| {
            let key = (e.epoch_ms, e.name.clone());
            let open = j.open.as_ref() == Some(&key);
            let row = div()
                .id(("event", i))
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
        .child(ui::page_title("Journal", "200 derniers événements · relu chaque seconde · le plus récent en haut · cliquer une ligne pour la déplier"))
        .child(
            ui::section(
                "Envoyer une demande",
                Some("Le texte arrive à AlbertBot comme une phrase dictée."),
            )
            .child(
                div().flex().gap(px(8.)).child(div().flex_1().child(input(&j.inject, false))).child(
                    ui::button("inject", "Envoyer", Kind::Secondary)
                        .on_click(cx.listener(|this, _, window, cx| send(this, window, cx))),
                ),
            ),
        )
        .child(ui::section("Événements", None).child(events))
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
