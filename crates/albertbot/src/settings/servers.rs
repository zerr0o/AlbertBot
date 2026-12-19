//! Page « Serveurs MCP » : serveurs stdio ou HTTP, test de connexion et liste
//! blanche d'outils.
use super::ui::{self, c, Kind};
use super::{field, field_on, input, line, lines, set, unique_name, Settings};
use crate::config::McpServer;
use crate::i18n::tr;
use crate::theme::*;
use crate::tools::mcp;
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputEvent, InputState};
use std::collections::BTreeMap;

pub enum Probe {
    Running,
    /// Outils annoncés : (nom, description).
    Done(Vec<(String, String)>),
    Failed(String),
}

pub struct Servers {
    selected: String,
    /// Type affiché ; AlbertBot choisit HTTP dès que `url` est rempli.
    http: bool,
    name: Entity<InputState>,
    command: Entity<InputState>,
    args: Entity<InputState>,
    env: Entity<InputState>,
    url: Entity<InputState>,
    headers: Entity<InputState>,
    /// Dernier test de chaque serveur, gardé pendant la session.
    probes: BTreeMap<String, Probe>,
}

fn current(s: &mut Settings) -> Option<&mut McpServer> {
    s.cfg.mcp.get_mut(&s.servers.selected)
}

/// Placeholders traduits : nom, arguments, variables, URL.
fn hints() -> [&'static str; 4] {
    [
        tr("nom", "name"),
        tr("-y @modelcontextprotocol/server-filesystem C:/travail", "-y @modelcontextprotocol/server-filesystem C:/work"),
        tr("CLE=valeur", "KEY=value"),
        tr("https://exemple.com/mcp", "https://example.com/mcp"),
    ]
}

impl Servers {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let [name, args, env, url] = hints();
        Self {
            selected: String::new(),
            http: false,
            name: field_on(window, cx, name, line, |s, ev, v, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    rename(s, v, window, cx);
                }
            }),
            command: field(window, cx, "npx", line, |s, v| {
                if let Some(m) = current(s) {
                    m.command = v.trim().to_string();
                }
            }),
            args: field(window, cx, args, lines, |s, v| {
                if let Some(m) = current(s) {
                    m.args = parse_args(v);
                }
            }),
            env: field(window, cx, env, lines, |s, v| {
                if let Some(m) = current(s) {
                    m.env = parse_pairs(v, '=');
                }
            }),
            url: field(window, cx, url, line, |s, v| {
                if let Some(m) = current(s) {
                    m.url = v.trim().to_string();
                }
            }),
            headers: field(window, cx, "Authorization: Bearer …", lines, |s, v| {
                if let Some(m) = current(s) {
                    m.headers = parse_pairs(v, ':');
                }
            }),
            probes: BTreeMap::new(),
        }
    }
}

/// Arguments : un par ligne si le texte a plusieurs lignes, sinon séparés par
/// des espaces, les guillemets regroupant un argument qui contient des espaces.
pub fn parse_args(text: &str) -> Vec<String> {
    if text.trim().contains('\n') {
        return text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
    }
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut started = false;
    for ch in text.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut cur));
                    started = false;
                }
            }
            c => {
                cur.push(c);
                started = true;
            }
        }
    }
    if started {
        args.push(cur);
    }
    args
}

/// Une paire par ligne, `CLE=valeur` ou `Nom: valeur` selon `sep` ; les lignes
/// sans séparateur ou sans clé sont ignorées.
pub fn parse_pairs(text: &str, sep: char) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|l| l.split_once(sep))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

fn pairs_text(map: &BTreeMap<String, String>, sep: &str) -> String {
    map.iter().map(|(k, v)| format!("{k}{sep}{v}")).collect::<Vec<_>>().join("\n")
}

/// Ajoute l'outil à la liste blanche, ou l'en retire.
fn toggle(list: &mut Vec<String>, tool: &str) {
    match list.iter().position(|t| t == tool) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(tool.to_string()),
    }
}

