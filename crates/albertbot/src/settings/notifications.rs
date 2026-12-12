//! Page « Notifications » : alertes des missions et de l'agenda, écoutées à
//! la demande. AlbertBot ne prend jamais la parole de lui-même.
//! Les interrupteurs passent par « Appliquer » ; « Suspendre une heure » et
//! « Tout marquer comme lu » agissent tout de suite sur la boîte de réception.
//! « Tester le bip » joue le son une fois, sans rien enregistrer.
use super::ui::{self, c, Kind};
use super::Settings;
use crate::config::Notifications;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::{switch::Switch, Disableable as _, Sizable as _};

/// Non lues affichées au plus ; le reste est compté.
const SHOWN: usize = 8;

const HOW: [&str; 5] = [
    "AlbertBot ne parle jamais de lui-même. Un appui bref sur la touche agent, ou « lis mes notifications », lit les notifications non lues. Échap interrompt la lecture : ce qui n'a pas été lu reste non lu.",
    "Les alertes des missions sont groupées : plusieurs missions terminées donnent une seule notification.",
    "L'agenda signale chaque rendez-vous dix minutes avant. Ces alertes lisent l'agenda sans rien y créer, modifier ni supprimer.",
    "« Rappelle-moi dans deux minutes » crée un rappel AlbertBot, sans événement d'agenda. Il exige les notifications activées. Un rendez-vous demandé explicitement passe par l'agenda (MCP).",
    "De 22 h à 8 h, aucun bip, sauf avec « Bip aussi la nuit ». En mode Ne pas déranger, jamais de bip. Jamais de voix automatique : les notifications attendent dans la liste.",
];

/// « Bip aussi la nuit » n'a de sens que si les notifications et le bip sont actifs.
fn night_locked(n: &Notifications) -> bool {
    !n.enabled || !n.sound
}

/// Le bip de test ne se superpose jamais à une voix, une synthèse ou un essai de voix.
fn may_test_chime(playing: bool, synthesizing: bool, previewing: bool) -> bool {
    !(playing || synthesizing || previewing)
}

/// Libellé du bouton de pause et valeur à passer à `inbox::suspend`.
fn pause_action(suspended: bool) -> (&'static str, bool) {
    if suspended { ("Reprendre", false) } else { ("Suspendre une heure", true) }
}

/// État en un mot, d'après les réglages appliqués.
fn state(enabled: bool, suspended: bool, unread: usize) -> (u32, String) {
    match (enabled, suspended, unread) {
        (false, ..) => (FAINT, "Désactivées".into()),
        (true, true, _) => (AMBER, "Suspendues pour une heure".into()),
        (true, false, 0) => (GREEN, "Actives · aucune non lue".into()),
        (true, false, 1) => (GREEN, "Actives · 1 non lue".into()),
        (true, false, n) => (GREEN, format!("Actives · {n} non lues")),
    }
}

/// Lignes affichées et nombre de lignes masquées.
fn visible(lines: &[String]) -> (&[String], usize) {
    let n = lines.len().min(SHOWN);
    (&lines[..n], lines.len() - n)
}

fn switch_row(
    cx: &mut Context<Settings>,
    id: &'static str,
    (title, about): (&'static str, &'static str),
    checked: bool,
    disabled: bool,
    apply: fn(&mut Notifications, bool),
) -> Div {
    ui::setting_row(
        title,
        about,
        Switch::new(id).small().checked(checked).disabled(disabled).on_click(cx.listener(
            move |this, checked: &bool, _, cx| {
                apply(&mut this.cfg.notifications, *checked);
                cx.notify();
            },
        )),
    )
}

