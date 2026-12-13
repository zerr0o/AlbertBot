//! Page « Sous-agents » : modèle et limites des tâches de fond, et suivi des
//! sous-agents en cours ou récents.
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
        .child(ui::page_title(tr("Sous-agents", "Subagents"), tr("Modèle · limites · en cours et récents", "Model · limits · running and recent")))
        .child(ui::help(tr(
            "L'agent principal délègue le développement et les tâches longues à des sous-agents. Ils travaillent en arrière-plan avec les fichiers, le shell et les serveurs MCP, sans piloter l'écran, puis lui rendent compte. Gardez un modèle rapide pour la voix et choisissez ici un modèle plus fort.",
            "The main agent delegates development and long tasks to subagents. They work in the background with files, the shell and MCP servers, without controlling the screen, then report back. Keep a fast model for voice and choose a stronger model here.",
        )).pb(px(18.)))
        .child(ui::section(tr("Fournisseur", "Provider"), Some(tr("Fournisseurs déclarés sur la page Modèle.", "Providers declared on the Model page."))).child(provider).child(model))
        .child(ui::section(
            tr("Effort de raisonnement par défaut", "Default reasoning effort"),
            Some(tr(
                "L’agent vocal peut choisir un autre niveau par tâche. « Non envoyé » laisse le fournisseur décider.",
                "The voice agent can choose another level per task. \"Not sent\" lets the provider decide.",
            )),
        ).child(effort.w_full().flex_wrap()))
        .child(ui::setting_row(
            tr("Sous-agents en parallèle", "Parallel subagents"),
            tr("Au-delà, l'agent principal doit attendre la fin de l'un d'eux.", "Above this, the main agent must wait for one of them to finish."),
            number(&a.max_parallel, ""),
        ))
        .child(ui::setting_row(
            tr("Étapes maximales par tâche", "Maximum steps per task"),
            tr("Nombre maximal d'appels au modèle pour une tâche.", "Maximum number of model calls for one task."),
            number(&a.max_iters, ""),
        ))
        .child(ui::setting_row(
            tr("Seuil de compactage", "Compaction threshold"),
            tr(
                "Au-delà de cette taille d'historique, le sous-agent résume son travail et repart du résumé. Restez sous la fenêtre de contexte du modèle.",
                "Above this history size, the subagent summarizes its work and continues from the summary. Stay below the model's context window.",
            ),
            number(&a.compact, "tokens"),
        ))
        .child(
            ui::section(
                tr("En cours et récents", "Running and recent"),
                Some(tr(
                    "Relu chaque seconde · le plus récent en haut · cliquer une ligne pour la déplier.",
                    "Refreshed every second · newest first · click a row to expand it.",
                )),
            )
            .child(render_list(a, cx)),
        )
}

fn render_list(a: &Subagents, cx: &mut Context<Settings>) -> Div {
    if a.list.is_empty() {
        return ui::status(FAINT, tr("Aucun sous-agent pour l'instant.", "No subagents yet."));
    }
    div().flex().flex_col().children(a.list.iter().map(|info| {
        let open = a.open.as_deref() == Some(info.id.as_str());
        let key = info.id.clone();
        let stop_id = info.id.clone();
        let row = ui::control(SharedString::from(format!("sub-{key}")))
            .h(px(ROW_H))
            .flex()
            .items_center()
            .gap(px(12.))
            .overflow_hidden()
            .cursor_pointer()
            .hover(|d| d.bg(c(SURFACE)))
            .child(div().w(px(10.)).flex_none().text_color(c(FAINT)).child(if open { "▾" } else { "▸" }))
            .child(ui::status(color(&info.state), state_text(&info.state)).w(px(96.)).flex_none())
            .child(ui::mono(info.id.clone()).w(px(36.)).flex_none().text_color(c(TEXT)))
            .child(div().w(px(56.)).flex_none().text_size(px(TEXT_META)).text_color(c(FAINT)).child(format!("{} min", info.minutes)))
            .child(div().flex_1().min_w(px(0.)).truncate().text_color(c(MUTED)).child(one_line(&info.task)))
            .when(info.state == State::Running, |d| {
                d.child(ui::button("sub-stop", tr("Arrêter", "Stop"), Kind::Danger).on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    if e.click_count() != 1 { return; }
                    this.page_focus.focus(window);
                    this.note = match subagents::stop(&stop_id) {
                        Ok(m) => crate::tr_fmt!("Sous-agent {m}.", "Subagent {m}."),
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
        div().flex().flex_col().border_b_1().border_color(c(LINE_SOFT)).child(row).when(open, |d| {
            let lines = |text: &str| text.lines().map(|l| div().w_full().child(l.to_string())).collect::<Vec<_>>();
            d.child(
                div()
                    .ml(px(22.))
                    .mb(px(8.))
                    .p(px(10.))
                    .rounded(px(RADIUS))
                    .bg(c(SURFACE))
                    .text_size(px(TEXT_META))
                    .text_color(c(TEXT))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_color(c(FAINT)).child(tr("Tâche", "Task")))
                    .children(lines(&info.task))
                    .child(div().pt(px(8.)).text_color(c(FAINT)).child(tr("Dernière note", "Last note")))
                    .children(lines(note)),
            )
        })
    }))
}

#[cfg(test)]
mod tests {
    // Imports explicites : le glob `gpui::*` apporte un attribut `test` qui masque celui de std.
    use super::{chosen_model, newest_first, one_line};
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
        let info = |id: &str| Info { id: id.into(), task: String::new(), state: State::Done, minutes: 0, last_note: String::new() };
        let ids: Vec<String> = newest_first(vec![info("s1"), info("s2")]).into_iter().map(|i| i.id).collect();
        assert_eq!(ids, ["s2", "s1"]);
        assert_eq!(one_line("Corrige\r\n  le  test\tvite"), "Corrige le test vite");
    }
}
