//! Page « Notifications » : alertes des missions et de l'agenda, écoutées à
//! la demande. AlbertBot ne prend jamais la parole de lui-même.
//! Les interrupteurs et les sources des surveillances passent par « Appliquer » ; « Suspendre une heure » et
//! « Tout marquer comme lu » agissent tout de suite sur la boîte de réception.
//! « Tester le bip » joue le son une fois, sans rien enregistrer.
use super::ui::{self, c, Kind};
use super::Settings;
use crate::config::Notifications;
use crate::i18n::{language, tr, Language};
use crate::theme::*;
use gpui::{prelude::*, *};

/// Non lues affichées au plus ; le reste est compté.
const SHOWN: usize = 8;

const HOW: [&str; 5] = [
    "AlbertBot ne parle jamais de lui-même. Un appui bref sur la touche agent, ou « lis mes notifications », lit les notifications non lues. Échap interrompt la lecture : ce qui n'a pas été lu reste non lu.",
    "Les notifications locales sont activées par défaut. Les alertes des missions sont groupées. Le bandeau suit les missions en cours même sans notifications.",
    "L’agenda est activé par défaut : avec un serveur MCP d’agenda autorisé et configuré, alerte dix minutes avant chaque rendez-vous, en lecture seule. Désactivez-le pour couper sa lecture.",
    "« Rappelle-moi dans deux minutes » crée un rappel AlbertBot, sans événement d'agenda. Il exige les notifications activées. Un rendez-vous demandé explicitement passe par l'agenda (MCP).",
    "De 22 h à 8 h, aucun bip, sauf avec « Bip aussi la nuit ». En mode Ne pas déranger, jamais de bip. Jamais de voix automatique : les notifications attendent dans la liste.",
];

const HOW_EN: [&str; 5] = [
    "AlbertBot never speaks on its own. A short press on the agent key, or \"read my notifications\", reads unread notifications. Esc stops reading: anything not read stays unread.",
    "Local notifications are on by default. Mission alerts are grouped. The overlay tracks active missions even with notifications off.",
    "Calendar checks are on by default: with an allowed and configured MCP calendar server, you get an alert ten minutes before each appointment, read-only. Turn them off to stop access.",
    "\"Remind me in two minutes\" creates an AlbertBot reminder, with no calendar event. It requires notifications to be on. An explicitly requested appointment goes through the calendar (MCP).",
    "From 10 PM to 8 AM, no beep, unless \"Beep at night too\" is on. In Do Not Disturb mode, never a beep. Never an automatic voice: notifications wait in the list.",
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
    if suspended { (tr("Reprendre", "Resume"), false) } else { (tr("Suspendre une heure", "Pause for one hour"), true) }
}