/// Réapplique les placeholders après un changement de langue.
pub fn placeholders(s: &Settings, window: &mut Window, cx: &mut App) {
    let f = &s.servers;
    for (state, text) in [&f.name, &f.args, &f.env, &f.url].into_iter().zip(hints()) {
        state.update(cx, |i, cx| i.set_placeholder(text, window, cx));
    }
}

pub fn select(s: &mut Settings, name: Option<String>, window: &mut Window, cx: &mut Context<Settings>) {
    let name = name
        .filter(|n| s.cfg.mcp.contains_key(n))
        .or_else(|| s.cfg.mcp.keys().next().cloned())
        .unwrap_or_default();
    let m = s.cfg.mcp.get(&name).cloned().unwrap_or_default();
    s.servers.selected = name.clone();
    s.servers.http = !m.url.is_empty();
    let f = &s.servers;
    set(&f.name, name, window, cx);
    set(&f.command, m.command, window, cx);
    set(&f.args, m.args.join("\n"), window, cx);
    set(&f.env, pairs_text(&m.env, "="), window, cx);
    set(&f.url, m.url, window, cx);
    set(&f.headers, pairs_text(&m.headers, ": "), window, cx);
}

fn rename(s: &mut Settings, new: &str, window: &mut Window, cx: &mut Context<Settings>) {
    let new = new.trim();
    let old = s.servers.selected.clone();
    if old.is_empty() || new == old {
        return;
    }
    if new.is_empty() || s.cfg.mcp.contains_key(new) {
        s.note = crate::tr_fmt!("Nom refusé : « {new} » est vide ou déjà pris.", "Name rejected: \"{new}\" is empty or already used.");
        set(&s.servers.name, old, window, cx);
        return;
    }
    let m = s.cfg.mcp.remove(&old).unwrap_or_default();
    s.cfg.mcp.insert(new.to_string(), m);
    if let Some(p) = s.servers.probes.remove(&old) {
        s.servers.probes.insert(new.to_string(), p);
    }
    s.servers.selected = new.to_string();
}

/// Change de type ; les champs de l'autre type sont vidés, sinon AlbertBot
/// choisirait HTTP dès qu'une URL traîne.
fn set_type(s: &mut Settings, http: bool, window: &mut Window, cx: &mut Context<Settings>) {
    if s.servers.http == http {
        return;
    }
    s.servers.http = http;
    let f = &s.servers;
    let cleared: &[&Entity<InputState>] = if http { &[&f.command, &f.args, &f.env] } else { &[&f.url, &f.headers] };
    for state in cleared {
        set(state, "", window, cx);
    }
}

/// Serveurs activés, ceux que « Actualiser la découverte » teste.
fn enabled(mcp: &BTreeMap<String, McpServer>) -> Vec<String> {
    mcp.iter().filter(|(_, m)| m.enabled).map(|(n, _)| n.clone()).collect()
}

/// Connecte le serveur `name` tel qu'il est édité et liste ses outils.
fn test(s: &mut Settings, name: String, cx: &mut Context<Settings>) {
    let Some(cfg) = s.cfg.mcp.get(&name).cloned() else { return };
    s.servers.probes.insert(name.clone(), Probe::Running);
    let job = crate::runtime().spawn(async move {
        match mcp::probe(&cfg).await {
            // Le serveur est arrêté ici, dans le runtime, à la fin du bloc.
            Ok((_server, tools)) => Ok(tools.into_iter().map(|(n, d, _, _)| (n, d)).collect()),
            Err(e) => Err(format!("{e:#}")),
        }
    });
    cx.spawn(async move |this, cx| {
        let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = this.update(cx, |s, cx| {
            let probe = match result {
                Ok(tools) => Probe::Done(tools),
                Err(e) => Probe::Failed(e),
            };
            s.servers.probes.insert(name, probe);
            cx.notify();
        });
    })
    .detach();
}

