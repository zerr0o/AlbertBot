//! albertbot-tools : app de réglages d'AlbertBot. Édite `albertbot.toml`, range
//! les clés API dans le gestionnaire d'identifiants Windows, teste les serveurs
//! MCP et suit le journal. AlbertBot lit sa configuration au démarrage : un
//! changement ne prend effet qu'après relance.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod journal;
mod model;
mod pages;
mod servers;
mod ui;

use albertbot::config::{self, Config};
use albertbot::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Root, Theme, ThemeMode};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use ui::{c, Kind};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Model,
    Tools,
    Servers,
    Behavior,
    Journal,
}

const PAGES: [(Page, &str); 5] = [
    (Page::Model, "Modèle"),
    (Page::Tools, "Outils"),
    (Page::Servers, "Serveurs MCP"),
    (Page::Behavior, "Comportement"),
    (Page::Journal, "Journal"),
];

pub struct Settings {
    path: PathBuf,
    cfg: Config,
    /// Dernier état écrit sur disque : sert à détecter les modifications.
    saved: Config,
    load_error: Option<String>,
    page: Page,
    /// Résultat de la dernière action (enregistrement, relance).
    note: String,
    model: model::Model,
    tools: pages::Tools,
    servers: servers::Servers,
    behavior: pages::Behavior,
    journal: journal::Journal,
}

/// Runtime tokio partagé pour les appels réseau et MCP ; le résultat revient à
/// l'interface par un `JoinHandle`, que gpui sait attendre.
pub fn tokio() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Runtime::new().expect("runtime tokio"))
}

/// Champ texte gpui-component ; `on` reçoit chaque événement avec la valeur courante.
pub fn field_on(
    window: &mut Window,
    cx: &mut Context<Settings>,
    placeholder: &'static str,
    build: fn(InputState) -> InputState,
    on: impl Fn(&mut Settings, &InputEvent, &str, &mut Window, &mut Context<Settings>) + 'static,
) -> Entity<InputState> {
    let state = cx.new(|cx| build(InputState::new(window, cx).placeholder(placeholder)));
    cx.subscribe_in(&state, window, move |this, state, ev, window, cx| {
        let value = state.read(cx).value();
        on(this, ev, &value, window, cx);
        cx.notify();
    })
    .detach();
    state
}

/// Champ appliqué à la configuration à chaque frappe.
pub fn field(
    window: &mut Window,
    cx: &mut Context<Settings>,
    placeholder: &'static str,
    build: fn(InputState) -> InputState,
    apply: fn(&mut Settings, &str),
) -> Entity<InputState> {
    field_on(window, cx, placeholder, build, move |this, ev, value, _, _| {
        if let InputEvent::Change = ev {
            apply(this, value)
        }
    })
}

pub fn line(s: InputState) -> InputState {
    s
}

/// Rendu d'un champ : 32 px, texte 13 px ; `mono` pour chemins, URL et commandes.
pub fn input(state: &Entity<InputState>, mono: bool) -> Input {
    Input::new(state)
        .h(px(CONTROL_H))
        .text_size(px(TEXT_READ))
        .when(mono, |i| i.font_family(FONT_MONO).text_size(px(TEXT_UI)))
}

/// Remplace le texte d'un champ (changement de sélection).
pub fn set(state: &Entity<InputState>, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let value = value.into();
    state.update(cx, |s, cx| s.set_value(value, window, cx));
}

/// `base`, sinon `base-2`, `base-3`… : premier nom libre de la table.
pub fn unique_name<V>(map: &BTreeMap<String, V>, base: &str) -> String {
    (1..)
        .map(|i| if i == 1 { base.to_string() } else { format!("{base}-{i}") })
        .find(|n| !map.contains_key(n))
        .expect("nom libre")
}

