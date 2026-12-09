//! Page « Touches » : touches du mode agent et du mode dictée, réglages de la dictée.
use super::pages::{num, number};
use super::ui::{self, c};
use super::{field, line, Settings};
use crate::keys::NAMES;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::InputState;

pub struct Keys {
    silence: Entity<InputState>,
    type_delay: Entity<InputState>,
}

impl Keys {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            silence: field(window, cx, "450", line, |s, v| num(v, &mut s.cfg.dictation.silence_ms)),
            type_delay: field(window, cx, "2", line, |s, v| num(v, &mut s.cfg.dictation.type_delay_ms)),
        }
    }
}

/// Remplit les champs depuis la configuration chargée.
pub fn load(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let d = s.cfg.dictation.clone();
    super::set(&s.keys.silence, d.silence_ms.to_string(), window, cx);
    super::set(&s.keys.type_delay, d.type_delay_ms.to_string(), window, cx);
}

/// Ajoute ou retire `name` de `list` ; une touche ajoutée quitte `other`.
pub fn toggle(list: &mut Vec<String>, other: &mut Vec<String>, name: &str) {
    if let Some(i) = list.iter().position(|n| n.eq_ignore_ascii_case(name)) {
        list.remove(i);
    } else {
        other.retain(|n| !n.eq_ignore_ascii_case(name));
        list.push(name.to_string());
    }
}

fn chip(id: (&'static str, usize), name: &'static str, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(11.))
        .flex()
        .items_center()
        .rounded(px(RADIUS))
        .border_1()
        .text_size(px(TEXT_META))
        .cursor_pointer()
        .map(|d| {
            if on {
                d.bg(c(ACCENT_BG)).border_color(c(ACCENT_BG)).text_color(c(ACCENT_TEXT))
            } else {
                d.border_color(c(LINE)).text_color(c(MUTED)).hover(|s| s.bg(c(SURFACE_HOVER)).text_color(c(TEXT)))
            }
        })
        .child(name)
}

/// Groupe de pastilles ; `dictation` choisit la liste éditée.
fn group(s: &Settings, cx: &mut Context<Settings>, title: &'static str, dictation: bool) -> Div {
    let list = if dictation { &s.cfg.keys.dictation } else { &s.cfg.keys.agent };
    let id = if dictation { "k-dictation" } else { "k-agent" };
    ui::section(title, None).child(div().flex().flex_wrap().gap(px(6.)).children(NAMES.iter().enumerate().map(
        |(i, &(name, _))| {
            let on = list.iter().any(|n| n.eq_ignore_ascii_case(name));
            chip((id, i), name, on).on_click(cx.listener(move |this, _, _, cx| {
                let k = &mut this.cfg.keys;
                if dictation {
                    toggle(&mut k.dictation, &mut k.agent, name);
                } else {
                    toggle(&mut k.agent, &mut k.dictation, name);
                }
                cx.notify();
            }))
        },
    )))
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    div()
        .child(ui::page_title("Touches", "Mode agent · mode dictée"))
        .child(div().pb(px(14.)).child(ui::help(
            "Maintenir la touche pour parler. La touche n'est pas bloquée : elle arrive aussi à l'application active. Échap arrête tout.",
        )))
        .child(group(s, cx, "Mode agent · la demande va au modèle", false))
        .child(group(s, cx, "Mode dictée · la parole est tapée au clavier, sans passer par le modèle", true))
        .child(ui::setting_row(
            "Silence de fin de phrase",
            "Après ce silence, la phrase dictée est transcrite et tapée sans attendre le relâchement de la touche.",
            number(&s.keys.silence, "ms"),
        ))
        .child(ui::setting_row(
            "Pause par caractère (dictée)",
            "Après chaque caractère tapé. Augmentez-la pour les applications lentes.",
            number(&s.keys.type_delay, "ms"),
        ))
}

#[cfg(test)]
mod tests {
    use super::toggle;

    #[test]
    fn a_key_belongs_to_one_mode_only() {
        let mut agent = vec!["F13".to_string()];
        let mut dictation = vec!["F14".to_string()];
        toggle(&mut agent, &mut dictation, "F14");
        assert_eq!(agent, ["F13", "F14"]);
        assert!(dictation.is_empty());
        toggle(&mut agent, &mut dictation, "F13");
        assert_eq!(agent, ["F14"]);
    }
}