fn state_color(s: &Settings, name: &str) -> u32 {
    match s.servers.probes.get(name) {
        _ if !s.cfg.mcp[name].enabled => FAINT,
        Some(Probe::Running) => BLUE,
        Some(Probe::Done(_)) => GREEN,
        Some(Probe::Failed(_)) => RED,
        None => FAINT,
    }
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let list = div()
        .when(!s.compact, |d| d.w(px(208.)))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(s.cfg.mcp.iter().map(|(name, m)| {
            let n = name.clone();
            ui::list_row(SharedString::from(format!("s-{name}")), *name == s.servers.selected)
                .child(ui::dot(state_color(s, name)))
                .child(div().flex_1().truncate().child(name.clone()))
                .child(
                    div()
                        .text_size(px(TEXT_CAPTION))
                        .text_color(c(FAINT))
                        .child(if m.enabled { tr("activé", "enabled") } else { tr("désactivé", "disabled") }),
                )
                .on_click(cx.listener(move |this, _, window, cx| select(this, Some(n.clone()), window, cx)))
        }))
        .child(div().pt(px(8.)).child(ui::button("s-add", tr("Ajouter un serveur", "Add server"), Kind::Secondary).on_click(
            cx.listener(|this, e: &ClickEvent, window, cx| {
                if e.click_count() != 1 { return; }
                let name = unique_name(&this.cfg.mcp, "serveur");
                this.cfg.mcp.insert(name.clone(), McpServer::default());
                select(this, Some(name), window, cx);
            }),
        )));

    let detail = if s.servers.selected.is_empty() {
        div().child(ui::help(tr(
            "Aucun serveur. Ajoutez-en un pour donner de nouveaux outils à AlbertBot.",
            "No servers. Add one to give AlbertBot new tools.",
        )))
    } else {
        render_detail(s, cx)
    };

    div()
        .child(ui::page_title(tr("Serveurs MCP", "MCP servers"), tr("Les outils activés s’exécutent sans confirmation, y compris en écriture.", "Enabled tools run without confirmation, including writes.")))
        .child(ui::help(crate::tr_fmt!("Connecteurs créés sur demande : {}. Activation manuelle uniquement.",
            "Connectors built on request: {}. Manual activation only.", crate::config::mcp_dir().display())))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.)).flex_wrap()
                .pb(px(14.))
                .child(ui::button("s-refresh", tr("Reconnecter les serveurs", "Reconnect servers"), Kind::Secondary).on_click(cx.listener(
                    |this, e: &ClickEvent, _, cx| {
                        if e.click_count() != 1 { return; }
                        crate::orchestrator::refresh();
                        this.note = tr("Reconnexion demandée avec les réglages appliqués.", "Reconnection requested with the applied settings.").into();
                        cx.notify();
                    },
                )))
                .child(ui::button("s-discover", tr("Actualiser la découverte", "Refresh discovery"), Kind::Secondary).on_click(cx.listener(
                    |this, e: &ClickEvent, _, cx| {
                        if e.click_count() != 1 { return; }
                        for name in enabled(&this.cfg.mcp) {
                            test(this, name, cx);
                        }
                        cx.notify();
                    },
                )))
                .child(div().flex_1().min_w(px(0.)).child(ui::help(tr(
                    "Actualiser : relit les outils de chaque serveur dans cette fenêtre. Reconnecter : relance les serveurs utilisés par AlbertBot.",
                    "Refresh: reloads the tools of each server in this window. Reconnect: restarts the servers that AlbertBot uses.",
                )))),
        )
        .child(
            div()
                .flex()
                .when(s.compact, |d| d.flex_col())
                .gap(px(20.))
                .py(px(18.))
                .border_t_1()
                .border_color(c(LINE))
                .child(list)
                .child(div().when(!s.compact, |d| d.flex_1()).min_w(px(0.)).child(detail)),
        )
}

