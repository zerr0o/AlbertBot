//! Page « Activité » : missions de fond (suivi, arrêt, reprise, décisions,
//! bilan), puis modèle et limites sous la liste.
use super::model::{effort_text, EFFORTS};
use super::pages::{num, number};
use super::ui::{self, c, Kind};
use super::{field, line, set, Settings};
use crate::config::Config;
use crate::i18n::tr;
use crate::subagents::{self, Info, State};
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::InputState;

pub struct Subagents {
    max_parallel: Entity<InputState>,
    max_iters: Entity<InputState>,
    compact: Entity<InputState>,
    /// Le plus récent d'abord.
    list: Vec<Info>,
    /// Identifiant de la rangée dépliée.
    open: Option<String>,
}

impl Subagents {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            max_parallel: field(window, cx, "3", line, |s, v| num(v, &mut s.cfg.subagents.max_parallel)),
            max_iters: field(window, cx, "200", line, |s, v| num(v, &mut s.cfg.subagents.max_tool_iters)),
            compact: field(window, cx, "80000", line, |s, v| num(v, &mut s.cfg.subagents.compact_tokens)),
            list: Vec::new(),
            open: None,
        }
    }

    pub fn reload(&mut self) {
        self.list = newest_first(subagents::snapshot());
    }
}

/// Remplit les champs depuis la configuration chargée.
pub fn load(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let a = s.cfg.subagents.clone();
    set(&s.subagents.max_parallel, a.max_parallel.to_string(), window, cx);
    set(&s.subagents.max_iters, a.max_tool_iters.to_string(), window, cx);
    set(&s.subagents.compact, a.compact_tokens.to_string(), window, cx);
}

/// Les sous-agents sont listés dans l'ordre de lancement : le dernier passe en haut.
fn newest_first(mut list: Vec<Info>) -> Vec<Info> {
    list.reverse();
    list
}

/// Fournisseur retenu et son modèle (`None` si absent ou vide).
fn chosen_model(cfg: &Config) -> (&str, Option<&str>) {
    let name = if cfg.subagents.provider.is_empty() { &cfg.brain.provider } else { &cfg.subagents.provider };
    let model = cfg.providers.get(name).map(|p| p.model.trim()).filter(|m| !m.is_empty());
    (name, model)
}

/// Libellé affiché ; `State::label` reste en français pour les messages techniques.
fn state_text(state: &State) -> &'static str {
    match state {
        State::Running => tr("en cours", "running"),
        State::Done => tr("terminé", "done"),
        State::Blocked => tr("bloqué", "blocked"),
        State::Failed => tr("échec", "failed"),
        State::Stopped => tr("arrêté", "stopped"),
        State::Interrupted => tr("interrompu", "interrupted"),
    }
}

fn color(state: &State) -> u32 {
    match state {
        State::Running => BLUE,
        State::Done => GREEN,
        State::Failed => RED,
        State::Stopped => FAINT,
        State::Interrupted | State::Blocked => AMBER,
    }
}

/// Résumé de tête : missions en cours et décisions en attente.
fn summary(list: &[Info]) -> String {
    let running = list.iter().filter(|i| i.state == State::Running).count();
    let waiting = list.iter().filter(|i| !i.decision.is_empty()).count();
    crate::tr_fmt!("{running} en cours · {waiting} à décider", "{running} running · {waiting} to decide")
}

