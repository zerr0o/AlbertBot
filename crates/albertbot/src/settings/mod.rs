//! Fenêtre de réglages, ouverte depuis l'icône de la zone de notification.
//! Édite `albertbot.toml`, range les clés API dans le gestionnaire
//! d'identifiants Windows, teste les serveurs MCP et suit le journal.
//! « Appliquer » écrit le fichier et applique les réglages tout de suite.

mod install;
mod journal;
mod keys;
mod choices;
mod decision_picker;
mod model;
mod notifications;
mod pages;
mod servers;
mod skills;
mod subagents;
mod transcription;
mod ui;
mod startup;
mod updates;
mod voice;

use crate::config::{self, Config};
use crate::i18n::{tr, Language};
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
    Decisions,
    Subagents,
    Voice,
    Notifications,
    Keys,
    Tools,
    Servers,
    Skills,
    Behavior,
    Journal,
    Updates,
}

const PAGES: [(Page, &str, &str); 14] = [
    (Page::Install, "Installation", "Installation"),
    (Page::Transcription, "Transcription", "Transcription"),
    (Page::Model, "Modèle", "Model"),
    (Page::Decisions, "Décision", "Decision"),
    (Page::Subagents, "Sous-agent", "Subagent"),
    (Page::Voice, "Voix", "Voice"),
    (Page::Notifications, "Notifications", "Notifications"),
    (Page::Keys, "Touches", "Shortcuts"),
    (Page::Tools, "Outils", "Tools"),
    (Page::Servers, "Serveurs MCP", "MCP servers"),
    (Page::Skills, "Skills", "Skills"),
    (Page::Behavior, "Comportement", "Behavior"),
    (Page::Journal, "Journal", "History"),
    (Page::Updates, "Mises à jour", "Updates"),
];

pub struct Settings {
    path: PathBuf,
    focus: FocusHandle,
    page_focus: FocusHandle,
    nav_scroll: ScrollHandle,
    page_scroll: ScrollHandle,
    compact: bool,
    save_error: Option<&'static str>,
    cfg: Config,
    /// Dernier état appliqué : sert à détecter les modifications.
    saved: Config,
    new_profile: bool,
    load_error: Option<String>,
    page: Page,
    /// Résultat de la dernière action.
    note: String,
    /// Les réglages d'AlbertBot diffèrent de ceux que cette fenêtre a chargés.
    external: bool,
    /// Moment du dernier « Appliquer ».
    applied_at: Option<std::time::Instant>,
    model: model::Model,
    decisions: decision_picker::Decisions,
    subagents: subagents::Subagents,
    voice: voice::Voice,
    tools: pages::Tools,
    servers: servers::Servers,
    skills: skills::Skills,
    behavior: pages::Behavior,
    keys: keys::Keys,
    journal: journal::Journal,
    updates: updates::Check,
    startup: startup::Startup,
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

use std::convert::identity as line;

pub fn lines(s: InputState) -> InputState {
    s.auto_grow(2, 8)
}

/// Rendu d'un champ : 32 px, texte 13 px ; `mono` pour chemins, URL et commandes.
pub fn input(state: &Entity<InputState>, mono: bool) -> Div {
    ui::input_target(Input::new(state)
        .h(px(CONTROL_H))
        .text_size(px(TEXT_READ))
        .when(mono, |i| i.font_family(FONT_MONO).text_size(px(TEXT_UI))))
}

/// Enregistre une clé dans le gestionnaire d'identifiants Windows (vide :
/// l'efface) et renvoie le message à afficher. La valeur n'est jamais réaffichée.
pub fn store_secret(name: &str, key: &str) -> String {
    match crate::secrets::store(name, key) {
        Ok(()) if key.is_empty() => tr("Clé effacée.", "Key removed.").into(),
        Ok(()) => tr("Clé enregistrée dans le gestionnaire d'identifiants Windows.", "Key saved in Windows Credential Manager.").into(),
        Err(e) => crate::tr_fmt!("La clé n'a pas pu être enregistrée : {e:#}", "Could not save the key: {e:#}"),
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
    let status = if stored { ui::status(GREEN, tr("Clé enregistrée", "Key saved")) } else { ui::status(FAINT, tr("Aucune clé enregistrée", "No saved key")) };
    ui::block(tr("Clé API", "API key"))
        .child(status)
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(input(field, false).flex_1().min_w(px(0.)))
                .child(
                    ui::button((id, 0usize), tr("Enregistrer la clé", "Save key"), Kind::Secondary)
                        .on_click(cx.listener(move |this, _, window, cx| store(this, false, window, cx))),
                )
                .when(stored, |d| {
                    d.child(
                        ui::button((id, 1usize), tr("Effacer la clé", "Remove key"), Kind::Danger)
                            .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                                if e.click_count() == 1 { store(this, true, window, cx); }
                            })),
                    )
                }),
        )
        .child(ui::help(tr("Rangée dans le gestionnaire d'identifiants Windows, jamais dans albertbot.toml. Effet immédiat.", "Stored in Windows Credential Manager, never in albertbot.toml. Takes effect immediately.")))
}

