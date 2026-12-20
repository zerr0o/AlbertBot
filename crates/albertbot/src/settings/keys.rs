//! Page « Touches » : combinaisons du mode agent et du mode dictée, réglages de la dictée.
use super::pages::{num, number};
use super::ui::{self, c, Kind};
use super::{field, line, Page, Settings};
use crate::keys;
use crate::i18n::tr;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::InputState;
use std::sync::mpsc::TryRecvError;
use std::time::Duration;

pub struct Keys {
    silence: Entity<InputState>,
    wake_word: Entity<InputState>,
    type_delay: Entity<InputState>,
    /// Expressions de fin, une par ligne ou séparées par « ; ».
    end_phrases: Entity<InputState>,
    /// Enregistrement en cours : `Some(true)` pour la dictée, `Some(false)` pour l'agent.
    recording: Option<bool>,
}

impl Keys {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            silence: field(window, cx, "450", line, |s, v| num(v, &mut s.cfg.dictation.silence_ms)),
            type_delay: field(window, cx, "2", line, |s, v| num(v, &mut s.cfg.dictation.type_delay_ms)),
            wake_word: field(window, cx, crate::config::WAKE_WORD, line, |s, v| s.cfg.audio.wake_word = v.to_owned()),
            end_phrases: field(window, cx, "OK; Merci; Stop", phrase_lines, |s, v| s.cfg.audio.end_phrases = phrases(v)),
            recording: None,
        }
    }
}

fn phrase_lines(s: InputState) -> InputState {
    s.auto_grow(2, 6)
}

/// Remplit les champs depuis la configuration chargée.
pub fn load(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let d = s.cfg.dictation.clone();
    super::set(&s.keys.silence, d.silence_ms.to_string(), window, cx);
    super::set(&s.keys.type_delay, d.type_delay_ms.to_string(), window, cx);
    super::set(&s.keys.wake_word, s.cfg.audio.wake_word.clone(), window, cx);
    super::set(&s.keys.end_phrases, s.cfg.audio.end_phrases.join("\n"), window, cx);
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

/// Mains libres : même activation et même mot en français et en anglais.
fn hands_free(s: &Settings, cx: &mut Context<Settings>) -> Div {
    ui::setting_row(
        tr("Mains libres", "Hands-free"),
        tr("Activé par défaut. Dites le mot de réveil seul, attendez le bip d'appui puis dites une seule demande. Après 0,5 s de silence, bip de fin. Après chaque réponse vocale jouée ou action réussie sans annonce, répondez sans répéter le mot ; « oui » ou « non » suffit. Sans parole sous 5 s : retour en veille. Sans Sons d'appui, attendez le bandeau. Touche de parole ou « Annule » : annulation. Échap annule sans couper la veille. « Suspends l’écoute » suspend jusqu’à Appliquer ou redémarrage. Pas de réponse directe après erreur, interruption ou notification. Reconnaissance locale. Toute voix audible peut déclencher une demande avec les droits de l'agent. Confirmations sensibles : touche seulement.",
           "On by default. Say the wake word alone, wait for the press beep, then say one request. After 0.5 s of silence, end beep. After each spoken reply played or successful silent action, answer without repeating the word; “yes” or “no” is enough. No speech within 5 s: back to standby. With Press sounds off, wait for the banner. Talk key or “Cancel” cancels. Esc cancels without turning off standby. “Pause listening” pauses until Apply or restart. No direct reply after an error, interruption or notification. Local recognition. Any audible voice can trigger a request with the agent's rights. Sensitive confirmations: key only."),
        ui::toggle("hands-free", s.cfg.audio.hands_free, false, cx.listener(|this, checked: &bool, _, cx| {
            this.cfg.audio.hands_free = *checked;
            cx.notify();
        })),
    )
}

fn wake_word(s: &Settings, cx: &mut Context<Settings>) -> Div {
    ui::section(tr("Mot de réveil", "Wake word"), Some(tr(
        "Choisissez une expression courte et distinctive (1 à 3 mots, 32 caractères maximum). Par défaut : Albert. Cliquez sur Appliquer.",
        "Choose a short, distinctive phrase (1 to 3 words, up to 32 characters). Default: Albert. Click Apply.")))
        .child(div().flex().items_center().gap(px(8.))
            .child(div().flex_1().min_w(px(0.)).child(ui::input_target(gpui_component::input::Input::new(&s.keys.wake_word).h(px(CONTROL_H)).text_size(px(TEXT_READ)))))
            .child(ui::button("wake-default", tr("Par défaut", "Default"), ui::Kind::Secondary)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.cfg.audio.wake_word = crate::config::WAKE_WORD.into();
                    this.keys.wake_word.update(cx, |input, cx| input.set_value(crate::config::WAKE_WORD, window, cx));
                    cx.notify();
                }))))
}

/// Expressions de fin : séparateurs « ; » et retours à la ligne, jamais la virgule
/// (« OK, merci » reste une seule expression). Sans vide ni doublon, casse ignorée.
pub(super) fn phrases(text: &str) -> Vec<String> {
    let mut list: Vec<String> = Vec::new();
    for phrase in text.split([';', '\n']).map(str::trim).filter(|p| !p.is_empty()) {
        if !list.iter().any(|p| p.to_lowercase() == phrase.to_lowercase()) {
            list.push(phrase.to_string());
        }
    }
    list
}

/// Liste modifiable des expressions de fin, prise en compte par Appliquer.
fn end_phrases(state: &Entity<gpui_component::input::InputState>) -> Div {
    ui::section(
        tr("Expressions de fin", "End phrases"),
        Some(tr(
            "Dite seule, une expression termine l’échange vocal sans requête au modèle. Une par ligne ou séparées par « ; ». La virgule reste dans l’expression : « OK, merci ». Liste vide : aucune expression de fin. Cliquez sur Appliquer.",
            "Said alone, a phrase ends the voice exchange with no model request. One per line or separated by “;”. A comma stays in the phrase: “OK, merci”. Empty list: no end phrase. Click Apply.",
        )),
    )
    .child(ui::input_target(gpui_component::input::Input::new(state).text_size(px(TEXT_READ))))
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    div()
        .child(ui::page_title(tr("Touches", "Shortcuts"), tr("Mode agent · mode dictée", "Agent mode · dictation mode")))
        .child(div().pb(px(14.)).child(ui::help(tr(
            "Maintenir la touche ou la combinaison pour parler. Les touches ne sont pas bloquées : elles arrivent aussi à l'application active. Échap interrompt l’action en cours. Une expression de fin dite seule, comme « Merci » ou « OK », termine l'échange vocal, sans requête au modèle. Une combinaison est active quand toutes ses touches sont tenues.",
            "Hold the key or combination to speak. Keys are not blocked: they also reach the active app. Esc cancels the current action. An end phrase said alone, such as “Stop” or “OK”, ends the voice exchange, with no model request. A combination is active when all its keys are held.",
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
        .child(wake_word(s, cx))
        .child(end_phrases(&s.keys.end_phrases))
}

#[cfg(test)]
mod tests {
    use super::{add, phrases};

    #[test]
    fn end_phrases_split_on_semicolons_and_lines_but_not_commas() {
        assert_eq!(phrases("OK; Merci\r\n Stop ;;\nOK, merci\n"), ["OK", "Merci", "Stop", "OK, merci"]);
        assert_eq!(phrases("ok;OK\nmerci;Merci"), ["ok", "merci"]);
        assert!(phrases(" ; \n ").is_empty());
        let defaults = crate::config::END_PHRASES.map(String::from).to_vec();
        assert_eq!(phrases(&defaults.join("\n")), defaults);
    }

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
