//! Page « Touches » : combinaisons du mode agent et du mode dictée, réglages de la dictée.
use super::pages::{num, number};
use super::ui::{self, c, Kind};
use super::{field, line, Page, Settings};
use crate::keys;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::InputState;
use gpui_component::{switch::Switch, Sizable as _};
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

pub struct Keys {
    silence: Entity<InputState>,
    type_delay: Entity<InputState>,
    /// Enregistrement en cours : `Some(true)` pour la dictée, `Some(false)` pour l'agent.
    recording: Option<bool>,
}

impl Keys {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            silence: field(window, cx, "450", line, |s, v| num(v, &mut s.cfg.dictation.silence_ms)),
            type_delay: field(window, cx, "2", line, |s, v| num(v, &mut s.cfg.dictation.type_delay_ms)),
            recording: None,
        }
    }
}

/// Remplit les champs depuis la configuration chargée.
pub fn load(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let d = s.cfg.dictation.clone();
    super::set(&s.keys.silence, d.silence_ms.to_string(), window, cx);
    super::set(&s.keys.type_delay, d.type_delay_ms.to_string(), window, cx);
}

/// Ajoute `chord` à `list` sans doublon ; elle quitte `other`.
pub fn add(list: &mut Vec<String>, other: &mut Vec<String>, chord: &str) {
    other.retain(|n| !n.eq_ignore_ascii_case(chord));
    if !list.iter().any(|n| n.eq_ignore_ascii_case(chord)) {
        list.push(chord.to_string());
    }
}

/// Lance l'enregistrement et interroge le récepteur toutes les 50 ms.
/// Quitter la page ou fermer la fenêtre annule l'enregistrement.
fn record(s: &mut Settings, dictation: bool, cx: &mut Context<Settings>) {
    let rx = keys::capture();
    s.keys.recording = Some(dictation);
    cx.spawn(async move |this, cx| loop {
        Timer::after(Duration::from_millis(50)).await;
        let done = this.update(cx, |s, cx| {
            let got = match rx.try_recv() {
                Err(TryRecvError::Empty) if s.page == Page::Keys => return false,
                Err(TryRecvError::Empty) => {
                    keys::capture_cancel();
                    None
                }
                Err(TryRecvError::Disconnected) => None,
                Ok(chord) => Some(chord),
            };
            if let Some(chord) = got {
                let k = &mut s.cfg.keys;
                if dictation {
                    add(&mut k.dictation, &mut k.agent, &chord);
                } else {
                    add(&mut k.agent, &mut k.dictation, &chord);
                }
            }
            s.keys.recording = None;
            cx.notify();
            true
        });
        match done {
            Ok(false) => {}
            Ok(true) => break,
            Err(_) => {
                keys::capture_cancel();
                break;
            }
        }
    })
    .detach();
}

/// Combinaisons d'un mode ; `dictation` choisit la liste éditée.
fn group(s: &Settings, cx: &mut Context<Settings>, title: &'static str, dictation: bool) -> Div {
    let list = if dictation { &s.cfg.keys.dictation } else { &s.cfg.keys.agent };
    let id = if dictation { "k-dictation" } else { "k-agent" };
    let rows = list.iter().enumerate().map(|(i, chord)| {
        let known = keys::parse_chord(chord).is_some();
        div()
            .h(px(36.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(c(LINE_SOFT))
            .child(ui::mono(chord.clone()).flex_1().min_w(px(0.)).truncate())
            .when(!known, |d| d.child(ui::status(RED, "inconnue")))
            .child(ui::button((id, i), "Retirer", Kind::Danger).on_click(cx.listener(move |this, _, _, cx| {
                let k = &mut this.cfg.keys;
                let list = if dictation { &mut k.dictation } else { &mut k.agent };
                if i < list.len() {
                    list.remove(i);
                }
                cx.notify();
            })))
    });
    let action = match s.keys.recording {
        Some(d) if d == dictation => ui::status(ACCENT, "Appuyez sur la touche ou la combinaison, puis relâchez · Échap pour annuler")
            .h(px(CONTROL_H))
            .into_any_element(),
        _ => ui::button(id, "Enregistrer une combinaison", Kind::Secondary)
            .when(s.keys.recording.is_none(), |b| {
                b.on_click(cx.listener(move |this, _, _, cx| {
                    if this.keys.recording.is_none() {
                        record(this, dictation, cx);
                        cx.notify();
                    }
                }))
            })
            .into_any_element(),
    };
    ui::section(title, None).child(div().flex().flex_col().children(rows)).child(div().pt(px(8.)).flex().child(action))
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    div()
        .child(ui::page_title("Touches", "Mode agent · mode dictée"))
        .child(div().pb(px(14.)).child(ui::help(
            "Maintenir la touche ou la combinaison pour parler. Les touches ne sont pas bloquées : elles arrivent aussi à l'application active. Échap arrête tout. Une combinaison est active quand toutes ses touches sont tenues.",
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
        ))        .child(ui::setting_row(
            "Couper le son du PC pendant la dictée",
            "Sourdine tant que la touche est tenue. Au relâchement, le son revient à l'état qu'il avait à l'appui.",
            Switch::new("mute-output").small().checked(s.cfg.dictation.mute_output).on_click(cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.dictation.mute_output = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            "Sons d'appui et de relâchement",
            "Deux notes courtes au début et à la fin de l'écoute, en mode agent et en mode dictée.",
            Switch::new("cues").small().checked(s.cfg.audio.cues).on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.cfg.audio.cues = *checked;
                cx.notify();
            })),
        ))
}

#[cfg(test)]
mod tests {
    use super::add;

    #[test]
    fn a_chord_belongs_to_one_mode_only() {
        let mut agent = vec!["F13".to_string()];
        let mut dictation = vec!["Ctrl gauche+Maj gauche".to_string()];
        add(&mut agent, &mut dictation, "ctrl gauche+maj gauche");
        assert_eq!(agent, ["F13", "ctrl gauche+maj gauche"]);
        assert!(dictation.is_empty());
        add(&mut agent, &mut dictation, "f13");
        assert_eq!(agent, ["F13", "ctrl gauche+maj gauche"]);
    }
}