/// Texte sur une seule ligne.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let names = std::iter::once(("", tr("Même que l'agent principal", "Same as main agent").to_string()))
        .chain(s.cfg.providers.keys().map(|n| (n.as_str(), n.clone())));
    let provider = ui::segmented(names.enumerate().map(|(i, (value, text))| {
        let pick = value.to_string();
        ui::segment(("sub-provider", i), text, s.cfg.subagents.provider == value).on_click(cx.listener(
            move |this, _, _, cx| {
                this.cfg.subagents.provider = pick.clone();
                cx.notify();
            },
        ))
    }))
    .flex_wrap();
    let (name, model) = chosen_model(&s.cfg);
    let model = match model {
        Some(m) => ui::mono(m.to_string()).text_color(c(MUTED)),
        None => ui::status(AMBER, crate::tr_fmt!(
            "Aucun modèle renseigné pour « {name} » (page Modèle).",
            "No model set for \"{name}\" (Model page).",
        )),
    };
    let effort = ui::segmented(EFFORTS.iter().map(|&(value, text)| {
        ui::segment(SharedString::from(format!("sub-effort-{text}")), effort_text(text), s.cfg.subagents.effort == value).flex_grow().on_click(
            cx.listener(move |this, _, _, cx| {
                this.cfg.subagents.effort = value.to_string();
                cx.notify();
            }),
        )
    }));
    let a = &s.subagents;
    div()
        .child(ui::page_title(tr("Activité", "Activity"), tr("Missions · décisions · réglages", "Missions · decisions · settings")))
        .child(ui::help(tr(
            "Les tâches longues tournent en missions de fond. Suivez, arrêtez ou reprenez-les ici : le bilan est le même qu'à la voix. Mêmes outils et autorisations que l'agent principal (PowerShell, MCP, dossiers), sauf Computer Use. Journal accessible si l’historique est activé.",
            "Long tasks run as background missions. Follow, stop or resume them here: the report is the same as by voice. Same tools and permissions as the main agent (PowerShell, MCP, folders), except Computer Use. The journal is available if history is on.",
        )).pb(px(18.)))
        .child(
            ui::section(
                tr("Missions", "Missions"),
                Some(tr(
                    "Plus récente en haut · cliquer ou Entrée pour déplier.",
                    "Newest first · click or press Enter to expand.",
                )),
            )
            .when(!a.list.is_empty(), |d| d.child(ui::status(FAINT, summary(&a.list))))
            .child(render_list(a, s.compact, cx)),
        )
        .child(ui::label(tr("Réglages des missions", "Mission settings")).pt(px(28.)).pb(px(10.)))
        .child(ui::section(tr("Fournisseur", "Provider"), Some(tr("Fournisseurs déclarés sur la page Modèle.", "Providers declared on the Model page."))).child(provider).child(model))
        .child(ui::section(
            tr("Effort de raisonnement par défaut", "Default reasoning effort"),
            Some(tr(
                "L’agent vocal peut choisir un autre niveau par tâche. « Non envoyé » laisse le fournisseur décider.",
                "The voice agent can choose another level per task. \"Not sent\" lets the provider decide.",
            )),
        ).child(effort.w_full().flex_wrap()))
        .child(ui::setting_row(
            tr("Missions en parallèle", "Parallel missions"),
            tr("Au-delà, l'agent principal attend la fin de l'une d'elles.", "Above this, the main agent waits for one to finish."),
            number(&a.max_parallel, ""),
        ))
        .child(ui::setting_row(
            tr("Étapes maximales par mission", "Maximum steps per mission"),
            tr("Nombre maximal d'appels au modèle pour une mission.", "Maximum number of model calls for one mission."),
            number(&a.max_iters, ""),
        ))
        .child(ui::setting_row(
            tr("Seuil de compactage", "Compaction threshold"),
            tr(
                "Au-delà de cette taille d'historique, la mission résume son travail et repart du résumé. Restez sous la fenêtre de contexte du modèle.",
                "Above this history size, the mission summarizes its work and continues from the summary. Stay below the model's context window.",
            ),
            number(&a.compact, "tokens"),
        ))
}