fn lines_input(state: &Entity<InputState>) -> Div {
    ui::input_target(Input::new(state).font_family(FONT_MONO).text_size(px(TEXT_UI)))
}

fn render_detail(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let f = &s.servers;
    let m = &s.cfg.mcp[&f.selected];
    let enabled = div()
        .h(px(CONTROL_H))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            ui::toggle("s-enabled", m.enabled, false, cx.listener(|this, checked: &bool, _, cx| {
                    if let Some(m) = current(this) {
                        m.enabled = *checked;
                    }
                    cx.notify();
                })),
        )
        .child(div().text_color(c(MUTED)).child(tr("Activé", "Enabled")));

    let kind = ui::segmented([("stdio", false), ("HTTP", true)].map(|(text, http)| {
        ui::segment(SharedString::from(format!("type-{text}")), text, f.http == http)
            .on_click(cx.listener(move |this, _, window, cx| set_type(this, http, window, cx)))
    }));

    let transport = if f.http {
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(ui::block("URL").child(input(&f.url, true)))
            .child(
                ui::block(tr("En-têtes", "Headers"))
                    .child(lines_input(&f.headers))
                    .child(ui::help(tr("Un par ligne : Nom: valeur.", "One per line: Name: value."))),
            )
    } else {
        div()
            .flex()
            .flex_col()
            .gap(px(18.))
            .child(
                ui::block(tr("Commande", "Command"))
                    .child(input(&f.command, true))
                    .child(ui::help(tr(
                        "Lancée par cmd /C : npx, uvx et les scripts .cmd fonctionnent.",
                        "Run by cmd /C: npx, uvx and .cmd scripts work.",
                    ))),
            )
            .child(ui::block("Arguments").child(lines_input(&f.args)).child(ui::help(tr(
                "Un par ligne, ou séparés par des espaces. Guillemets pour un argument qui contient des espaces.",
                "One per line, or separated by spaces. Use quotes for an argument that contains spaces.",
            ))))
            .child(
                ui::block(tr("Variables d'environnement", "Environment variables"))
                    .child(lines_input(&f.env))
                    .child(ui::help(tr("Une par ligne : CLE=valeur.", "One per line: KEY=value."))),
            )
    };

    let probe = f.probes.get(&f.selected);
    let outcome = match probe {
        None => ui::status(FAINT, tr("Pas encore testé", "Not tested yet")),
        Some(Probe::Running) => ui::status(BLUE, tr("Connexion…", "Connecting…")),
        Some(Probe::Done(t)) => {
            let pl = if t.len() > 1 { "s" } else { "" };
            ui::status(GREEN, crate::tr_fmt!("Connecté · {} outil{pl}", "Connected · {} tool{pl}", t.len()))
        }
        Some(Probe::Failed(e)) => ui::status(RED, crate::tr_fmt!("Échec · {e}", "Failed · {e}")),
    };
    let running = matches!(probe, Some(Probe::Running));

    // Outils annoncés, plus ceux de la liste blanche que le serveur n'annonce pas (ou pas encore).
    let mut tools: Vec<(String, String)> = match probe {
        Some(Probe::Done(t)) => t.clone(),
        _ => Vec::new(),
    };
    for name in &m.tools {
        if !tools.iter().any(|(n, _)| n == name) {
            tools.push((name.clone(), tr("Absent du dernier test", "Missing from the last test").into()));
        }
    }
    let summary = match (m.tools.len(), tools.len()) {
        (_, 0) => tr("Testez le serveur pour lister ses outils.", "Test the server to list its tools.").to_string(),
        (0, n) => crate::tr_fmt!("Aucune case cochée : les {n} outils sont exposés.", "No box checked: all {n} tools are exposed."),
        (k, n) => {
            let pl = if k > 1 { "s" } else { "" };
            crate::tr_fmt!("{k} outil{pl} exposé{pl} sur {n}.", "{k} of {n} tool{pl} exposed.")
        }
    };

    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(16.))
                .child(ui::block(tr("Nom", "Name")).flex_1().child(input(&f.name, false)))
                .child(enabled),
        )
        .child(ui::block("Type").child(div().flex().child(kind)))
        .child(transport)
        .child(
            div().flex().items_center().gap(px(12.)).child(
                ui::button("s-test", tr("Tester", "Test"), Kind::Secondary).on_click(cx.listener(move |this, _, _, cx| {
                    if !running {
                        test(this, this.servers.selected.clone(), cx);
                        cx.notify();
                    }
                })),
            )
            .child(div().flex_1().min_w(px(0.)).child(outcome)),
        )
        .child(
            ui::block(tr("Outils exposés", "Exposed tools"))
                .child(ui::status(AMBER, tr(
                    "Chaque outil exposé allonge le prompt et ralentit la première réponse.",
                    "Each exposed tool makes the prompt longer and slows the first response.",
                )))
                .child(ui::help(summary))
                .child(div().flex().flex_col().gap(px(2.)).children(tools.into_iter().map(|(name, description)| {
                    let checked = m.tools.contains(&name);
                    let tool = name.clone();
                    ui::list_row(SharedString::from(format!("t-{name}")), false)
                        .child(ui::checkbox(checked))
                        .child(ui::mono(name).flex_none().text_color(c(TEXT)))
                        .child(div().flex_1().min_w(px(0.)).truncate().text_size(px(TEXT_META)).child(description))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(m) = current(this) {
                                toggle(&mut m.tools, &tool);
                            }
                            cx.notify();
                        }))
                }))),
        )
        .child(div().child(
            ui::button("s-remove", tr("Supprimer le serveur", "Remove server"), Kind::Danger).on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                if e.click_count() != 1 { return; }
                this.page_focus.focus(window);
                let name = this.servers.selected.clone();
                this.cfg.mcp.remove(&name);
                this.servers.probes.remove(&name);
                select(this, None, window, cx);
            })),
        ))
}