/// Remplace le texte d'un champ (changement de sélection).
pub fn set(state: &Entity<InputState>, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let value = value.into();
    state.update(cx, |s, cx| s.set_value(value, window, cx));
}

/// Affiche une page après avoir relu ce qu'elle montre.
fn go(s: &mut Settings, page: Page, window: &mut Window) {
    s.page_scroll.set_offset(Point::default());
    s.page_focus.focus(window);
    s.journal.confirm = None;
    if matches!(s.page, Page::Voice | Page::Install) && s.page != page {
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

/// Une modification externe ne doit pas cocher un droit dans le brouillon
/// que l’utilisateur s’apprête à appliquer depuis une autre page.
fn draft(file: Option<Config>, live: &Config) -> Config {
    file.filter(|cfg| cfg.same_protected_settings(live)).unwrap_or_else(|| live.clone())
}

impl Settings {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = config::path();
        let loaded = Config::load(&path);
        let new_profile = matches!(&loaded, Ok(None));
        let (cfg, load_error) = match loaded {
            Ok(file) => (draft(file, &config::get()), None),
            Err(e) => ((*config::get()).clone(), Some(e.to_string())),
        };
        let mut this = Self {
            path,
            focus: cx.focus_handle(),
            page_focus: cx.focus_handle(),
            nav_scroll: ScrollHandle::new(),
            page_scroll: ScrollHandle::new(),
            compact: false,
            save_error: None,
            saved: cfg.clone(),
            cfg,
            new_profile,
            load_error,
            page: if crate::models::transcription_installed() { Page::Model } else { Page::Install },
            note: String::new(),
            external: false,
            applied_at: None,
            model: model::Model::new(window, cx),
            decisions: decision_picker::Decisions::new(window, cx),
            subagents: subagents::Subagents::new(window, cx),
            voice: voice::Voice::new(window, cx),
            tools: pages::Tools::new(window, cx),
            servers: servers::Servers::new(window, cx),
            skills: skills::Skills::default(),
            behavior: pages::Behavior::new(window, cx),
            keys: keys::Keys::new(window, cx),
            journal: journal::Journal::new(window, cx),
            updates: updates::Check::Idle,
            startup: startup::Startup::load(),
        };
        this.fill(window, cx);
        // Root gère déjà Tab et Maj+Tab. Lui laisser un point de départ,
        // y compris après la disparition du bouton qui avait le focus.
        this.focus.focus(window);
        cx.on_focus_lost(window, |s, window, _| s.page_focus.focus(window)).detach();
        let owner = window.window_handle();
        cx.observe_keystrokes(move |_, ev, window, cx| {
            if ev.keystroke.key == "tab" && window.window_handle() == owner {
                window.dispatch_action(Box::new(ui::Reveal::default()), cx);
            }
        }).detach();
        // Deux fois par seconde : suit les réglages changés ailleurs (l'agent
        // peut modifier le fichier et le recharger), relit le journal et les
        // sous-agents, et redessine la page (avancement d'un téléchargement).
        cx.spawn_in(window, async move |this, cx| {
            loop {
                Timer::after(Duration::from_millis(500)).await;
                let alive = this.update_in(cx, |s, window, cx| {
                    s.follow_external(window, cx);
                    if crate::hud::displays_changed() { s.behavior.monitors = crate::hud::monitors(); }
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
        self.cfg != self.saved || self.startup.dirty()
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
        if crate::orchestrator::apply_waiting() || self.applied_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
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
        self.refresh_language(window, cx);
        self.save_error = None;
        self.note = tr("Réglages rechargés : ils avaient changé hors de cette fenêtre.", "Settings changed elsewhere and were reloaded.").into();
    }

    /// Écrit le fichier puis applique les réglages à AlbertBot, sans redémarrage.
    fn apply(&mut self) {
        self.journal.confirm = None;
        if self.load_error.is_some() { return; }
        if !self.cfg.audio.valid_wake_word() {
            self.note.clear();
            self.save_error = Some(tr("Touches : choisissez un mot de réveil de 2 lettres minimum, 3 mots et 32 caractères maximum.",
                "Shortcuts: choose a wake word with at least 2 letters, up to 3 words and 32 characters."));
            return;
        }
        self.cfg.audio.wake_word = self.cfg.audio.wake_word.trim().to_owned();
        if let Some(e) = voice::dictionary_error(&self.cfg.voice.pronunciations) {
            self.note.clear();
            self.save_error = Some(e);
            return;
        }
        if (self.cfg.decision.filter_speech || self.cfg.decision.filter_follow_up)
            && !self.cfg.decision.provider.is_empty() && crate::decision::key(&self.cfg, &self.cfg.decision.provider).is_none() {
            self.note.clear();
            self.save_error = Some(tr("Décision : ajoutez une clé OpenRouter ou désactivez les décisions.",
                "Decision: add an OpenRouter key or turn off decisions."));
            return;
        }
        self.cfg.hud.remember_display(&self.behavior.monitors);
        if self.cfg.save(&self.path).is_err() {
            self.note.clear();
            self.save_error = Some(tr(
                "Réglages non enregistrés. Vérifiez le fichier et les droits d’écriture, puis réessayez.",
                "Settings not saved. Check the file and write permissions, then try again.",
            ));
            return;
        }
        self.saved = self.cfg.clone();
        self.new_profile = false;
        self.save_error = None;
        self.external = false;
        self.applied_at = Some(std::time::Instant::now());
        crate::orchestrator::apply_config(self.cfg.clone());
        if self.startup.apply().is_err() {
            self.applied_at = None;
            self.note.clear();
            self.save_error = Some(tr("Démarrage Windows inchangé. Les autres réglages sont enregistrés.",
                "Windows startup unchanged. Other settings were saved."));
            return;
        }
        self.note = tr("Réglages enregistrés. Rechargement demandé.", "Settings saved. Reload requested.").into();
    }

    fn switch_language(&mut self, lang: Language, window: &mut Window, cx: &mut Context<Self>) {
        if lang == self.cfg.language || self.load_error.is_some() { return; }
        if config::save_language(&self.path, lang, self.new_profile).is_err() {
            self.note.clear();
            self.save_error = Some(tr(
                "Langue inchangée. Restaurez le fichier s’il manque. Vérifiez les droits d’écriture et fermez son éditeur.",
                "Language unchanged. Restore the file if missing. Check write permissions and close its editor.",
            ));
            cx.notify();
            return;
        }
        // Le brouillon reste intact. Seule la langue rejoint la configuration active.
        self.new_profile = false;
        self.cfg.language = lang;
        self.saved.language = lang;
        crate::orchestrator::apply_language(config::set_language(lang));
        self.save_error = None;
        self.journal.confirm = None;
        self.note.clear();
        self.refresh_language(window, cx);
        cx.notify();
    }

    fn refresh_language(&self, window: &mut Window, cx: &mut App) {
        window.set_window_title(tr("AlbertBot · réglages", "AlbertBot · Settings"));
        model::placeholders(self, window, cx);
        self.decisions.picker.translate(window, cx);
        servers::placeholders(self, window, cx);
        for (field, text) in [
            (&self.journal.inject, tr("Ouvre le bloc-notes", "Open Notepad")),
            (&self.tools.new_dir, tr("C:/Users/moi/Documents/AlbertBot", "C:/Users/me/Documents/AlbertBot")),
            (&self.behavior.dump_frames, tr("vide = désactivé", "empty = off")),
            (&self.voice.key, tr("Coller la clé", "Paste the key")),
        ] {
            field.update(cx, |input, cx| input.set_placeholder(text, window, cx));
        }
    }

    fn language_control(&self, cx: &mut Context<Self>) -> Div {
        let choices = [(Language::Fr, "Français"), (Language::En, "English")];
        div().flex().flex_col().gap(px(5.))
            .child(ui::label(tr("Langue", "Language")))
            .child(div().flex().gap(px(4.)).children(choices.into_iter().map(|(lang, name)| {
                ui::button(name, name, Kind::Secondary)
                    .flex_1().px(px(6.))
                    .when(self.cfg.language == lang, |b| b.bg(c(ACCENT_BG)).text_color(c(ACCENT_TEXT)))
                    .on_click(cx.listener(move |this, _, window, cx| this.switch_language(lang, window, cx)))
            })))
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> Div {
        div()
            .w(px(if self.compact { 196. } else { 232. }))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(SIDEBAR))
            .border_r_1()
            .border_color(c(LINE_SOFT))
            .child(
                div()
                    .h(px(67.)).flex_none()
                    .px(px(20.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(2.))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(c(TEXT)).child("AlbertBot"))
                    .child(div().text_size(px(TEXT_META)).text_color(c(MUTED)).child(tr("Réglages", "Settings"))),
            )
            .child(ui::scroll("nav", &self.nav_scroll,
                ui::choices().pl(px(10.)).pr(px(18.)).children(PAGES.iter().map(|&(page, name, en)| {
                    ui::list_row(name, self.page == page).child(div().flex_1().truncate().child(tr(name, en))).on_click(cx.listener(move |this, _, window, cx| {
                        go(this, page, window);
                        cx.notify();
                    }))
                })),
            ).flex_1())
            .child(
                div()
                    .flex_none()
                    .px(px(if self.compact { 12. } else { 20. }))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(c(LINE_SOFT))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.language_control(cx))
                    .child(div().mt(px(6.)).text_size(px(TEXT_CAPTION)).text_color(c(FAINT)).child(tr("Fichier", "File")))
                    .child(ui::mono(self.path.display().to_string()).text_size(px(TEXT_CAPTION)).text_color(c(MUTED)).truncate()),
            )
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> Div {
        let (color, word) = if self.load_error.is_some() {
            (RED, tr("Enregistrement bloqué", "Saving blocked"))
        } else if self.save_error.is_some() {
            (RED, tr("Échec de l’enregistrement", "Save failed"))
        } else if self.external {
            (RED, tr("Réglages changés ailleurs · Appliquer écraserait ces changements", "Settings changed elsewhere · Apply would overwrite those changes"))
        } else if self.dirty() {
            (AMBER, tr("Modifications non appliquées", "Unapplied changes"))
        } else {
            (GREEN, tr("Appliqué", "Applied"))
        };
        div()
            .min_h(px(56.)).py(px(8.))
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
                    .when(!self.note.is_empty(), |d| d.child(ui::help(self.note.clone()))),
            )
            .when(self.external, |d| {
                d.child(ui::button("reload", tr("Recharger", "Reload"), Kind::Secondary).on_click(cx.listener(|this, _, window, cx| {
                    this.reload_live(window, cx);
                    cx.notify();
                })))
            })
            .when(self.load_error.is_none(), |d| {
                d.child(ui::button("apply", tr("Appliquer", "Apply"), Kind::Primary).on_click(cx.listener(|this, e: &ClickEvent, _, cx| {
                    if e.click_count() != 1 { return; }
                    this.apply();
                    cx.notify();
                })))
            })
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.compact = window.viewport_size().width < px(1000.);
        let page = match self.page {
            Page::Install => install::render(self, cx),
            Page::Transcription => transcription::render(self, cx),
            Page::Model => model::render(self, window, cx),
            Page::Decisions => decision_picker::render(self, cx),
            Page::Subagents => subagents::render(self, cx),
            Page::Voice => voice::render(self, cx),
            Page::Notifications => notifications::render(self, cx),
            Page::Keys => keys::render(self, cx),
            Page::Tools => pages::render_tools(self, cx),
            Page::Servers => servers::render(self, cx),
            Page::Skills => skills::render(self, cx),
            Page::Behavior => pages::render_behavior(self, cx),
            Page::Journal => journal::render(self, cx),
            Page::Updates => updates::render(self, cx),
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.modifiers.modified() { return; }
                match ev.keystroke.key.as_str() {
                    "f6" => {
                        if s.page_focus.contains_focused(window, cx) { s.focus.focus(window); }
                        else { s.page_focus.focus(window); }
                        window.focus_next();
                        window.dispatch_action(Box::new(ui::Reveal::default()), cx);
                    }
                    "pageup" | "pagedown" => {
                        let scroll = &s.page_scroll;
                        let step = (scroll.bounds().size.height - px(36.)).max(px(1.));
                        let dy = if ev.keystroke.key == "pageup" { step } else { -step };
                        scroll.set_offset(scroll.offset() + point(px(0.), dy));
                        s.page_focus.focus(window);
                        window.refresh();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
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
                    .when_some(self.load_error.as_ref().map(|e| crate::tr_fmt!(
                        "{e}. Enregistrement bloqué. Corrigez le fichier puis rouvrez les réglages.",
                        "{e}. Saving blocked. Fix the file, then reopen settings."
                    )).or_else(|| self.save_error.map(String::from)), |d, message| {
                        d.child(div().flex_none().px(px(20.)).py(px(10.)).border_b_1().border_color(c(LINE))
                            .child(ui::status(RED, message).text_size(px(TEXT_UI)).text_color(c(TEXT))))
                    })
                    .child(ui::scroll("page", &self.page_scroll,
                        div().max_w(px(880.)).px(px(if self.compact { 18. } else { 32. }))
                            .pt(px(24.)).pb(px(32.)).child(page),
                    ).flex_1().track_focus(&self.page_focus))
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
    if config::get().check_updates { updates::startup(); }
    gpui_component::init(cx);
    apply_theme(cx);
}

thread_local! {
    /// Fenêtre de réglages ouverte, s'il y en a une (thread de l'interface).
    static WINDOW: std::cell::Cell<Option<AnyWindowHandle>> = const { std::cell::Cell::new(None) };
}

/// WINDOWPLACEMENT emploie les coordonnées de l’espace de travail. GPUI reçoit
/// des pixels logiques et ajoute lui-même le cadre et la barre de titre.
fn window_geometry(display: Bounds<Pixels>, primary: Option<&crate::hud::Monitor>) -> (Bounds<Pixels>, Size<Pixels>) {
    let work = match primary {
        Some(m) if m.screen.right > m.screen.left && m.work.right > m.work.left && m.work.bottom > m.work.top => {
            let unit = display.size.width / (m.screen.right - m.screen.left) as f32;
            size(unit * (m.work.right - m.work.left) as f32, unit * (m.work.bottom - m.work.top) as f32)
        }
        _ => size(display.size.width - px(48.), display.size.height - px(48.)),
    };
    let desired = size((work.width - px(32.)).clamp(px(1.), px(1120.)), (work.height - px(64.)).clamp(px(1.), px(780.)));
    let min_size = size(desired.width.min(px(760.)), desired.height.min(px(360.)));
    // Laisser de la place au cadre, même avec une barre des tâches latérale.
    let center = display.origin + point(
        work.width / 2., work.height / 2.,
    );
    (Bounds::centered_at(center, desired), min_size)
}

/// Ouvre la fenêtre de réglages, ou met au premier plan celle déjà ouverte.
/// Une nouvelle fenêtre relit `albertbot.toml`.
pub fn open(cx: &mut App) {
    if let Some(handle) = WINDOW.get()
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let monitors = crate::hud::monitors();
    let display = cx.primary_display().map(|d| d.bounds()).unwrap_or_else(||
        Bounds::new(Point::default(), size(px(1024.), px(720.))));
    let (bounds, minimum) = window_geometry(display, monitors.iter().find(|m| m.primary));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some(tr("AlbertBot · réglages", "AlbertBot · Settings").into()), ..Default::default() }),
        is_resizable: true,
        window_min_size: Some(minimum),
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
    #[test]
    fn opening_settings_cannot_preselect_external_privileges() {
        use crate::config::Config;
        let live = Config::parse("").unwrap();
        let mut file = live.clone();
        file.agent.computer_use = true;
        assert_eq!(super::draft(Some(file.clone()), &live), live);
        file.agent.computer_use = false;
        file.notifications.agenda = true;
        assert_eq!(super::draft(Some(file.clone()), &live), live);
        file.notifications.agenda = false;
        file.audio.cues = !live.audio.cues;
        assert_eq!(super::draft(Some(file.clone()), &live), file);
        assert_eq!(super::draft(None, &live), live);
    }

    use super::{unique_name, window_geometry, PAGES};
    use crate::{hud::Monitor, theme::ROW_H};
    use gpui::{Bounds, point, px, size};
    use std::collections::BTreeMap;
    use windows::Win32::Foundation::RECT;

    #[test]
    fn settings_fit_work_area_at_100_and_150_percent() {
        for (width, height, scale) in [(1366, 768, 1.), (1366, 768, 1.5), (1920, 1080, 1.5), (1920, 1080, 1.)] {
            let screen = RECT { right: width, bottom: height, ..Default::default() };
            let monitor = Monitor { screen, work: RECT { bottom: height - (48. * scale) as i32, ..screen }, primary: true, id: String::new() };
            let display = Bounds::new(point(px(0.), px(0.)), size(px(width as f32 / scale), px(height as f32 / scale)));
            let (bounds, minimum) = window_geometry(display, Some(&monitor));
            // Les 48 px de barre des tâches sont hors de l’espace de travail.
            assert!(bounds.top() >= px(31.) && bounds.bottom() <= display.size.height - px(79.));
            assert!(bounds.left() >= px(15.) && bounds.right() <= display.size.width - px(15.));
            assert!(minimum.height <= bounds.size.height && minimum.width <= bounds.size.width);
            assert!(bounds.size.width <= px(1120.) && bounds.size.height <= px(780.));
            if width == 1920 && scale == 1.5 { assert_eq!(bounds.size.height, px(608.)); }
            if width == 1920 && scale == 1. { assert_eq!(bounds.size, size(px(1120.), px(780.))); }
        }
    }

    #[test]
    fn settings_allow_a_side_taskbar_and_missing_monitor_info() {
        let screen = RECT { right: 1280, bottom: 720, ..Default::default() };
        let monitor = Monitor { screen, work: RECT { left: 120, ..screen }, primary: true, id: String::new() };
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(720.)));
        let (bounds, _) = window_geometry(display, Some(&monitor));
        assert_eq!(bounds.center().x, px(580.)); // coordonnées de travail
        assert!(bounds.right() <= px(1160.));
        assert_eq!(window_geometry(display, None).0.size.height, px(608.));
    }

    #[test]
    fn compact_navigation_reserves_space_for_language_and_rows() {
        let display = Bounds::new(point(px(0.), px(0.)), size(px(910.), px(512.)));
        let (_, minimum) = window_geometry(display, None);
        let list = minimum.height - px(67. + 140.);
        assert!(list >= px(3. * ROW_H + 4.));
        assert_eq!(PAGES.len(), 14);
        assert!(list < px(PAGES.len() as f32 * ROW_H)); // défilement nécessaire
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