impl Settings {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = config::path();
        let (cfg, load_error) = Config::load(&path);
        let mut this = Self {
            path,
            saved: if load_error.is_some() { Config::default() } else { cfg.clone() },
            cfg,
            load_error,
            page: Page::Model,
            note: String::new(),
            model: model::Model::new(window, cx),
            tools: pages::Tools::new(window, cx),
            servers: servers::Servers::new(window, cx),
            behavior: pages::Behavior::new(window, cx),
            journal: journal::Journal::new(window, cx),
        };
        model::select(&mut this, None, window, cx);
        servers::select(&mut this, None, window, cx);
        pages::load(&mut this, window, cx);
        // Le journal se relit chaque seconde, seulement quand il est affiché.
        cx.spawn(async move |this, cx| {
            loop {
                Timer::after(Duration::from_secs(1)).await;
                let alive = this.update(cx, |s, cx| {
                    if s.page == Page::Journal {
                        s.journal.reload();
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        this
    }

    fn dirty(&self) -> bool {
        self.cfg != self.saved
    }

    fn save(&mut self) -> bool {
        match self.cfg.save(&self.path) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.load_error = None;
                self.note = "Configuration enregistrée.".into();
                true
            }
            Err(e) => {
                self.note = format!("Échec de l'enregistrement : {e:#}");
                false
            }
        }
    }

    /// Enregistre, arrête AlbertBot puis relance `albertbot.exe` voisin, détaché.
    fn save_and_relaunch(&mut self) {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if !self.save() {
            return;
        }
        // Code de sortie ignoré : AlbertBot peut ne pas tourner.
        let _ = std::process::Command::new("taskkill")
            .args(["/IM", "albertbot.exe", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        let exe = std::env::current_exe().unwrap_or_default().with_file_name("albertbot.exe");
        let started = std::process::Command::new(&exe)
            .current_dir(exe.parent().unwrap_or(&exe))
            .creation_flags(DETACHED_PROCESS)
            .spawn();
        self.note = match started {
            Ok(_) => "Configuration enregistrée · AlbertBot relancé.".into(),
            Err(e) => format!("Configuration enregistrée, mais {} n'a pas démarré : {e}", exe.display()),
        };
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> Div {
        div()
            .w(px(232.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(SIDEBAR))
            .border_r_1()
            .border_color(c(LINE_SOFT))
            .child(
                div()
                    .h(px(67.))
                    .px(px(20.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(2.))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(TEXT)).child("AlbertBot"))
                    .child(div().text_size(px(TEXT_META)).text_color(c(MUTED)).child("Réglages")),
            )
            .child(
                div().flex_1().px(px(10.)).flex().flex_col().gap(px(2.)).children(PAGES.iter().map(|&(page, name)| {
                    ui::list_row(name, self.page == page).child(name).on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        if page == Page::Journal {
                            this.journal.reload();
                        }
                        cx.notify();
                    }))
                })),
            )
            .child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(c(LINE_SOFT))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(TEXT_CAPTION)).text_color(c(FAINT)).child("Fichier"))
                    .child(ui::mono(self.path.display().to_string()).text_size(px(TEXT_CAPTION)).text_color(c(MUTED)).truncate()),
            )
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> Div {
        let (color, word) = if self.dirty() {
            (AMBER, "Modifications non enregistrées")
        } else {
            (GREEN, "Enregistré")
        };
        div()
            .h(px(56.))
            .flex_none()
            .px(px(24.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_t_1()
            .border_color(c(LINE))
            .bg(c(BG))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(ui::status(color, word).text_color(c(TEXT)))
                    .child(
                        div()
                            .text_size(px(TEXT_CAPTION))
                            .text_color(c(FAINT))
                            .truncate()
                            .child(if self.note.is_empty() {
                                "Les changements s'appliquent au prochain démarrage d'AlbertBot.".to_string()
                            } else {
                                self.note.clone()
                            }),
                    ),
            )
            .child(
                ui::button("relaunch", "Enregistrer et relancer AlbertBot", Kind::Secondary)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.save_and_relaunch();
                        cx.notify();
                    })),
            )
            .child(ui::button("save", "Enregistrer", Kind::Primary).on_click(cx.listener(|this, _, _, cx| {
                this.save();
                cx.notify();
            })))
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            Page::Model => model::render(self, window, cx),
            Page::Tools => pages::render_tools(self, cx),
            Page::Servers => servers::render(self, cx),
            Page::Behavior => pages::render_behavior(self, cx),
            Page::Journal => journal::render(self, cx),
        };
        div()
            .size_full()
            .flex()
            .font_family(FONT_UI)
            .text_size(px(TEXT_UI))
            .text_color(c(TEXT))
            .bg(c(BG))
            .child(self.render_nav(cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .when_some(self.load_error.clone(), |d, e| {
                        d.child(
                            div()
                                .px(px(24.))
                                .py(px(10.))
                                .border_b_1()
                                .border_color(c(LINE))
                                .child(ui::status(RED, format!("{e}. Enregistrer remplacera ce fichier."))),
                        )
                    })
                    .child(
                        div()
                            .id("page")
                            .flex_1()
                            .min_h(px(0.))
                            .overflow_y_scroll()
                            .child(div().max_w(px(880.)).px(px(32.)).pt(px(28.)).pb(px(32.)).child(page)),
                    )
                    .child(self.render_bar(cx)),
            )
    }
}

