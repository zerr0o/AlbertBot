//! Pages « Outils » et « Comportement » : réglages simples, un champ par valeur.
use gpui_component::{switch::Switch, Sizable as _};
use super::ui::{self, c, Kind};
use super::{field, field_on, input, line, set, Settings};
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};

pub struct Tools {
    new_dir: Entity<InputState>,
    timeout: Entity<InputState>,
}

pub struct Behavior {
    max_iters: Entity<InputState>,
    action_gap: Entity<InputState>,
    focus_settle: Entity<InputState>,
    type_delay: Entity<InputState>,
    preroll: Entity<InputState>,
    dump_frames: Entity<InputState>,
    /// Libellés des écrans, lus à l'ouverture de la fenêtre.
    monitors: Vec<String>,
}

const CORNERS: [(&str, &str); 4] = [("tl", "Haut gauche"), ("tr", "Haut droite"), ("bl", "Bas gauche"), ("br", "Bas droite")];

/// Nombre saisi ; une saisie invalide laisse la valeur précédente.
pub fn num<T: std::str::FromStr>(v: &str, slot: &mut T) {
    if let Ok(n) = v.trim().parse() {
        *slot = n;
    }
}

impl Tools {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            new_dir: field_on(window, cx, "C:/Users/moi/Documents/AlbertBot", line, |s, ev, _, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    add_dir(s, window, cx);
                }
            }),
            timeout: field(window, cx, "60", line, |s, v| {
                let v = v.trim();
                s.cfg.files.shell_timeout_s = if v.is_empty() { None } else { v.parse().ok().or(s.cfg.files.shell_timeout_s) };
            }),
        }
    }
}

impl Behavior {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            max_iters: field(window, cx, "24", line, |s, v| num(v, &mut s.cfg.agent.max_tool_iters)),
            action_gap: field(window, cx, "150", line, |s, v| num(v, &mut s.cfg.agent.action_gap_ms)),
            focus_settle: field(window, cx, "350", line, |s, v| num(v, &mut s.cfg.agent.focus_settle_ms)),
            type_delay: field(window, cx, "8", line, |s, v| num(v, &mut s.cfg.agent.type_delay_ms)),
            preroll: field(window, cx, "0.48", line, |s, v| num(v, &mut s.cfg.audio.preroll_s)),
            dump_frames: field(window, cx, "vide = désactivé", line, |s, v| s.cfg.agent.dump_frames = v.trim().to_string()),
            monitors: crate::hud::monitors()
                .iter()
                .enumerate()
                .map(|(i, m)| format!("Écran {} · {} × {}", i + 1, m.work.right - m.work.left, m.work.bottom - m.work.top))
                .collect(),
        }
    }
}

/// Remplit les champs depuis la configuration chargée.
pub fn load(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let cfg = s.cfg.clone();
    set(&s.tools.timeout, cfg.files.shell_timeout_s.map(|t| t.to_string()).unwrap_or_default(), window, cx);
    let b = &s.behavior;
    set(&b.max_iters, cfg.agent.max_tool_iters.to_string(), window, cx);
    set(&b.action_gap, cfg.agent.action_gap_ms.to_string(), window, cx);
    set(&b.focus_settle, cfg.agent.focus_settle_ms.to_string(), window, cx);
    set(&b.type_delay, cfg.agent.type_delay_ms.to_string(), window, cx);
    set(&b.preroll, cfg.audio.preroll_s.to_string(), window, cx);
    set(&b.dump_frames, cfg.agent.dump_frames, window, cx);
}

fn add_dir(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    let dir = s.tools.new_dir.read(cx).value().trim().to_string();
    if dir.is_empty() || s.cfg.files.allowed_dirs.contains(&dir) {
        return;
    }
    s.cfg.files.allowed_dirs.push(dir);
    set(&s.tools.new_dir, "", window, cx);
}

/// Champ numérique étroit suivi de son unité.
pub fn number(state: &Entity<InputState>, unit: &'static str) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().w(px(96.)).child(input(state, true)))
        .child(div().w(px(20.)).text_color(c(MUTED)).child(unit))
}

