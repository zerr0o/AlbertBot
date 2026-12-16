//! Page « Touches » : combinaisons du mode agent et du mode dictée, réglages de la dictée.
use super::pages::{num, number};
use super::ui::{self, c, Kind};
use super::{field, line, Page, Settings};
use crate::keys;
use crate::i18n::{tr, Language};
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::InputState;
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
                Err(TryRecvError::Empty) if s.page == Page::Keys && crate::orchestrator::shortcuts_ready() => return false,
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
            .child(ui::mono(keys::label(chord)).flex_1().min_w(px(0.)).truncate())
            .when(!known, |d| d.child(ui::status(RED, tr("inconnue", "unknown"))))
            .child(ui::button((id, i), tr("Retirer", "Remove"), Kind::Danger).on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                if e.click_count() != 1 { return; }
                this.page_focus.focus(window);
                let k = &mut this.cfg.keys;
                let list = if dictation { &mut k.dictation } else { &mut k.agent };
                if i < list.len() {
                    list.remove(i);
                }
                cx.notify();
            })))
    });
    let action = match s.keys.recording {
        Some(d) if d == dictation => ui::status(
            ACCENT,
            tr(
                "Appuyez sur la touche ou la combinaison, puis relâchez · Échap pour annuler",
                "Press the key or combination, then release · Esc to cancel",
            ),
        )
            .h(px(CONTROL_H))
            .into_any_element(),
        _ if !crate::orchestrator::shortcuts_ready() => ui::help(tr(
            "Raccourcis indisponibles. Si le démarrage est bloqué, corrigez le modèle et cliquez sur Appliquer.",
            "Shortcuts unavailable. If startup is blocked, fix the model settings and click Apply.",
        )).into_any_element(),
        _ => ui::button(id, tr("Enregistrer une combinaison", "Record a combination"), Kind::Secondary)
            .when(s.keys.recording.is_some(), |b| b.tab_stop(false).cursor_default())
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

/// Mains libres : « Albert » seul, bip d'appui, une demande, bip de fin ; après chaque réponse vocale jouée, bip puis réponse directe sans « Albert » ; français seulement. Pris en compte par Appliquer.
/// En anglais, l'interrupteur reste utilisable pour désactiver, jamais pour activer.
fn hands_free(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let on = s.cfg.audio.hands_free;
    let french = s.cfg.language == Language::Fr;
    let about = if french {
        tr(
            "Activé par défaut ; désactivez puis appliquez pour couper l'écoute. Au repos, bandeau vert : dites « Albert » seul, attendez le bip d'appui, puis dites une seule demande. Après 0,5 s de silence, bip de fin : elle part avec les droits de l'agent. Après chaque réponse vocale jouée ou action réussie sans annonce, bip : répondez sans redire « Albert » ; « oui » ou « non » suffit. Sans parole sous 5 s : retour en veille, « Albert » requis. Touche de parole ou « Annule » : annulation. « Merci », « OK » ou « Stop » seul : fin de l'échange, retour en veille. Bips si Sons d'appui est actif, sinon attendez le bandeau. Toute voix audible peut déclencher une demande. Reconnaissance locale. Échap annule sans couper la veille. « Suspends l’écoute » suspend le mode jusqu’à Appliquer ou redémarrage. Pas de réponse directe après erreur, interruption ou notification. Confirmations sensibles : touche seulement, jamais « oui » ou « non ».",
            "On by default; turn off and apply to stop listening. At rest, green banner: say « Albert » alone, wait for the press beep, then say one request. After 0.5 s of silence, end beep: it runs with the agent's rights. After each spoken reply played or successful silent action, beep: answer without saying « Albert » again; « oui » or « non » is enough. No speech within 5 s: back to standby, « Albert » needed. Talk key or « Annule »: cancel. « Merci », « OK » or « Stop » alone: ends the exchange, back to standby. Beeps if Press sounds is on, otherwise wait for the banner. Any audible voice can trigger a request. Local recognition. Esc cancels without turning off standby. « Suspends l’écoute » pauses the mode until Apply or restart. No direct reply after an error, interruption or notification. Sensitive confirmations: key only, never « oui » or « non ».",
        )
    } else {
        tr(
            "Inactif en anglais : passez l'interface en français pour l'utiliser. Vous pouvez le désactiver ici.",
            "Inactive in English: switch the interface to French to use it. You can turn it off here.",
        )
    };
    ui::setting_row(
        tr("Mains libres (français)", "Hands-free (French only)"),
        about,
        ui::toggle("hands-free", on, !french && !on, cx.listener(|this, checked: &bool, _, cx| {
            this.cfg.audio.hands_free = *checked;
            cx.notify();
        })),
    )
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    div()
        .child(ui::page_title(tr("Touches", "Shortcuts"), tr("Mode agent · mode dictée", "Agent mode · dictation mode")))
        .child(div().pb(px(14.)).child(ui::help(tr(
            "Maintenir la touche ou la combinaison pour parler. Les touches ne sont pas bloquées : elles arrivent aussi à l'application active. Échap interrompt l’action en cours. « Merci », « OK » ou « Stop » dit seul termine l'échange vocal, sans requête au modèle. Une combinaison est active quand toutes ses touches sont tenues.",
            "Hold the key or combination to speak. Keys are not blocked: they also reach the active app. Esc cancels the current action. “Merci”, “OK” or “Stop” said alone ends the voice exchange, with no model request. A combination is active when all its keys are held.",
        ))))
        .child(group(s, cx, tr("Mode agent · la demande va au modèle", "Agent mode · the request goes to the model"), false))
        .child(group(
            s,
            cx,
            tr(
                "Mode dictée · la parole est tapée au clavier, sans passer par le modèle",
                "Dictation mode · speech is typed on the keyboard, without the model",
            ),
            true,
        ))
        .child(ui::setting_row(
            tr("Silence de fin de phrase", "End-of-sentence silence"),
            tr(
                "Après ce silence, la phrase dictée est transcrite et tapée sans attendre le relâchement de la touche.",
                "After this silence, the dictated sentence is transcribed and typed without waiting for the key release.",
            ),
            number(&s.keys.silence, "ms"),
        ))
        .child(ui::setting_row(
            tr("Pause par caractère (dictée)", "Pause per character (dictation)"),
            tr("Après chaque caractère tapé. Augmentez-la pour les applications lentes.", "After each typed character. Increase it for slow apps."),
            number(&s.keys.type_delay, "ms"),
        ))
        .child(ui::setting_row(
            tr("Couper le son du PC pendant que vous parlez", "Mute PC sound while you speak"),
            tr(
                "La dictée, la touche de parole maintenue et chaque écoute mains libres après le bip coupent le son. Ni la veille ni l’appui bref ne le coupent. Le son reprend son état initial dès la fin ou l’annulation de la capture.",
                "Mute during dictation, while you hold the talk key and after each hands-free cue. Standby and short presses leave sound alone. Finishing or cancelling capture restores the previous sound setting.",
            ),
            ui::toggle("mute-output", s.cfg.dictation.mute_output, false, cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.dictation.mute_output = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            tr("Sons d'appui et de relâchement", "Press and release sounds"),
            tr(
                "Deux notes courtes au début et à la fin de l'écoute, en mode agent et en mode dictée.",
                "Two short notes at the start and end of listening, in agent mode and dictation mode.",
            ),
            ui::toggle("cues", s.cfg.audio.cues, false, cx.listener(|this, checked: &bool, _, cx| {
                this.cfg.audio.cues = *checked;
                cx.notify();
            })),
        ))
        .child(hands_free(s, cx))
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
