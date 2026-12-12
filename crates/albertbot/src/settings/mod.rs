//! Fenêtre de réglages, ouverte depuis l'icône de la zone de notification.
//! Édite `albertbot.toml`, range les clés API dans le gestionnaire
//! d'identifiants Windows, teste les serveurs MCP et suit le journal.
//! « Appliquer » écrit le fichier et applique les réglages tout de suite.

mod install;
mod journal;
mod keys;
mod model;
mod notifications;
mod pages;
mod servers;
mod skills;
mod subagents;
mod transcription;
mod ui;
mod voice;

use crate::config::{self, Config};
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Root, Theme, ThemeMode};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use ui::{c, Kind};

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Install,
    Transcription,
    Model,
    Subagents,
    Voice,
    Notifications,
    Keys,
    Tools,
    Servers,
    Skills,
    Behavior,
    Journal,
}

const PAGES: [(Page, &str); 12] = [
    (Page::Install, "Installation"),
    (Page::Transcription, "Transcription"),
    (Page::Model, "Modèle"),
    (Page::Subagents, "Sous-agents"),
    (Page::Voice, "Voix"),
    (Page::Notifications, "Notifications"),
    (Page::Keys, "Touches"),
    (Page::Tools, "Outils"),
    (Page::Servers, "Serveurs MCP"),
    (Page::Skills, "Skills"),
    (Page::Behavior, "Comportement"),
    (Page::Journal, "Journal"),
];

pub struct Settings {
    path: PathBuf,
    cfg: Config,
    /// Dernier état appliqué : sert à détecter les modifications.
    saved: Config,
    load_error: Option<String>,
    page: Page,
    /// Résultat de la dernière action.
    note: String,
    /// Les réglages d'AlbertBot diffèrent de ceux que cette fenêtre a chargés.
    external: bool,
    /// Moment du dernier « Appliquer ».
    applied_at: Option<std::time::Instant>,
    model: model::Model,
    subagents: subagents::Subagents,
    voice: voice::Voice,
    tools: pages::Tools,
    servers: servers::Servers,
    skills: skills::Skills,
    behavior: pages::Behavior,
    keys: keys::Keys,
    journal: journal::Journal,
}

/// Runtime du processus, pour les appels réseau et MCP ; le résultat revient
/// à l'interface par un `JoinHandle`, que gpui sait attendre.
pub fn tokio() -> &'static tokio::runtime::Runtime {
    crate::runtime()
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

/// Enregistre une clé dans le gestionnaire d'identifiants Windows (vide :
/// l'efface) et renvoie le message à afficher. La valeur n'est jamais réaffichée.
pub fn store_secret(name: &str, key: &str) -> String {
    match crate::secrets::store(name, key) {
        Ok(()) if key.is_empty() => "Clé effacée.".into(),
        Ok(()) => "Clé enregistrée dans le gestionnaire d'identifiants Windows.".into(),
        Err(e) => format!("La clé n'a pas pu être enregistrée : {e:#}"),
    }
}

/// Bloc « Clé API » : état, champ masqué, boutons. `store(…, true, …)` efface.
pub fn key_block(
    cx: &mut Context<Settings>,
    field: &Entity<InputState>,
    stored: bool,
    id: &'static str,
    store: fn(&mut Settings, bool, &mut Window, &mut Context<Settings>),
) -> Div {
    let status = if stored { ui::status(GREEN, "Clé enregistrée") } else { ui::status(FAINT, "Aucune clé enregistrée") };
    ui::block("Clé API")
        .child(status)
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().child(input(field, false)))
                .child(
                    ui::button((id, 0usize), "Enregistrer la clé", Kind::Secondary)
                        .on_click(cx.listener(move |this, _, window, cx| store(this, false, window, cx))),
                )
                .when(stored, |d| {
                    d.child(
                        ui::button((id, 1usize), "Effacer la clé", Kind::Danger)
                            .on_click(cx.listener(move |this, _, window, cx| store(this, true, window, cx))),
                    )
                }),
        )
        .child(ui::help("Rangée dans le gestionnaire d'identifiants Windows, jamais dans albertbot.toml. Effet immédiat."))
}

/// Remplace le texte d'un champ (changement de sélection).
pub fn set(state: &Entity<InputState>, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let value = value.into();
    state.update(cx, |s, cx| s.set_value(value, window, cx));
}