fn render_list(a: &Subagents, compact: bool, cx: &mut Context<Settings>) -> Div {
    if a.list.is_empty() {
        return ui::status(FAINT, tr("Aucune mission pour l'instant.", "No missions yet."));
    }
    div().flex().flex_col().children(a.list.iter().map(|info| {
        let open = a.open.as_deref() == Some(info.id.as_str());
        let key = info.id.clone();
        let stop_id = info.id.clone();
        let resume_id = info.id.clone();
        let row = ui::control(SharedString::from(format!("sub-{key}")))
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap(px(if compact { 8. } else { 12. }))
            .overflow_hidden()
            .cursor_pointer()
            .hover(|d| d.bg(c(SURFACE)))
            .child(div().w(px(10.)).flex_none().text_color(c(FAINT)).child(if open { "▾" } else { "▸" }))
            .child(ui::status(color(&info.state), state_text(&info.state)).w(px(96.)).flex_none())
            .child(ui::mono(info.id.clone()).w(px(36.)).flex_none().text_color(c(TEXT)))
            .when(!compact, |d| d.child(div().w(px(56.)).flex_none().text_size(px(TEXT_META)).text_color(c(FAINT)).child(format!("{} min", info.minutes))))
            .child(div().flex_1().min_w(px(0.)).truncate().text_color(c(MUTED)).child(one_line(&info.task)))
            .when(info.resumable, |d| {
                d.child(ui::button("sub-resume", tr("Reprendre", "Resume"), Kind::Secondary).on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if e.click_count() != 1 { return; }
                    this.page_focus.focus(window);
                    // En file seulement : le bilan arrivera comme pour la voix.
                    this.note = if crate::orchestrator::resume_mission(&resume_id) {
                        crate::tr_fmt!("Reprise de {resume_id} demandée.", "Resume of {resume_id} requested.")
                    } else {
                        crate::tr_fmt!("Reprise impossible pour {resume_id}.", "Could not resume {resume_id}.")
                    };
                    this.subagents.reload();
                    cx.notify();
                })))
            })
            .when(info.state == State::Running, |d| {
                d.child(ui::button("sub-stop", tr("Arrêter", "Stop"), Kind::Danger).on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if e.click_count() != 1 { return; }
                    this.page_focus.focus(window);
                    this.note = match subagents::stop(&stop_id) {
                        Ok(m) => crate::tr_fmt!("Mission {m}.", "Mission {m}."),
                        Err(e) => crate::tr_fmt!("Arrêt impossible : {e:#}", "Could not stop: {e:#}"),
                    };
                    this.subagents.reload();
                    cx.notify();
                })))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                let a = &mut this.subagents;
                a.open = if a.open.as_ref() == Some(&key) { None } else { Some(key.clone()) };
                cx.notify();
            }));
        let note = if info.last_note.is_empty() { tr("Aucune note pour l'instant.", "No notes yet.") } else { info.last_note.as_str() };
        let lines = |text: &str| text.lines().map(|l| div().w_full().child(l.to_string())).collect::<Vec<_>>();
        let heading = |text: &'static str| div().pt(px(8.)).text_color(c(FAINT)).child(text);
        div()
            .flex()
            .flex_col()
            .border_b_1()
            .border_color(c(LINE_SOFT))
            .child(row)
            // La décision reste visible même repliée : c'est ce qui attend l'utilisateur.
            .when(!info.decision.is_empty(), |d| {
                d.child(ui::status(AMBER, crate::tr_fmt!("À décider : {}", "To decide: {}", one_line(&info.decision))).ml(px(22.)).pb(px(8.)))
            })
            .when(open, |d| {
                d.child(
                    div()
                        .ml(px(if compact { 0. } else { 22. }))
                        .mb(px(8.))
                        .p(px(10.))
                        .rounded(px(RADIUS))
                        .bg(c(SURFACE))
                        .text_size(px(TEXT_META))
                        .text_color(c(TEXT))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .when(!info.outcome.is_empty(), |d| d.child(heading(tr("Bilan", "Outcome")).pt(px(0.))).children(lines(&info.outcome)))
                        .child(heading(tr("Tâche", "Task")).when(info.outcome.is_empty(), |d| d.pt(px(0.))))
                        .children(lines(&info.task))
                        .child(heading(tr("Dernière note", "Last note")))
                        .children(lines(note)),
                )
            })
    }))
}

#[cfg(test)]
mod tests {
    // Imports explicites : le glob `gpui::*` apporte un attribut `test` qui masque celui de std.
    use super::{chosen_model, newest_first, one_line, summary};
    use crate::config::{Config, Provider};
    use crate::subagents::{Info, State};

    #[test]
    fn model_follows_main_provider_unless_overridden() {
        let mut cfg = Config::default();
        cfg.brain.provider = "rapide".into();
        cfg.providers.insert("rapide".into(), Provider { model: "mini".into(), ..Provider::default() });
        cfg.providers.insert("fort".into(), Provider { model: " ".into(), ..Provider::default() });
        cfg.subagents.provider = String::new();
        assert_eq!(chosen_model(&cfg), ("rapide", Some("mini")));
        cfg.subagents.provider = "fort".into();
        assert_eq!(chosen_model(&cfg), ("fort", None));
        cfg.subagents.provider = "absent".into();
        assert_eq!(chosen_model(&cfg), ("absent", None));
    }

    #[test]
    fn newest_first_and_one_line() {
        let info = |id: &str| Info {
            id: id.into(), task: String::new(), state: State::Done, minutes: 0, last_note: String::new(),
            resumable: false, decision: String::new(), outcome: String::new(),
        };
        let ids: Vec<String> = newest_first(vec![info("s1"), info("s2")]).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["s2", "s1"]);
        // Une mission en cours et deux décisions en attente, quelle que soit la langue.
        let mut list = vec![info("s1"), info("s2"), info("s3")];
        list[0].state = State::Running;
        list[1].decision = "Valider ?".into();
        list[2].decision = "Choisir".into();
        let text = summary(&list);
        assert!(text.starts_with("1 ") && text.contains("· 2 "), "{text}");
        assert_eq!(one_line("Corrige\r\n  le  test\tvite"), "Corrige le test vite");
    }
}