pub fn render_tools(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let dirs = &s.cfg.files.allowed_dirs;
    div()
        .child(ui::page_title("Outils", "Fichiers · commandes PowerShell"))
        .child(
            ui::section(
                "Dossiers autorisés",
                Some("Dans ces dossiers, l'agent lit, écrit, déplace, supprime et exécute sans demander. Ailleurs, il demande une confirmation vocale."),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(ui::help("Toujours autorisés : le dossier « travail » et le dossier « skills », à côté d'AlbertBot. Sans autre dossier, « travail » est le dossier de travail."))
                    .children(dirs.iter().enumerate().map(|(i, dir)| {
                        div()
                            .h(px(ROW_H))
                            .pl(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(RADIUS))
                            .bg(c(SURFACE))
                            .child(ui::mono(dir.clone()).flex_1().min_w(px(0.)).truncate().text_color(c(TEXT)))
                            .child(ui::button(("d-remove", i), "Retirer le dossier", Kind::Danger).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if i < this.cfg.files.allowed_dirs.len() {
                                        this.cfg.files.allowed_dirs.remove(i);
                                    }
                                    cx.notify();
                                },
                            )))
                    })),
            )
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().child(input(&s.tools.new_dir, true)))
                    .child(
                        ui::button("d-add", "Ajouter le dossier", Kind::Secondary)
                            .on_click(cx.listener(|this, _, window, cx| add_dir(this, window, cx))),
                    ),
            ),
        )
        .child(ui::setting_row(
            "Confirmation hors des dossiers autorisés",
            "Activé : hors des dossiers autorisés, l'agent demande un oui ou un non à voix haute ; un oui vaut pour la suite de la même tâche. Désactivé : il agit partout sans demander, avec vos droits.",
            Switch::new("ask-outside").small().checked(s.cfg.files.ask_outside).on_click(cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.files.ask_outside = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            "Délai maximal d'une commande",
            "Au-delà, la commande PowerShell est arrêtée. Vide : 60 s.",
            number(&s.tools.timeout, "s"),
        ))
}

pub fn render_behavior(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let b = &s.behavior;
    let corner = ui::segmented(CORNERS.iter().map(|&(value, text)| {
        ui::segment(SharedString::from(format!("corner-{value}")), text, s.cfg.hud.corner == value).on_click(
            cx.listener(move |this, _, _, cx| {
                this.cfg.hud.corner = value.to_string();
                cx.notify();
            }),
        )
    }));
    let names = std::iter::once("Écran principal".to_string()).chain(b.monitors.iter().cloned());
    let monitor = ui::segmented(names.enumerate().map(|(i, text)| {
        let n = i as u32;
        ui::segment(("monitor", i), text, s.cfg.hud.monitor == n).on_click(cx.listener(move |this, _, _, cx| {
            this.cfg.hud.monitor = n;
            cx.notify();
        }))
    }))
    .flex_wrap();
    div()
        .child(ui::page_title("Comportement", "HUD · actions sur le bureau · audio · diagnostic"))
        .child(ui::setting_row("Écran du HUD", "Écran où s'affiche la petite fenêtre d'état.", monitor))
        .child(ui::setting_row("Coin du HUD", "Position de la petite fenêtre d'état.", corner))
        .child(ui::setting_row(
            "Pilotage de l'écran",
            "Désactivé : l'agent ne capture plus l'écran et n'utilise plus la souris ni le clavier. Il garde les fichiers, le shell et les serveurs MCP.",
            Switch::new("computer-use").small().checked(s.cfg.agent.computer_use).on_click(cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.agent.computer_use = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            "Itérations d'outils max",
            "Nombre maximal d'appels d'outils pour une demande.",
            number(&b.max_iters, ""),
        ))
        .child(ui::setting_row(
            "Pause entre actions",
            "Entre deux actions d'un même computer_act.",
            number(&b.action_gap, "ms"),
        ))
        .child(ui::setting_row(
            "Pause après clic avant frappe",
            "Laisse au champ cliqué le temps de prendre le focus, sinon le début du texte est perdu.",
            number(&b.focus_settle, "ms"),
        ))
        .child(ui::setting_row(
            "Pause par caractère",
            "Après chaque caractère tapé. Augmentez-la pour les applications lentes.",
            number(&b.type_delay, "ms"),
        ))
        .child(ui::setting_row(
            "Pré-roll audio",
            "Son gardé avant l'appui sur la touche, pour ne pas couper le premier mot.",
            number(&b.preroll, "s"),
        ))
        .child(
            ui::section("Dossier des captures de diagnostic", Some("Chaque capture d'écran envoyée au modèle y est enregistrée. Vide : désactivé."))
                .child(input(&b.dump_frames, true)),
        )
}