/// Actions immédiates et liste des non lues, si les notifications sont actives.
fn inbox(cx: &mut Context<Settings>) -> Div {
    let suspended = crate::inbox::suspended();
    let lines = crate::inbox::lines();
    let (color, word) = state(true, suspended, lines.len());
    let (label, hour) = pause_action(suspended);
    let (shown, more) = visible(&lines);
    ui::section("Non lues", Some("Liste en lecture seule. Ces boutons agissent tout de suite, sans « Appliquer »."))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().min_w(px(0.)).child(ui::status(color, word)))
                .child(ui::button("n-pause", label, Kind::Secondary).on_click(cx.listener(move |_, _, _, cx| {
                    crate::inbox::suspend(hour);
                    cx.notify();
                })))
                .when(!lines.is_empty(), |d| {
                    d.child(ui::button("n-read", "Tout marquer comme lu", Kind::Secondary).on_click(cx.listener(
                        |_, _, _, cx| {
                            crate::inbox::mark_all_read();
                            cx.notify();
                        },
                    )))
                }),
        )
        .when(!shown.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(c(LINE))
                    .children(shown.iter().enumerate().map(|(i, text)| {
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .when(i > 0, |d| d.border_t_1().border_color(c(LINE_SOFT)))
                            .min_w(px(0.))
                            .text_size(px(TEXT_META))
                            .line_height(px(17.))
                            .text_color(c(TEXT))
                            .child(text.clone())
                    })),
            )
        })
        .when(more > 0, |d| d.child(ui::help(format!("Et {more} de plus, lues ensuite dans l'ordre."))))
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let n = &s.cfg.notifications;
    let off = !n.enabled;
    // Les actions immédiates suivent les réglages appliqués, pas ceux en cours d'édition.
    let live = crate::config::get().notifications.enabled;
    div()
        .child(ui::page_title("Notifications", "Missions · agenda · écoute à la demande"))
        .child(
            ui::section("Fonctionnement", None)
                .child(div().flex().flex_col().gap(px(6.)).children(HOW.iter().map(|&t| ui::help(t)))),
        )
        .child(switch_row(
            cx,
            "n-enabled",
            ("Notifications", "Désactivé : rien n'est collecté ni signalé. Effet après « Appliquer »."),
            n.enabled,
            false,
            |n, v| n.enabled = v,
        ))
        .child(switch_row(
            cx,
            "n-missions",
            ("Missions", "Fin ou échec d'une tâche de fond, groupés en une alerte."),
            n.missions,
            off,
            |n, v| n.missions = v,
        ))
        .child(switch_row(
            cx,
            "n-agenda",
            ("Agenda", "Rendez-vous à venir, dix minutes avant. Lecture seule."),
            n.agenda,
            off,
            |n, v| n.agenda = v,
        ))
        .child(switch_row(
            cx,
            "n-sound",
            ("Bip", "Bip discret à l'arrivée d'une notification, de 8 h à 22 h."),
            n.sound,
            off,
            |n, v| n.sound = v,
        ))
        .child(switch_row(
            cx,
            "n-night",
            ("Bip aussi la nuit", "Bip aussi de 22 h à 8 h. Jamais de voix ; le mode Ne pas déranger reste muet."),
            n.night_sound,
            night_locked(n),
            |n, v| n.night_sound = v,
        ))
        .child(ui::setting_row(
            "Tester le bip",
            "Joue le bip une fois. N'enregistre rien et n'active pas les alertes.",
            ui::button("n-chime", "Tester le bip", Kind::Secondary).on_click(cx.listener(|this, _, _, _| {
                let speaker = &this.voice.speaker;
                let previewing = matches!(speaker.preview_status(), Ok(Some(_)));
                if may_test_chime(speaker.playing(), speaker.synthesizing(), previewing) {
                    speaker.notification_chime();
                }
            })),
        ))
        .when(live, |d| d.child(inbox(cx)))
        .when(!live && n.enabled, |d| {
            d.child(div().pt(px(14.)).border_t_1().border_color(c(LINE)).child(ui::status(AMBER, "Appliquer pour activer les notifications")))
        })
}

#[cfg(test)]
mod tests {
    // Imports explicites : le glob `gpui::*` apporte un attribut `test` qui masque celui de std.
    use super::{may_test_chime, night_locked, pause_action, state, visible, HOW, SHOWN};
    use crate::config::Notifications;

    #[test]
    fn pause_button_toggles_between_suspend_and_resume() {
        assert_eq!(pause_action(false), ("Suspendre une heure", true));
        assert_eq!(pause_action(true), ("Reprendre", false));
    }

    #[test]
    fn state_names_the_applied_situation() {
        assert_eq!(state(false, true, 3).1, "Désactivées");
        assert_eq!(state(true, true, 3).1, "Suspendues pour une heure");
        assert_eq!(state(true, false, 0).1, "Actives · aucune non lue");
        assert_eq!(state(true, false, 1).1, "Actives · 1 non lue");
        assert_eq!(state(true, false, 4).1, "Actives · 4 non lues");
    }

    #[test]
    fn long_unread_lists_are_cut_and_counted() {
        let lines: Vec<String> = (0..11).map(|i| format!("n{i}")).collect();
        let (shown, more) = visible(&lines);
        assert_eq!((shown.len(), more), (SHOWN, 3));
        assert_eq!(visible(&lines[..2]).0.len(), 2);
        assert_eq!(visible(&[]).1, 0);
    }

    #[test]
    fn explanation_covers_the_promised_behaviour() {
        let all = HOW.join(" ");
        for needle in [
            "ne parle jamais", "touche agent", "lis mes notifications", "Échap", "reste non lu", "groupées", "dix minutes",
            "22 h à 8 h", "Ne pas déranger", "Bip aussi la nuit", "Jamais de voix automatique",
            "Rappelle-moi dans deux minutes", "sans événement d'agenda", "notifications activées", "MCP",
        ] {
            assert!(all.contains(needle), "{needle}");
        }
        // Lisibilité : chaque paragraphe tient en quelques lignes de la page (~110 car./ligne).
        assert!(HOW.iter().all(|t| t.chars().count() <= 230));
    }

    #[test]
    fn night_switch_needs_notifications_and_sound() {
        let on = Notifications { enabled: true, ..Default::default() };
        assert!(!night_locked(&on));
        assert!(night_locked(&Notifications { sound: false, ..on.clone() }));
        assert!(night_locked(&Notifications::default()));
        // Désactivé par défaut : aucun bip de nuit sans choix explicite.
        assert!(!Notifications::default().night_sound);
    }

    #[test]
    fn test_chime_never_overlaps_speech() {
        assert!(may_test_chime(false, false, false));
        for (p, s, v) in [(true, false, false), (false, true, false), (false, false, true)] {
            assert!(!may_test_chime(p, s, v));
        }
    }
}