/// Affiche une page après avoir relu ce qu'elle montre.
fn go(s: &mut Settings, page: Page) {
    if s.page == Page::Voice && page != Page::Voice {
        s.voice.speaker.stop_preview();
    }
    s.page = page;
    match page {
        Page::Journal => s.journal.reload(),
        Page::Subagents => s.subagents.reload(),
        Page::Voice => voice::reload(s),
        Page::Skills => skills::reload(s),
        _ => {}
    }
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
            page: if crate::models::transcription_installed() { Page::Model } else { Page::Install },
            note: String::new(),
            external: false,
            applied_at: None,
            model: model::Model::new(window, cx),
            subagents: subagents::Subagents::new(window, cx),
            voice: voice::Voice::new(window, cx),
            tools: pages::Tools::new(window, cx),
            servers: servers::Servers::new(window, cx),
            skills: skills::Skills::default(),
            behavior: pages::Behavior::new(window, cx),
            keys: keys::Keys::new(window, cx),
            journal: journal::Journal::new(window, cx),
        };
        this.fill(window, cx);
        // Deux fois par seconde : suit les réglages changés ailleurs (l'agent
        // peut modifier le fichier et le recharger), relit le journal et les
        // sous-agents, et redessine la page (avancement d'un téléchargement).
        cx.spawn_in(window, async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(500)).await;
                let alive = this.update_in(cx, |s, window, cx| {
                    s.follow_external(window, cx);
                    match s.page {
                        Page::Journal => s.journal.reload(),
                        Page::Subagents => s.subagents.reload(),
                        _ => {}
                    }
                    cx.notify();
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

    /// Remplit les champs de toutes les pages depuis `self.cfg`.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        model::select(self, None, window, cx);
        servers::select(self, None, window, cx);
        pages::load(self, window, cx);
        keys::load(self, window, cx);
        voice::load(self, window, cx);
        subagents::load(self, window, cx);
    }

    /// Les réglages d'AlbertBot ont changé hors de cette fenêtre (l'agent a
    /// ajouté un serveur MCP, par exemple). Sans modification en cours, la
    /// fenêtre les reprend. Sinon elle prévient : « Appliquer » les écraserait.
    fn follow_external(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Juste après « Appliquer », AlbertBot n'a pas encore pris les nouveaux réglages.
        if self.applied_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        let live = config::get();
        self.external = *live != self.saved;
        if self.external && !self.dirty() {
            self.reload_live(window, cx);
        }
    }

    /// Abandonne les modifications en cours et reprend les réglages d'AlbertBot.
    fn reload_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cfg = (*config::get()).clone();
        self.saved = self.cfg.clone();
        self.external = false;
        self.fill(window, cx);
        self.note = "Réglages rechargés : ils avaient changé hors de cette fenêtre.".into();
    }

    /// Écrit le fichier puis applique les réglages à AlbertBot, sans redémarrage.
    fn apply(&mut self) {
        if let Err(e) = self.cfg.save(&self.path) {
            self.note = format!("Échec de l'enregistrement : {e:#}");
            return;
        }
        self.saved = self.cfg.clone();
        self.load_error = None;
        self.external = false;
        self.applied_at = Some(std::time::Instant::now());
        crate::orchestrator::apply_config(self.cfg.clone());
        self.note = "Réglages enregistrés et appliqués.".into();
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
                        go(this, page);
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
        let (color, word) = if self.external {
            (RED, "Réglages changés ailleurs · Appliquer écraserait ces changements")
        } else if self.dirty() {
            (AMBER, "Modifications non appliquées")
        } else {
            (GREEN, "Appliqué")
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
                            .child(self.note.clone()),
                    ),
            )
            .when(self.external, |d| {
                d.child(ui::button("reload", "Recharger", Kind::Secondary).on_click(cx.listener(|this, _, window, cx| {
                    this.reload_live(window, cx);
                    cx.notify();
                })))
            })
            .child(ui::button("apply", "Appliquer", Kind::Primary).on_click(cx.listener(|this, _, _, cx| {
                this.apply();
                cx.notify();
            })))
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            Page::Install => install::render(self, cx),
            Page::Transcription => transcription::render(self, cx),
            Page::Model => model::render(self, window, cx),
            Page::Subagents => subagents::render(self, cx),
            Page::Voice => voice::render(self, cx),
            Page::Notifications => notifications::render(self, cx),
            Page::Keys => keys::render(self, cx),
            Page::Tools => pages::render_tools(self, cx),
            Page::Servers => servers::render(self, cx),
            Page::Skills => skills::render(self, cx),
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
                                .child(ui::status(RED, format!("{e}. Appliquer remplacera ce fichier."))),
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

struct Speaker(std::sync::Arc<crate::voice::Voice>);
impl gpui::Global for Speaker {}

/// Initialisation unique, au démarrage de l'application gpui.
pub fn init(cx: &mut App, voice: std::sync::Arc<crate::voice::Voice>) {
    cx.set_global(Speaker(voice));
    gpui_component::init(cx);
    apply_theme(cx);
}

thread_local! {
    /// Fenêtre de réglages ouverte, s'il y en a une (thread de l'interface).
    static WINDOW: std::cell::Cell<Option<AnyWindowHandle>> = const { std::cell::Cell::new(None) };
}

/// Ouvre la fenêtre de réglages, ou met au premier plan celle déjà ouverte.
/// Une nouvelle fenêtre relit `albertbot.toml`.
pub fn open(cx: &mut App) {
    if let Some(handle) = WINDOW.get()
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(1120.), px(780.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("AlbertBot · réglages".into()), ..Default::default() }),
        is_resizable: false,
        ..Default::default()
    };
    let opened = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| Settings::new(window, cx));
        cx.new(|cx| Root::new(view, window, cx))
    });
    match opened {
        Ok(handle) => WINDOW.set(Some(handle.into())),
        Err(e) => eprintln!("[réglages] fenêtre impossible : {e:#}"),
    }
}

#[cfg(test)]
mod tests {
    // Imports explicites : le glob `gpui::*` apporte un attribut `test` qui masque celui de std.
    use super::{unique_name, PAGES};
    use crate::theme::ROW_H;
    use std::collections::BTreeMap;

    #[test]
    fn navigation_fits_the_window_without_scrolling() {
        // En-tête 67 px, lignes de ROW_H séparées de 2 px, pied « Fichier » ~64 px.
        let n = PAGES.len() as f32;
        let nav = 67. + n * ROW_H + (n - 1.) * 2. + 64.;
        // Fenêtre de 780 px, barre de titre comprise (marge large).
        assert!(nav <= 780. - 48., "navigation de {nav} px");
        assert_eq!(PAGES.len(), 12);
    }

    #[test]
    fn unique_name_skips_taken_names() {
        let mut map = BTreeMap::new();
        assert_eq!(unique_name(&map, "openai"), "openai");
        map.insert("openai".to_string(), ());
        map.insert("openai-2".to_string(), ());
        assert_eq!(unique_name(&map, "openai"), "openai-3");
    }
}