/// État en un mot, d'après les réglages appliqués.
fn state(enabled: bool, suspended: bool, unread: usize) -> (u32, String) {
    match (enabled, suspended, unread) {
        (false, ..) => (FAINT, tr("Désactivées", "Off").into()),
        (true, true, _) => (AMBER, tr("Suspendues pour une heure", "Paused for one hour").into()),
        (true, false, 0) => (GREEN, tr("Actives · aucune non lue", "On · none unread").into()),
        (true, false, 1) => (GREEN, tr("Actives · 1 non lue", "On · 1 unread").into()),
        (true, false, n) => (GREEN, crate::tr_fmt!("Actives · {n} non lues", "On · {n} unread")),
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
        ui::toggle(id, checked, disabled, cx.listener(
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
    ui::section(
        tr("Non lues", "Unread"),
        Some(tr(
            "Liste en lecture seule. Ces boutons agissent tout de suite, sans « Appliquer ».",
            "Read-only list. These buttons act at once, without \"Apply\".",
        )),
    )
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
                    d.child(ui::button("n-read", tr("Tout marquer comme lu", "Mark all as read"), Kind::Secondary).on_click(cx.listener(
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
        .when(more > 0, |d| d.child(ui::help(crate::tr_fmt!("Et {more} de plus, lues ensuite dans l'ordre.", "And {more} more, read next in order."))))
}

/// Libellé d'une surveillance : numéro, description et état.
fn watch_line(w: &crate::inbox::watch::Info) -> String {
    use crate::inbox::watch::Status;
    let (id, what) = (w.id, w.description());
    let state = match (w.paused, w.status) {
        (true, _) => tr(" · en pause", " · paused"),
        (false, Status::Pending) => tr(" · première vérification", " · first check"),
        (false, Status::Unavailable) => tr(" · source indisponible", " · source unavailable"),
        (false, Status::Active) => "",
    };
    crate::tr_fmt!("N° {id} · {what}", "No. {id} · {what}") + state
}

/// Serveurs proposés : ceux activés dans le brouillon, plus la sélection devenue invalide.
fn mcp_choices(chosen: &str, mut enabled: Vec<String>) -> (Vec<String>, bool) {
    let stale = !chosen.is_empty() && !enabled.iter().any(|n| n == chosen);
    if stale { enabled.push(chosen.into()); }
    (enabled, stale)
}

/// Choix d'un serveur MCP activé ; « Désactivé » = nom vide. Effet après « Appliquer ».
fn mcp_row(
    s: &Settings,
    cx: &mut Context<Settings>,
    id: &'static str,
    (title, about): (&'static str, &'static str),
    chosen: &str,
    field: fn(&mut Notifications) -> &mut String,
) -> Div {
    let off = !s.cfg.notifications.enabled;
    let (names, stale) = mcp_choices(chosen, s.cfg.mcp.iter().filter(|(_, m)| m.enabled).map(|(n, _)| n.clone()).collect());
    let none = names.is_empty();
    let options = std::iter::once((String::new(), tr("Désactivé", "Off").to_string())).chain(names.into_iter().map(|n| {
        let text = if stale && n == chosen { crate::tr_fmt!("{n} · indisponible", "{n} · unavailable") } else { n.clone() };
        (n, text)
    }));
    let picker = ui::segmented(options.enumerate().map(|(i, (value, text))| {
        ui::segment((id, i), text, value == chosen).when(!off, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                *field(&mut this.cfg.notifications) = value.clone();
                cx.notify();
            }))
        })
    }))
    .when(off, |d| d.opacity(0.5));
    ui::block(title)
        .py(px(14.))
        .border_t_1()
        .border_color(c(LINE))
        .child(ui::help(about))
        .child(picker)
        .when(none, |d| d.child(ui::help(tr("Aucun serveur MCP activé (page Serveurs MCP).", "No MCP server enabled (MCP servers page)."))))
}

/// Sources des surveillances. Désactivées par défaut ; effet après « Appliquer ».
fn sources(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let n = &s.cfg.notifications;
    let off = !n.enabled;
    div()
        .child(switch_row(
            cx,
            "n-rain",
            (tr("Pluie", "Rain"), tr(
                "« Préviens-moi quand il va pleuvoir à Lyon. » La ville dictée est envoyée à Open-Meteo.",
                "\"Notify me when it will rain in Lyon.\" The spoken city is sent to Open-Meteo.",
            )),
            n.rain,
            off,
            |n, v| n.rain = v,
        ))
        .child(switch_row(
            cx,
            "n-unreal",
            (tr("Compilations Unreal", "Unreal builds"), tr(
                "« Préviens-moi quand la compilation Unreal est finie. » Lit la fin du journal local UnrealBuildTool.",
                "\"Notify me when the Unreal build is done.\" Reads the end of the local UnrealBuildTool log.",
            )),
            n.unreal,
            off,
            |n, v| n.unreal = v,
        ))
        .child(mcp_row(s, cx, "n-printer", (tr("Imprimante 3D", "3D printer"), tr(
            "« Préviens-moi quand l’impression est finie. » Par le serveur MCP choisi.",
            "\"Notify me when the print is done.\" Through the chosen MCP server.",
        )), &n.printer_mcp, |n| &mut n.printer_mcp))
        .child(mcp_row(s, cx, "n-mail", (tr("E-mails", "Email"), tr(
            "« Préviens-moi quand je reçois un mail de Pierre. » Par le serveur MCP choisi.",
            "\"Notify me when I get an email from Pierre.\" Through the chosen MCP server.",
        )), &n.mail_mcp, |n| &mut n.mail_mcp))
        .child(mcp_row(s, cx, "n-stripe", ("Stripe", tr(
            "« Préviens-moi quand un paiement arrive sur Stripe. » Par le serveur MCP choisi.",
            "\"Notify me when a Stripe payment arrives.\" Through the chosen MCP server.",
        )), &n.stripe_mcp, |n| &mut n.stripe_mcp))
}

/// Surveillances : lecture de l'état en mémoire, sans I/O.
/// Pause, Reprendre et Supprimer agissent tout de suite, sans « Appliquer ».
fn watches(cx: &mut Context<Settings>) -> Div {
    use crate::inbox::watch::{self, Command};
    let list = watch::snapshot();
    let act = |cmd: Command| move |this: &mut Settings, e: &ClickEvent, _: &mut Window, cx: &mut Context<Settings>| {
        if e.click_count() != 1 { return; }
        this.note = watch::apply(cmd.clone());
        cx.notify();
    };
    ui::section(
        tr("Surveillances", "Watches"),
        Some(tr(
            "« Préviens-moi quand le fichier rapport.pdf arrive », ou « change ». Fichiers : dossier de travail, métadonnées seules. Autres sources : réglages ci-dessus. Créer ou reprendre exige les notifications activées.",
            "\"Notify me when the file report.pdf arrives\", or \"changes\". Files: working folder, metadata only. Other sources: settings above. Creating or resuming requires notifications on.",
        )),
    )
        .when(list.is_empty(), |d| d.child(ui::help(tr("Aucune surveillance.", "No watches."))))
        .when(!list.is_empty(), |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(c(LINE))
                    .children(list.iter().enumerate().map(|(i, w)| {
                        let id = w.id;
                        let (label, cmd) = if w.paused {
                            (tr("Reprendre", "Resume"), Command::Resume(id))
                        } else {
                            (tr("Pause", "Pause"), Command::Pause(id))
                        };
                        div()
                            .px(px(12.))
                            .py(px(6.))
                            .when(i > 0, |d| d.border_t_1().border_color(c(LINE_SOFT)))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .text_size(px(TEXT_META))
                                    .line_height(px(17.))
                                    .text_color(c(if w.paused { MUTED } else { TEXT }))
                                    .child(watch_line(w)),
                            )
                            .child(ui::button(("w-toggle", id), label, Kind::Secondary).on_click(cx.listener(act(cmd))))
                            .child(ui::button(("w-remove", id), tr("Supprimer", "Remove"), Kind::Danger).on_click(cx.listener(act(Command::Remove(id)))))
                    })),
            )
        })
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let n = &s.cfg.notifications;
    let off = !n.enabled;
    // Les actions immédiates suivent les réglages appliqués, pas ceux en cours d'édition.
    let live = crate::config::get().notifications.enabled;
    div()
        .child(ui::page_title("Notifications", tr("Missions · agenda · surveillances · écoute à la demande", "Missions · calendar · watches · listen on demand")))
        .child(
            ui::section(tr("Fonctionnement", "How it works"), None).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(if matches!(language(), Language::En) { HOW_EN } else { HOW }.iter().map(|&t| ui::help(t))),
            ),
        )
        .child(switch_row(
            cx,
            "n-enabled",
            ("Notifications", tr("Désactivé : rien n'est collecté ni signalé. Effet après « Appliquer ».", "Off: nothing is collected or announced. Takes effect after \"Apply\".")),
            n.enabled,
            false,
            |n, v| n.enabled = v,
        ))
        .child(switch_row(
            cx,
            "n-missions",
            ("Missions", tr("Fin ou échec d'une tâche de fond, groupés en une alerte.", "End or failure of a background task, grouped in one alert.")),
            n.missions,
            off,
            |n, v| n.missions = v,
        ))
        .child(switch_row(
            cx,
            "n-agenda",
            (tr("Agenda", "Calendar"), tr("Rendez-vous à venir, dix minutes avant. Lecture seule.", "Upcoming appointments, ten minutes ahead. Read-only.")),
            n.agenda,
            off,
            |n, v| n.agenda = v,
        ))
        .child(sources(s, cx))
        .child(switch_row(
            cx,
            "n-sound",
            (tr("Bip", "Beep"), tr("Bip discret à l'arrivée d'une notification, de 8 h à 22 h.", "Soft beep when a notification arrives, from 8 AM to 10 PM.")),
            n.sound,
            off,
            |n, v| n.sound = v,
        ))
        .child(switch_row(
            cx,
            "n-night",
            (
                tr("Bip aussi la nuit", "Beep at night too"),
                tr(
                    "Bip aussi de 22 h à 8 h. Jamais de voix ; le mode Ne pas déranger reste muet.",
                    "Beep from 10 PM to 8 AM too. Never a voice; Do Not Disturb mode stays silent.",
                ),
            ),
            n.night_sound,
            night_locked(n),
            |n, v| n.night_sound = v,
        ))
        .child(ui::setting_row(
            tr("Tester le bip", "Test beep"),
            tr("Joue le bip une fois. N'enregistre rien et n'active pas les alertes.", "Plays the beep once. Saves nothing and does not turn on alerts."),
            ui::button("n-chime", tr("Tester le bip", "Test beep"), Kind::Secondary).on_click(cx.listener(|this, _, _, _| {
                let speaker = &this.voice.speaker;
                let previewing = matches!(speaker.preview_status(), Ok(Some(_)));
                if may_test_chime(speaker.playing(), speaker.synthesizing(), previewing) {
                    speaker.notification_chime();
                }
            })),
        ))
        .when(live, |d| d.child(inbox(cx)))
        .child(watches(cx))
        .when(!live && n.enabled, |d| {
            d.child(div().pt(px(14.)).border_t_1().border_color(c(LINE)).child(ui::status(AMBER, tr("Appliquer pour activer les notifications", "Apply to turn on notifications"))))
        })
}

#[cfg(test)]
mod tests {
    // Imports explicites : le glob `gpui::*` apporte un attribut `test` qui masque celui de std.
    use super::{may_test_chime, mcp_choices, night_locked, pause_action, state, visible, HOW, SHOWN};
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
        let on = Notifications::default();
        assert!(!night_locked(&on));
        assert!(night_locked(&Notifications { sound: false, ..on.clone() }));
        assert!(night_locked(&Notifications { enabled: false, ..on }));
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

    #[test]
    fn mcp_choices_keep_only_a_stale_selection() {
        let on = || vec!["bambu".to_string(), "gmail".to_string()];
        assert_eq!(mcp_choices("", on()), (on(), false));
        assert_eq!(mcp_choices("gmail", on()), (on(), false));
        let (names, stale) = mcp_choices("ghost", on());
        assert!(stale);
        assert_eq!(names, ["bambu", "gmail", "ghost"]);
        assert_eq!(mcp_choices("", vec![]), (vec![], false));
    }
}
