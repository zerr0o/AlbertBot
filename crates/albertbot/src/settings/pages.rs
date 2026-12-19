//! Pages « Outils » et « Comportement » : réglages simples, un champ par valeur.
use super::ui::{self, c, Kind};
use super::{field, field_on, input, line, set, Settings};
use crate::i18n::tr;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};

pub struct Tools {
    pub(super) new_dir: Entity<InputState>,
    timeout: Entity<InputState>,
}

pub struct Behavior {
    max_iters: Entity<InputState>,
    action_gap: Entity<InputState>,
    focus_settle: Entity<InputState>,
    type_delay: Entity<InputState>,
    preroll: Entity<InputState>,
    pub(super) dump_frames: Entity<InputState>,
    pub(super) monitors: Vec<crate::hud::Monitor>,
}

const CORNERS: [(&str, &str, &str); 4] = [
    ("tl", "Haut gauche", "Top left"),
    ("tr", "Haut droite", "Top right"),
    ("bl", "Bas gauche", "Bottom left"),
    ("br", "Bas droite", "Bottom right"),
];

/// Nombre saisi ; une saisie invalide laisse la valeur précédente.
pub fn num<T: std::str::FromStr>(v: &str, slot: &mut T) {
    if let Ok(n) = v.trim().parse() {
        *slot = n;
    }
}