/// Impose les jetons Studio aux composants gpui-component (champs, interrupteurs).
fn apply_theme(cx: &mut App) {
    let t = Theme::global_mut(cx);
    t.mode = ThemeMode::Dark;
    t.font_family = FONT_UI.into();
    t.font_size = px(14.);
    t.mono_font_family = FONT_MONO.into();
    t.radius = px(RADIUS);
    t.radius_lg = px(RADIUS_CARD);
    t.shadow = false;
    let h = |hex: u32| -> Hsla { rgb(hex).into() };
    t.background = h(BG);
    t.foreground = h(TEXT);
    t.muted = h(SURFACE);
    t.muted_foreground = h(MUTED);
    t.border = h(LINE);
    t.input = h(LINE);
    t.ring = h(ACCENT);
    t.caret = h(TEXT);
    t.selection = h(ACCENT).opacity(0.3);
    t.primary = h(ACCENT);
    t.primary_hover = h(ACCENT_STRONG);
    t.primary_active = h(ACCENT_STRONG);
    t.primary_foreground = h(ACCENT_INK);
    t.secondary = h(SURFACE);
    t.secondary_hover = h(SURFACE_HOVER);
    t.secondary_active = h(SURFACE_HOVER);
    t.secondary_foreground = h(TEXT);
    t.accent = h(SURFACE_HOVER);
    t.accent_foreground = h(TEXT);
    t.popover = h(SURFACE_RAISED);
    t.popover_foreground = h(TEXT);
    t.list_hover = h(SURFACE_HOVER);
    t.list_active = h(ACCENT_BG);
    t.danger = h(RED);
    t.switch = h(LINE);
    t.switch_thumb = h(TEXT);
    t.scrollbar = transparent_black();
    t.scrollbar_thumb = h(LINE);
    t.scrollbar_thumb_hover = h(FAINT);
}

fn main() {
    Application::new().run(|cx: &mut App| {
        gpui_component::init(cx);
        apply_theme(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1120.), px(780.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("AlbertBot · réglages".into()), ..Default::default() }),
            window_min_size: Some(size(px(860.), px(560.))),
            ..Default::default()
        };
        let opened = cx.open_window(options, |window, cx| {
            let view = cx.new(|cx| Settings::new(window, cx));
            cx.new(|cx| Root::new(view, window, cx))
        });
        if let Err(e) = opened {
            eprintln!("[albertbot-tools] fenêtre impossible : {e:#}");
            cx.quit();
        }
    });
}

#[cfg(test)]
mod tests {
    // Imports explicites : le glob `gpui::*` apporte un attribut `test` qui masque celui de std.
    use super::unique_name;
    use std::collections::BTreeMap;

    #[test]
    fn unique_name_skips_taken_names() {
        let mut map = BTreeMap::new();
        assert_eq!(unique_name(&map, "openai"), "openai");
        map.insert("openai".to_string(), ());
        map.insert("openai-2".to_string(), ());
        assert_eq!(unique_name(&map, "openai"), "openai-3");
    }
}