#[cfg(test)]
mod tests {
    use super::{enabled, pairs_text, parse_args, parse_pairs, toggle};
    use crate::config::McpServer;
    use std::collections::BTreeMap;

    #[test]
    fn args_split_on_spaces_with_quotes() {
        assert_eq!(parse_args("-y  pkg \"C:/Mes documents\" \"\""), ["-y", "pkg", "C:/Mes documents", ""]);
        assert!(parse_args("   ").is_empty());
    }

    #[test]
    fn args_one_per_line_keep_spaces() {
        assert_eq!(parse_args("-y\nC:/Mes documents\n\n"), ["-y", "C:/Mes documents"]);
    }

    #[test]
    fn pairs_parse_env_and_headers() {
        let env = parse_pairs("A=1\nB = x=y\nsans\n=vide", '=');
        assert_eq!(env.len(), 2);
        assert_eq!(env["B"], "x=y");
        let headers = parse_pairs("Authorization: Bearer t", ':');
        assert_eq!(headers["Authorization"], "Bearer t");
        assert_eq!(parse_pairs(&pairs_text(&env, "="), '='), env);
    }

    #[test]
    fn discovery_tests_only_enabled_servers() {
        let off = McpServer { enabled: false, ..McpServer::default() };
        let on = McpServer { enabled: true, ..McpServer::default() };
        let mcp = BTreeMap::from([("b".to_string(), on.clone()), ("a".to_string(), off), ("c".to_string(), on)]);
        assert_eq!(enabled(&mcp), ["b", "c"]);
    }

    #[test]
    fn toggle_adds_then_removes() {
        let mut list = vec!["a".to_string()];
        toggle(&mut list, "b");
        toggle(&mut list, "a");
        assert_eq!(list, ["b"]);
    }
}