impl Tools {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            new_dir: field_on(window, cx, tr("C:/Users/moi/Documents/AlbertBot", "C:/Users/me/Documents/AlbertBot"), line, |s, ev, _, window, cx| {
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
            dump_frames: field(window, cx, tr("vide = désactivé", "empty = off"), line, |s, v| s.cfg.agent.dump_frames = v.trim().to_string()),
            monitors: crate::hud::monitors(),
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

const NO_CONFIRM_FR: &str = "Désactivé par défaut. Activé : Albert et les missions de fond utilisent les outils activés sans jamais demander, y compris PowerShell, les opérations hors des dossiers autorisés et les processus de fond. Les réglages ci-dessous sont ignorés mais conservés ; désactivez puis appliquez pour les rétablir. Attention : effets irréversibles possibles (suppression, écrasement, envoi), commandes hors des dossiers autorisés, aucun bac à sable. Aucun droit Windows supplémentaire : vos droits actuels seulement.";
const NO_CONFIRM_EN: &str = "Off by default. On: Albert and background missions use enabled tools without ever asking, including PowerShell, operations outside the allowed folders and background processes. The settings below are ignored but kept; turn off and apply to restore them. Warning: effects can be irreversible (deletion, overwrite, sending), commands can run outside the allowed folders, no sandbox. No extra Windows rights: your current rights only.";

pub fn render_tools(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let dirs = &s.cfg.files.allowed_dirs;
    // Prioritaire sans effacer : les choix ci-dessous sont grisés mais conservés.
    let all = s.cfg.files.no_confirmations;
    div()
        .child(ui::page_title(tr("Outils", "Tools"), tr("Fichiers · commandes PowerShell", "Files · PowerShell commands")))
        .child(
            ui::section(
                tr("Dossiers autorisés", "Allowed folders"),
                Some(tr(
                    "Les outils de fichiers peuvent lire, écrire, déplacer et supprimer ici sans demander. PowerShell se règle plus bas. Les outils MCP activés sont directs. Le contrôle du PC se règle dans Comportement.",
                    "File tools can read, write, move and delete here without asking. PowerShell is set below. Enabled MCP tools run directly. Manage computer use in Behavior.",
                )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(ui::help(tr(
                        "Toujours autorisés : le dossier « travail » et le dossier « skills », à côté d'AlbertBot. Sans autre dossier, « travail » est le dossier de travail.",
                        "Always allowed: the \"travail\" and \"skills\" folders next to AlbertBot. With no other folder, \"travail\" is the working folder.",
                    )))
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
                            .child(ui::button(("d-remove", i), tr("Retirer le dossier", "Remove folder"), Kind::Danger).on_click(cx.listener(
                                move |this, e: &ClickEvent, window, cx| {
                                    if e.click_count() != 1 { return; }
                                    this.page_focus.focus(window);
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
                    .child(input(&s.tools.new_dir, true).flex_1().min_w(px(0.)))
                    .child(
                        ui::button("d-add", tr("Ajouter le dossier", "Add folder"), Kind::Secondary)
                            .on_click(cx.listener(|this, _, window, cx| add_dir(this, window, cx))),
                    ),
            ),
        )
        .child(ui::setting_row(
            tr("Sans confirmation", "No confirmations"),
            tr(NO_CONFIRM_FR, NO_CONFIRM_EN),
            ui::toggle("no-confirmations", all, false, cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.files.no_confirmations = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            tr("Confirmation hors des dossiers autorisés", "Confirm outside allowed folders"),
            tr(
                "Désactivé par défaut : les outils de fichiers accèdent à tous vos dossiers sans demander. Activez puis appliquez pour qu’une opération hors de ces dossiers exige un oui. Un refus arrête la demande.",
                "Off by default: file tools can access all your folders without asking. Turn on and apply so each operation outside these folders requires a yes. A refusal stops the request.",
            ),
            ui::toggle("ask-outside", s.cfg.files.ask_outside && !all, all, cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.files.ask_outside = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            tr("Confirmer chaque commande PowerShell", "Confirm each PowerShell command"),
            tr(
                "Désactivé : l’agent principal exécute PowerShell sans demander, avec vos droits Windows actuels. Une commande peut modifier ou supprimer des fichiers hors des dossiers autorisés. Activez puis appliquez pour demander un accord à chaque commande. S’applique aussi aux missions de fond et aux lancements ou arrêts de processus de fond.",
                "Off: the main agent runs PowerShell without asking, with your current Windows rights. A command can change or delete files outside the allowed folders. Turn on and apply to approve each command. Also applies to background missions and to starting or stopping background processes.",
            ),
            ui::toggle("ask-powershell", s.cfg.files.ask_powershell && !all, all, cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.files.ask_powershell = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            tr("Délai maximal d'une commande", "Command timeout"),
            tr(
                "Commandes courtes seulement : au-delà, la commande PowerShell est arrêtée. Les processus de fond n’ont pas de délai. Vide : 60 s.",
                "Short commands only: after this time, the PowerShell command is stopped. Background processes have no timeout. Empty: 60 s.",
            ),
            number(&s.tools.timeout, "s"),
        ))
}

pub fn render_behavior(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let b = &s.behavior;
    let corner = ui::segmented(CORNERS.iter().map(|&(value, fr, en)| {
        ui::segment(SharedString::from(format!("corner-{value}")), tr(fr, en), s.cfg.hud.corner == value).on_click(
            cx.listener(move |this, _, _, cx| {
                this.cfg.hud.corner = value.to_string();
                cx.notify();
            }),
        )
    }));
    let selected = s.cfg.hud.selected(&b.monitors);
    let choices = std::iter::once((tr("Écran principal", "Main display").to_string(), String::new()))
        .chain(b.monitors.iter().enumerate().map(|(i, m)| {
            let size = format!("{} × {}", m.screen.right - m.screen.left, m.screen.bottom - m.screen.top);
            let tag = m.id.get(..6).map(|id| format!(" · {}", id.to_uppercase())).unwrap_or_default();
            (crate::tr_fmt!("Écran {} · {}{}", "Display {} · {}{}", i + 1, size, tag), m.id.clone())
        }));
    let monitor = ui::segmented(choices.enumerate().map(|(i, (text, id))| {
        ui::segment(("monitor", i), text, selected == Some(i)).on_click(cx.listener(move |this, _, _, cx| {
            this.cfg.hud.select(i, &id);
            cx.notify();
        }))
    }))
    .flex_wrap();
    let help = if selected.is_none() {
        tr("Écran enregistré absent. Le bandeau reste sur le principal en attendant son retour.",
           "Saved display unavailable. The HUD uses the main display until it returns.")
    } else {
        tr("Le code identifie l’écran même si Windows change son numéro. Sans code, seul le numéro est mémorisé.",
           "The code identifies the display even if Windows renumbers it. Without a code, only the number is saved.")
    };
    div()
        .child(ui::page_title(tr("Comportement", "Behavior"), tr("HUD · actions sur le bureau · audio · diagnostic", "HUD · desktop actions · audio · diagnostics")))
        .child(ui::section(tr("Écran du HUD", "HUD display"), Some(help)).child(monitor))
        .child(ui::section(tr("Coin du HUD", "HUD corner"), Some(tr("En veille, le point vert indique le total des missions actives et notifications non lues. Il s’efface près du pointeur.", "In standby, the green dot shows the total of active missions and unread notifications. It fades near the pointer."))).child(corner))
        .child(ui::setting_row(
            tr("Contrôle du PC", "Computer use"),
            tr(
                "Activé par défaut, à la demande seulement : seul l’agent principal peut lister et activer les fenêtres, voir l’écran, cliquer et taper sans confirmation. « Regarde ça » envoie la sélection au modèle ; « Regarde cette fenêtre » envoie une image de la zone active. Le bandeau indique la destination. Échap arrête la demande. Désactivez puis appliquez pour retirer l’accès.",
                "On by default, on request only: only the main agent can list and focus windows, see the screen, click and type without confirmation. “Look at this” sends the selection to the model. “Look at this window” sends an image of the active window. The overlay shows the destination. Esc stops the request. Turn off and apply to revoke access.",
            ),
            ui::toggle("computer-use", s.cfg.agent.computer_use, false, cx.listener(
                |this, checked: &bool, _, cx| {
                    this.cfg.agent.computer_use = *checked;
                    cx.notify();
                },
            )),
        ))
        .child(ui::setting_row(
            tr("Itérations d'outils max", "Max tool iterations"),
            tr("Nombre maximal d'appels d'outils pour une demande.", "Maximum number of tool calls for one request."),
            number(&b.max_iters, ""),
        ))
        .child(ui::setting_row(
            tr("Pause entre actions", "Pause between actions"),
            tr("Entre deux actions d'un même computer_act.", "Between two actions of the same computer_act."),
            number(&b.action_gap, "ms"),
        ))
        .child(ui::setting_row(
            tr("Pause après clic avant frappe", "Pause after click before typing"),
            tr(
                "Laisse au champ cliqué le temps de prendre le focus, sinon le début du texte est perdu.",
                "Gives the clicked field time to take focus, so the start of the text is not lost.",
            ),
            number(&b.focus_settle, "ms"),
        ))
        .child(ui::setting_row(
            tr("Pause par caractère", "Pause per character"),
            tr("Après chaque caractère tapé. Augmentez-la pour les applications lentes.", "After each typed character. Increase it for slow apps."),
            number(&b.type_delay, "ms"),
        ))
        .child(ui::setting_row(
            tr("Pré-roll audio", "Audio pre-roll"),
            tr(
                "Son gardé avant l'appui sur la touche, pour ne pas couper le premier mot.",
                "Audio kept from before the key press, so the first word is not cut.",
            ),
            number(&b.preroll, "s"),
        ))
        .child(
            ui::section(
                tr("Dossier des captures de diagnostic", "Diagnostic screenshot folder"),
                Some(tr(
                    "Si Journal → Conserver les captures est activé, chaque image y est exportée sans limite de durée. Dossier vide : aucun export. Effacement manuel.",
                    "With History → Keep screenshots on, each image is exported here indefinitely. Leave blank for no exports. Delete exports manually.",
                )),
            )
                .child(input(&b.dump_frames, true)),
        )
}

#[cfg(test)]
mod tests {
    use super::{NO_CONFIRM_FR, NO_CONFIRM_EN};

    #[test]
    fn no_confirm_warning_names_every_risk() {
        for needle in ["Désactivé par défaut", "missions", "conservés", "rétablir", "irréversibles", "hors des dossiers autorisés", "aucun bac à sable", "Aucun droit Windows supplémentaire"] {
            assert!(NO_CONFIRM_FR.contains(needle), "{needle}");
        }
        for needle in ["Off by default", "missions", "kept", "restore", "irreversible", "outside the allowed folders", "no sandbox", "No extra Windows rights"] {
            assert!(NO_CONFIRM_EN.contains(needle), "{needle}");
        }
    }
}
