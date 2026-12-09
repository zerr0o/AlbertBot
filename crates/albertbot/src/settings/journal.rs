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
    fields: String,
}

pub struct Journal {
    /// Le plus récent d'abord.
    events: Vec<Event>,
    missing: bool,
    inject: Entity<InputState>,
}

impl Journal {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            events: Vec::new(),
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
    let fields = obj
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "event" | "epoch_ms" | "t_rel_ms"))
        .map(|(k, v)| {
            let v = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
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
        div().flex().flex_col().children(j.events.iter().map(|e| {
            div()
                .h(px(26.))
                .flex()
                .items_center()
                .gap(px(12.))
                .border_b_1()
                .border_color(c(LINE_SOFT))
                .font_family(FONT_MONO)
                .text_size(px(TEXT_META))
                .child(div().w(px(60.)).flex_none().text_color(c(FAINT)).child(clock(e.epoch_ms)))
                .child(div().w(px(150.)).flex_none().truncate().text_color(c(TEXT)).child(e.name.clone()))
                .child(div().flex_1().min_w(px(0.)).truncate().text_color(c(MUTED)).child(e.fields.clone()))
        }))
    };
    div()
        .child(ui::page_title("Journal", "200 derniers événements · relu chaque seconde · le plus récent en haut"))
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
