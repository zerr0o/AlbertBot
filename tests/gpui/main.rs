//! Fenêtre GPUI hors écran. Le script run.ps1 importe les sources du projet et
//! les vrais widgets. Pas de profil, d'identifiants, de requête ni de bureau.
#![allow(dead_code, unused_imports)]
use gpui::{prelude::*, *};
use gpui_component::{Root, Theme, ThemeMode, input::{Input, InputState, InputEvent}};
use std::{cell::{Cell, RefCell}, collections::BTreeMap};
mod activity;
mod hands_free;
mod hud;
mod install;
mod skills;
mod watches;
mod cuda { pub fn available() -> bool { cfg!(feature = "cuda") } }
use install::{catalog as models, keys, stt, tts};
mod transcription;
mod i18n;
mod theme;
mod ui;
mod pages { include!("tools_view.rs"); }
use config::{Config, Provider};
use i18n::{tr, Language};
use theme::*;
use ui::{c, Kind};

// Les coordonnées viennent du préaffichage : jamais de clic à une position codée en dur.
thread_local! {
    static LANGUAGE: Cell<Language> = Cell::new(Language::Fr);
    static SWITCHES: RefCell<BTreeMap<&'static str, Bounds<Pixels>>> = RefCell::new(BTreeMap::new());
    static FIELD: Cell<Option<EntityId>> = Cell::new(None);
    static INPUTS: RefCell<BTreeMap<EntityId, Bounds<Pixels>>> = RefCell::new(BTreeMap::new());
    static ROWS: RefCell<Vec<Bounds<Pixels>>> = RefCell::new(Vec::new());
    static COLUMN: Cell<Option<Bounds<Pixels>>> = Cell::new(None);
    static BUTTON: Cell<Option<Bounds<Pixels>>> = Cell::new(None);
    static WORDS: RefCell<Vec<(String, Bounds<Pixels>)>> = RefCell::new(Vec::new());
}

mod config {
    use super::*;
    use serde::{Serialize, Deserialize};
    include!("decision_config.rs");
    pub const WAKE_WORD: &str = "Albert";
    pub fn language() -> Language { LANGUAGE.get() }
    #[derive(Default, Clone)]
    pub struct Provider { pub base_url: String, pub model: String, pub api_key_env: String }
    #[derive(Default)]
    pub struct Brain { pub provider: String, pub effort: String }
    #[derive(Default)]
    pub struct Files {
        pub allowed_dirs: Vec<String>, pub allowed_only: bool, pub no_confirmations: bool,
        pub ask_powershell: bool, pub shell_timeout_s: Option<u64>,
    }
    #[derive(Default)]
    pub struct Config {
        pub decision: Decision,
        pub files: Files,
        pub language: Language, pub brain: Brain, pub providers: BTreeMap<String, Provider>,
        pub keys: install::Keys, pub audio: install::Audio, pub voice: install::Voice,
    }
    impl Config {
        pub fn provider(&self) -> Option<&Provider> { self.providers.get(&self.brain.provider) }
    }
}
mod decision {
    use super::Config;
    use serde_json::Value;
    include!("decision_api.rs");
}
mod choices;
mod decision_picker;
mod secrets {
    pub fn api_key(name: &str, _: &str) -> Option<String> { (name == "router").then(|| "mock".to_string()) }
    pub fn stored(_: &str) -> Option<String> { None }
    pub fn store(_: &str, _: &str) { panic!("no real secret") }
}
fn store_secret(_: &str, _: &str) -> String { panic!("no real secret") }
mod llm {
    pub fn failure_message(_: &str) -> (&'static str, &'static str) { ("mock", "mock") }
}
mod codex {
    // Même longueur que l'abonnement. Domaine réservé, jamais résolu.
    pub const BASE_URL: &str = "https://chatgpt.invalid/mock/v1/codex";
    pub fn is_codex(url: &str) -> bool { url.trim_end_matches('/') == BASE_URL }
}
mod claude {
    // Adresse réservée réelle : jamais résolue, la CLI n'est pas lancée ici.
    pub const BASE_URL: &str = "claude-code://local";
    pub fn is_claude(url: &str) -> bool { url.trim_end_matches('/') == BASE_URL }
    #[derive(Clone, Debug, PartialEq)]
    pub struct ModelInfo { pub id: String, pub label: String }
}

pub struct Settings {
    tools: pages::Tools,
    decisions: decision_picker::Decisions,
    voice: install::Preview, model: model::Model, note: String, cfg: Config, compact: bool, external: bool, changed: bool,
    path: std::path::PathBuf, page: Page, nav_scroll: ScrollHandle,
    focus: FocusHandle, page_focus: FocusHandle, page_scroll: ScrollHandle,
    load_error: Option<String>, save_error: Option<&'static str>,
}
fn go(_: &mut Settings, _: Page, _: &mut Window) { panic!("no real navigation") }
impl Settings {
    fn switch_language(&mut self, _: Language, _: &mut Window, _: &mut Context<Self>) { panic!("no real config") }
    fn dirty(&self) -> bool { self.changed }
    fn apply(&mut self) { panic!("no real config") }
    fn reload_live(&mut self, _: &mut Window, _: &mut Context<Self>) { panic!("no real config") }
}
include!("settings.rs");
mod model {
    include!("provider.rs");

    pub fn name(model: &Model) -> &Entity<InputState> { &model.name }
    pub fn url(model: &Model) -> &Entity<InputState> { &model.url }
    pub fn model_id(model: &Model, cx: &App) -> String { model.model.read(cx).value().to_string() }
    pub fn simulate(s: &mut Settings, lookup: Lookup) {
        s.model.picker.open = true;
        s.model.key_stored = true;
        s.model.models = lookup;
    }
    pub fn check(s: &Settings, cx: &App, name: &str, expected: &str, scene: &[(f32, f32, char)]) {
        let m = &s.model;
        assert_eq!(m.selected, name, "wrong provider after click");
        assert!(s.cfg.providers[name].base_url == expected, "draft changed");
        let fields = [&m.name, &m.url, &m.model];
        let [_, url, model] = fields.map(|id| crate::INPUTS.with(|i| i.borrow()[&id.entity_id()]));
        let column = crate::COLUMN.get().unwrap();
        let button = crate::BUTTON.get().unwrap();
        let close = |a: Pixels, b: Pixels| f32::from(a - b).abs() <= 1.05;
        assert!(column.size.width > px(460.) && close(url.left(), column.left()) && close(url.right(), column.right()));
        assert!(close(model.left(), column.left()) && close(model.right() + px(8.), button.left()));
        for (i, (field, value)) in fields.into_iter().zip([name, expected, "test-model"]).enumerate() {
            assert!(field.read(cx).value().as_ref() == value, "wrong value in field {i}");
            let b = crate::INPUTS.with(|inputs| inputs.borrow()[&field.entity_id()]);
            let text = if value.is_empty() { hints()[1] } else { value };
            assert!(super::painted(scene, b, text), "missing, clipped or overlapping glyphs: {name} field {i}, bounds {b:?}");
        }
        if matches!(&m.models, Lookup::Done(ids) if !ids.is_empty()) {
            let b = crate::INPUTS.with(|i| i.borrow()[&m.picker.search.entity_id()]);
            assert!(close(b.left(), column.left()) && close(b.right(), column.right()));
            assert!(super::painted(scene, b, tr("Rechercher un modèle", "Search models")), "missing search field: {b:?}");
            // La zone défilante remplit son cadre (bord de 1 px), même avec des noms courts.
            let bounds = m.picker.scroll.bounds();
            assert!(close(bounds.left() - px(1.), b.left()) && close(bounds.right() + px(1.), b.right())
                && close(bounds.size.height, px(206.)), "model list lost its size: {bounds:?} under {b:?}");
            let mut glyphs: Vec<_> = scene.iter().filter(|(x, y, _)| bounds.contains(&point(px(*x), px(*y)))).collect();
            glyphs.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
            let row: String = glyphs.iter().map(|g| g.2).collect();
            assert!(row.contains("Test Model 4.5") && row.contains("test-model"), "missing model version or id: {row:?}");
        }
        let page = s.page_scroll.bounds();
        crate::WORDS.with(|words| {
            let words = words.borrow();
            let has = |label: &str| words.iter().any(|(t, _)| t == label);
            let (_, proof) = proof_text(provider_proof(s.cfg.providers.get(name), &m.models));
            assert!(has(proof), "missing model status");
            if s.cfg.brain.provider == name { assert!(has(tr("Fournisseur actif", "Active provider"))); }
            // Ordre de préaffichage : erreur éventuelle, contenu défilant, pied.
            let ((text, b), content) = words.split_last().unwrap();
            assert!(b.top() >= page.bottom() && b.right() <= page.right());
            super::wrapped(scene, *b, text);
            let rows = if s.load_error.is_some() || s.save_error.is_some() {
                let ((text, b), rows) = content.split_first().unwrap();
                assert!(b.top() >= px(0.) && b.bottom() <= page.top() && b.right() <= page.right());
                super::wrapped(scene, *b, text);
                rows
            } else { content };
            for (text, b) in rows {
                assert!(b.right() <= page.right() && b.size.height < px(29.) && b.size.width > px(0.), "invalid status: {b:?}");
                if b.top() >= page.top() && b.bottom() <= page.bottom() {
                    assert!(super::painted(scene, *b, text), "unreadable status: {b:?}");
                } else {
                    assert!(text != proof, "proof outside visible area: {b:?}");
                }
            }
        });
    }
}

fn painted(scene: &[(f32, f32, char)], bounds: Bounds<Pixels>, text: &str) -> bool {
    let mut glyphs: Vec<_> = scene.iter().filter(|(x, y, _)| bounds.contains(&point(px(*x), px(*y)))).collect();
    glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
    glyphs.windows(2).all(|p| p[0].0 < p[1].0 && (p[1].1 - p[0].1).abs() <= 1.)
        && glyphs.iter().map(|g| g.2).eq(text.chars())
}

// GPUI peut omettre l'espace à la coupure de ligne. Tous les autres signes
// doivent être présents dans l'ordre de lecture et à l'intérieur du bloc.
fn wrapped(scene: &[(f32, f32, char)], bounds: Bounds<Pixels>, text: &str) {
    assert!(bounds.size.width > px(0.) && bounds.size.height <= px(96.), "invalid message {text:?}: {bounds:?}");
    let mut glyphs: Vec<_> = scene.iter().filter(|(x, y, c)| !c.is_whitespace() && bounds.contains(&point(px(*x), px(*y)))).collect();
    glyphs.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    assert!(glyphs.iter().map(|g| g.2).eq(text.chars().filter(|c| !c.is_whitespace())), "clipped or overlapping message {text:?}: {bounds:?}");
}

fn begin_frame() {
    let _ = Window::take_test_frames();
    SWITCHES.with(|r| r.borrow_mut().clear());
    INPUTS.with(|i| i.borrow_mut().clear());
    WORDS.with(|w| w.borrow_mut().clear());
    COLUMN.set(None);
    BUTTON.set(None);
}

fn frame() -> Vec<(f32, f32, char)> {
    // Les bornes préaffichées doivent décrire exactement la scène du clic.
    let mut frames = Window::take_test_frames();
    assert_eq!(frames.len(), 1, "expected one frame");
    frames.pop().unwrap()
}

type Texts = Vec<(String, Bounds<Pixels>)>;
/// Une trame et ses textes. Terminer d'abord les rendus du clic ou du redimensionnement précédent.
fn observe<V: 'static>(cx: &mut VisualTestContext, view: &Entity<V>) -> (Vec<(f32, f32, char)>, Texts) {
    cx.run_until_parked();
    begin_frame();
    Window::test_text(true);
    view.update_in(cx, |_, _, cx| cx.notify());
    cx.run_until_parked();
    let scene = frame();
    (scene, Window::test_text(false))
}

fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

/// Bloc unique, lisible sur une ligne, entier dans la fenêtre. `row` limite la recherche à une rangée.
fn find(scene: &[(f32, f32, char)], texts: &Texts, text: &str, width: f32, row: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let hits: Vec<_> = texts.iter().filter(|(t, b)| t == text
        && row.is_none_or(|r| (b.center().y - r.center().y).abs() < px(ROW_H / 2.))).collect();
    assert_eq!(hits.len(), 1, "expected one {text:?}");
    let b = hits[0].1;
    assert!(b.left() >= px(0.) && b.right() <= px(width) && painted(scene, b, text), "unreadable {text:?}: {b:?}");
    b
}

include!("samples.rs");
struct Messages(f32);
impl Render for Messages {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let (color, message) = failure();
        div().flex().flex_col().w(px(self.0)).gap(px(4.))
            .child(ui::status(color, message))
            .child(div().flex().flex_col().child(ui::status(RED, "ep".repeat(60))))
            .child(mission())
    }
}

fn messages(test: &mut TestAppContext) {
    let (view, cx) = test.add_window_view(|_, _| Messages(528.));
    cx.simulate_resize(size(px(760.), px(608.)));
    cx.run_until_parked();
    for width in [528., 365., 304.] {
        begin_frame();
        view.update_in(cx, |v, _, cx| { v.0 = width; cx.notify(); });
        cx.run_until_parked();
        let scene = frame();
        WORDS.with(|words| {
            let words = words.borrow();
            assert_eq!(words.len(), 3);
            let mut bottom = px(0.);
            for (i, (text, b)) in words.iter().enumerate() {
                assert!(b.top() >= bottom && b.right() <= px(width + 1.), "message overflow: {b:?} in {width}");
                bottom = b.bottom();
                if i == 2 {
                    assert!(b.size.height <= px(ROW_H) && painted(&scene, *b, text), "mission label must fit one row");
                } else {
                    wrapped(&scene, *b, text);
                }
            }
        });
    }
}

const NAMES: [&str; 3] = ["basalt", "chatgpt", "chatgpt-2"];
const LOCAL: &str = "http://127.0.0.1:8080/v1";
// Le défilement déclenché par Reveal peut succéder à la trame du focus.
// Ne pas appuyer une deuxième fois ni redessiner si le champ n'est pas visible.
fn check_url(cx: &mut VisualTestContext, view: &Entity<Settings>, expected: &str) {
    let scene = Window::take_test_frames().pop().expect("no frame after keyboard input");
    cx.update(|window, cx| {
        let v = view.read(cx);
        let url = model::url(&v.model);
        assert!(url.focus_handle(cx).is_focused(window), "URL lost focus");
        assert!(url.read(cx).value().as_ref() == expected, "unexpected editor contents");
        assert!(v.cfg.providers["chatgpt"].base_url == expected, "draft did not follow input");
        let page = v.page_scroll.bounds();
        let b = INPUTS.with(|i| i.borrow()[&url.entity_id()]);
        assert!(v.page_scroll.offset().y < px(0.), "no reveal on small screen");
        assert!(b.top() >= page.top() + px(23.) && b.bottom() <= page.bottom() - px(15.), "URL outside page: {b:?} vs {page:?}");
        assert!(painted(&scene, b, expected), "wrong glyphs after keyboard input");
    });
}

fn keyboard(cx: &mut VisualTestContext, view: &Entity<Settings>) {
    cx.simulate_resize(size(px(760.), px(360.)));
    view.update_in(cx, |v, w, cx| {
        model::select(v, Some("chatgpt".into()), w, cx);
        v.focus.focus(w);
        v.page_scroll.set_offset(Point::default());
        cx.notify();
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("tab");
    let menu = cx.update(|w, cx| {
        let s = view.read(cx);
        assert!(!s.page_focus.contains_focused(w, cx) && !s.focus.is_focused(w));
        let b = INPUTS.with(|i| i.borrow()[&model::url(&s.model).entity_id()]);
        assert!(b.bottom() > s.page_scroll.bounds().bottom(), "test must start with URL off screen");
        w.focused(cx).unwrap()
    });
    cx.simulate_keystrokes("f6");
    assert!(cx.update(|w, cx| view.read(cx).page_focus.contains_focused(w, cx)), "F6 did not enter the page");
    for _ in 0..20 {
        begin_frame();
        cx.simulate_keystrokes("tab");
        if cx.update(|w, cx| model::url(&view.read(cx).model).focus_handle(cx).is_focused(w)) { break; }
    }
    check_url(cx, view, codex::BASE_URL);
    cx.simulate_keystrokes("shift-tab");
    assert!(cx.update(|w, cx| model::name(&view.read(cx).model).focus_handle(cx).is_focused(w)), "Shift+Tab did not return to name");
    begin_frame();
    cx.simulate_keystrokes("tab");
    check_url(cx, view, codex::BASE_URL);
    begin_frame();
    cx.simulate_input("abc");
    check_url(cx, view, &format!("{}abc", codex::BASE_URL));
    cx.simulate_keystrokes("f6");
    assert!(cx.update(|w, _| menu.is_focused(w)), "F6 did not return to the menu");
}

fn check_pickers(cx: &mut VisualTestContext, view: &Entity<Settings>, width: f32) {
    cx.simulate_resize(size(px(width), px(660.)));
    let target = format!("org/{}42", "large-model-".repeat(10));
    view.update_in(cx, |v, w, cx| {
        v.page = Page::Model;
        v.external = false;
        v.save_error = None;
        v.load_error = None;
        model::select(v, Some("chatgpt".into()), w, cx);
        let mut ids: Vec<_> = (0..35).map(|i| claude::ModelInfo { id: format!("org/demo-{i}"), label: format!("Demo {i}") }).collect();
        ids.push(claude::ModelInfo { id: target.clone(), label: "Special 42".into() });
        model::simulate(v, model::Lookup::Done(ids));
        cx.notify();
    });
    observe(cx, view);
    view.update_in(cx, |v, _, cx| {
        let scroll = &v.model.picker.scroll;
        let page = &v.page_scroll;
        page.set_offset(page.offset() + point(px(0.), page.bounds().top() + px(80.) - scroll.bounds().top()));
        cx.notify();
    });
    observe(cx, view);
    // Molette sur la liste : elle défile seule, puis la page prend le relais en haut de liste.
    let mut wheel = |lines: f32| {
        let position = cx.update(|_, cx| view.read(cx).model.picker.scroll.bounds().center());
        cx.simulate_event(ScrollWheelEvent { position, delta: ScrollDelta::Lines(point(0., lines)), ..Default::default() });
        observe(cx, view);
        cx.update(|_, cx| { let v = view.read(cx); (v.model.picker.scroll.offset().y, v.page_scroll.offset().y) })
    };
    let (top, page) = wheel(0.);
    let (list, still) = wheel(-2.);
    assert!(top == px(0.) && list < top && still == page, "wheel at {width}: list {top:?} to {list:?}, page {page:?} to {still:?}");
    assert_eq!(wheel(2.), (top, page));
    assert!(wheel(2.).1 > page, "page must scroll again once the list is at its top");
    view.update_in(cx, |v, _, cx| { v.model.picker.scroll.set_offset(point(px(0.), px(-600.))); cx.notify(); });
    observe(cx, view);
    view.update_in(cx, |v, w, cx| {
        assert!(v.model.picker.scroll.offset().y < px(0.));
        set(&v.model.picker.search, "SPECIAL", w, cx);
    });
    let (scene, words) = observe(cx, view);
    let row = find(&scene, &words, "Special 42", width, None);
    let id = words.iter().find(|(t, _)| t == &target).expect("long identifier").1;
    wrapped(&scene, id, &target);
    let bounds = cx.update(|_, cx| view.read(cx).model.picker.scroll.bounds());
    assert!(id.left() >= bounds.left() && id.right() <= bounds.right() - px(16.) && id.bottom() <= bounds.bottom());
    assert!(bounds.contains(&row.center()) && bounds.contains(&id.center()) && row.bottom() <= id.top() + px(1.));
    click(cx, point(bounds.right() - px(26.), id.center().y));
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.cfg.providers["chatgpt"].model, target);
        assert_eq!(model::model_id(&s.model, cx), target);
        assert!(!s.model.picker.open && s.model.picker.search.read(cx).value().is_empty());
    });
    view.update_in(cx, |v, _, cx| {
        v.page = Page::Decisions;
        v.page_scroll.set_offset(Point::default());
        for name in ["router", "no-key"] {
            v.cfg.providers.insert(name.into(), Provider { base_url: config::OPENROUTER.into(), ..Default::default() });
        }
        v.decisions.models = Some(vec![
            decision::Model { id: config::DEFAULT_DECISION.into(), pricing: serde_json::json!({"prompt":"0","completion":"0"}) },
            decision::Model { id: "sample/vision".into(), pricing: serde_json::json!({"prompt":"0.000000021","completion":"0.000001"}) },
        ]);
        v.decisions.picker.open = true;
        cx.notify();
    });
    for (name, expected) in [("no-key", ""), ("router", "router")] {
        let (scene, words) = observe(cx, view);
        click(cx, find(&scene, &words, name, width, None).center());
        cx.update(|_, cx| assert_eq!(view.read(cx).cfg.decision.provider, expected));
    }
    view.update_in(cx, |v, _, cx| {
        let page = &v.page_scroll;
        page.set_offset(point(px(0.), page.bounds().top() + px(80.) - v.decisions.picker.scroll.bounds().top()));
        cx.notify();
    });
    let (scene, words) = observe(cx, view);
    find(&scene, &words, tr("Gratuit", "Free"), width, None);
    find(&scene, &words, tr("Entrée 0.021 · sortie 1", "Input 0.021 · output 1"), width, None);
    view.update_in(cx, |v, w, cx| set(&v.decisions.picker.search, "Vision", w, cx));
    let (scene, words) = observe(cx, view);
    click(cx, find(&scene, &words, "sample/vision", width, None).center());
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.cfg.decision.model, "sample/vision");
        assert!(!s.decisions.picker.open);
        assert_eq!(s.cfg.providers["chatgpt"].model, target);
    });
    view.update_in(cx, |v, _, cx| {
        v.page_scroll.set_offset(point(px(0.), px(-10000.)));
        cx.notify();
    });
    // Chaque interrupteur ne change que sa propre option, et revient en arrière.
    type Get = fn(&config::Decision) -> bool;
    let switches: [(&str, Get); 9] = [
        (tr("Filtrer les demandes vocales", "Filter voice requests"), |d| d.filter_speech),
        (tr("Décider de relancer l’écoute", "Decide whether to listen again"), |d| d.filter_follow_up),
        (tr("Attendre la fin d’une phrase", "Wait for unfinished sentences"), |d| d.incomplete),
        (tr("Détecter un nouveau sujet", "Detect a new topic"), |d| d.topic),
        (tr("Adapter la longueur des réponses", "Adapt reply length"), |d| d.length),
        (tr("Choisir les outils utiles", "Select useful tools"), |d| d.tools),
        (tr("Valider une note de projet", "Confirm a project note"), |d| d.memory),
        (tr("Proposer d’enregistrer une méthode", "Suggest saving a method"), |d| d.methods),
        (tr("Vérifier une fenêtre par image", "Check a window by image"), |d| d.vision),
    ];
    let state = |cx: &mut VisualTestContext| cx.update(|_, cx| {
        let d = &view.read(cx).cfg.decision;
        switches.map(|(_, get)| get(d))
    });
    let start = state(cx);
    assert_eq!(start, [true, false, false, false, false, false, false, false, false]);
    for (n, (switch, _)) in switches.iter().enumerate() {
        for _ in 0..2 {
            observe(cx, view);
            let mut at = SWITCHES.with(|r| r.borrow()[switch].center());
            let page = cx.update(|_, cx| view.read(cx).page_scroll.bounds());
            if !page.contains(&at) {
                view.update_in(cx, |v, _, cx| {
                    let y = v.page_scroll.offset().y + page.center().y - at.y;
                    v.page_scroll.set_offset(point(px(0.), if y > px(0.) { px(0.) } else { y }));
                    cx.notify();
                });
                observe(cx, view);
                at = SWITCHES.with(|r| r.borrow()[switch].center());
            }
            assert!(cx.update(|_, cx| view.read(cx).page_scroll.bounds().contains(&at)), "{switch}");
            let before = state(cx);
            click(cx, at);
            let mut expected = before;
            expected[n] = !expected[n];
            assert_eq!(state(cx), expected, "{switch}");
        }
    }
    assert_eq!(state(cx), start);
    view.update_in(cx, |v, _, cx| { v.page_scroll.set_offset(Point::default()); cx.notify(); });
    for label in [tr("Par défaut", "Default"), tr("Désactivé", "Off")] {
        let (scene, words) = observe(cx, view);
        click(cx, find(&scene, &words, label, width, None).center());
    }
    cx.update(|_, cx| {
        let cfg = &view.read(cx).cfg;
        assert!(cfg.decision.provider.is_empty());
        assert_eq!(cfg.decision.model, config::DEFAULT_DECISION);
        assert_eq!(cfg.brain.provider, "chatgpt");
    });
}

fn folder_scope(cx: &mut VisualTestContext, view: &Entity<Settings>) {
    let width = 1120.;
    cx.simulate_resize(size(px(width), px(900.)));
    view.update_in(cx, |v, w, cx| {
        v.page = Page::Tools;
        v.page_scroll.set_offset(Point::default());
        v.cfg.files.allowed_dirs = vec!["D:/demo".into()];
        v.cfg.files.no_confirmations = true;
        set(&v.tools.new_dir, "D:/next", w, cx);
        cx.notify();
    });
    let press = |cx: &mut VisualTestContext, label: &str| {
        let (scene, words) = observe(cx, view);
        click(cx, find(&scene, &words, label, width, None).center());
    };
    let limited = tr("Dossiers autorisés uniquement", "Allowed folders only");
    let all = tr("Tous les dossiers", "All folders");
    let add = tr("Ajouter le dossier", "Add folder");
    let remove = tr("Retirer le dossier", "Remove folder");
    for label in [remove, add, limited, all, remove, add, limited] {
        press(cx, label);
        cx.update(|_, cx| {
            let files = &view.read(cx).cfg.files;
            assert_eq!(files.allowed_only, label == limited);
            assert_eq!(files.allowed_dirs, ["D:/demo"]);
            assert!(files.no_confirmations);
        });
    }
    press(cx, remove);
    cx.update(|_, cx| assert!(view.read(cx).cfg.files.allowed_dirs.is_empty()));
    press(cx, add);
    cx.update(|_, cx| assert_eq!(view.read(cx).cfg.files.allowed_dirs, ["D:/next"]));
}

fn exercise(test: &mut TestAppContext, lang: Language) -> usize {
    LANGUAGE.set(lang);
    let mut view = None;
    let (_root, cx) = test.add_window_view(|window, cx| {
        let s = cx.new(|cx| {
            let mut cfg = Config { language: lang, ..Default::default() };
            for name in NAMES {
                cfg.providers.insert(name.into(), Provider {
                    base_url: if name == "basalt" { LOCAL } else { codex::BASE_URL }.into(),
                    model: "test-model".into(), ..Default::default()
                });
            }
            cfg.brain.provider = "chatgpt".into();
            let mut s = Settings {
                tools: pages::Tools::new(window, cx),
                decisions: decision_picker::Decisions::new(window, cx),
                voice: Default::default(), model: model::Model::new(window, cx), note: String::new(), cfg, compact: false,
                path: "test.toml".into(), page: Page::Model, nav_scroll: ScrollHandle::new(),
                focus: cx.focus_handle(), page_focus: cx.focus_handle(), page_scroll: ScrollHandle::new(),
                load_error: None, save_error: None, external: false, changed: false,
            };
            model::select(&mut s, None, window, cx);
            include!("focus.rs");
            s
        });
        view = Some(s.clone());
        Root::new(s, window, cx)
    });
    let view = view.unwrap();
    let mut count = 0;
    for (width, height) in [(1120., 780.), (1000., 650.), (990., 780.), (760., 780.)] {
        cx.simulate_resize(size(px(width), px(height)));
        for active in ["chatgpt", "basalt"] {
            view.update_in(cx, |v, _, cx| { v.cfg.brain.provider = active.into(); cx.notify(); });
            cx.run_until_parked();
            for draft in [codex::BASE_URL, "https://different.invalid/v1", "", codex::BASE_URL] {
                // Le premier parcours est sans modification. Les suivants changent le
                // brouillon de la troisième entrée par le vrai gestionnaire InputEvent.
                if count != 0 {
                    view.update_in(cx, |v, w, cx| set(model::url(&v.model), draft, w, cx));
                    cx.run_until_parked();
                }
                let expected = [LOCAL, codex::BASE_URL, draft];
                for index in [0, 1, 2, 0, 2, 1, 0, 2] {
                    let point = ROWS.with(|rows| rows.borrow()[index].center());
                    cx.simulate_mouse_move(point, None, Modifiers::default());
                    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
                    cx.run_until_parked();
                    begin_frame();
                    // Ne pas forcer refresh, draw ou placeholders : contrôler dès le clic.
                    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
                    cx.run_until_parked();
                    let scene = frame();
                    cx.update(|_, cx| model::check(view.read(cx), cx, NAMES[index], expected[index], &scene));
                    count += 1;
                }
            }
        }
    }
    // États simulés séparés : pas de clic « Lister » ni de stockage de clé.
    for (width, height, name, url) in [
        (1120., 780., "basalt", LOCAL), (1120., 780., "chatgpt", codex::BASE_URL),
        (760., 608., "basalt", LOCAL), (760., 608., "chatgpt", codex::BASE_URL),
    ] {
        cx.simulate_resize(size(px(width), px(height)));
        view.update_in(cx, |v, w, cx| {
            v.cfg.brain.provider = name.into();
            model::select(v, Some(name.into()), w, cx);
            cx.notify();
        });
        cx.run_until_parked();
        use model::Lookup::*;
        // Libellé versionné distinct de l'identifiant transmis : les deux sont affichés.
        let listed = claude::ModelInfo { id: "test-model".into(), label: "Test Model 4.5".into() };
        let results = [Running, Failed("auth", Some(401)), Done(vec![]), Done(vec![listed])];
        for (i, lookup) in results.into_iter().enumerate() {
            let column = COLUMN.get().unwrap();
            begin_frame();
            view.update_in(cx, |v, _, cx| {
                // Aligner la section sous le haut de la zone défilante, pas de coordonnées fixes.
                let page = &v.page_scroll;
                let dy = page.bounds().top() + px(36.) - column.top();
                page.set_offset(page.offset() + point(px(0.), dy));
                v.external = i == 0;
                v.load_error = (i == 1).then(|| tr("Fichier incorrect à la ligne 12", "Invalid file on line 12").into());
                v.save_error = (i == 2).then_some(tr("Enregistrement impossible", "Cannot save"));
                v.changed = i == 3;
                model::simulate(v, lookup);
                cx.notify();
            });
            cx.run_until_parked();
            let scene = frame();
            cx.update(|_, cx| model::check(view.read(cx), cx, name, url, &scene));
        }
    }
    keyboard(cx, &view);
    install::check(cx, &view);
    transcription::check(cx, &view);
    folder_scope(cx, &view);
    for width in [1120., 760.] { check_pickers(cx, &view, width); }
    count
}

/// Vrais interrupteurs « Annoncer la réflexion », « Lire les points d'avancement » et
/// « Annoncer l'activité des outils » de la page Voix,
/// sur un brouillon factice : ni moteur, ni voix, ni profil.
mod announcements {
    use super::{click, observe, painted, tr, ui, SWITCHES};
    use gpui::{prelude::*, *};
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct VoiceCfg { pub thinking_phrases: bool, pub model_progress: bool, pub tool_progress: bool }
    pub struct Cfg { pub voice: VoiceCfg }
    pub struct Settings { pub cfg: Cfg }
    include!("voice_view.rs");
    impl Render for Settings {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let v = self.cfg.voice;
            div().size_full().children(announcements(&v, cx))
        }
    }

    /// Chaque interrupteur ne change que sa propre option, dans les deux sens.
    pub fn check(test: &mut TestAppContext) -> usize {
        let off = VoiceCfg { thinking_phrases: false, model_progress: false, tool_progress: false };
        let (view, cx) = test.add_window_view(|_, _| Settings { cfg: Cfg { voice: off } });
        let thinking = tr("Annoncer la réflexion", "Announce thinking");
        let progress = tr("Lire les points d’avancement", "Speak progress updates");
        let tools = tr("Annoncer l’activité des outils", "Announce tool activity");
        let mut clicks = 0;
        for width in [760., 520.] {
            cx.simulate_resize(size(px(width), px(600.)));
            let (scene, texts) = observe(cx, &view);
            for title in [thinking, progress, tools] {
                let hits: Vec<_> = texts.iter().filter(|(t, _)| t == title).collect();
                assert!(hits.len() == 1 && painted(&scene, hits[0].1, title), "unreadable {title:?}");
                let at = SWITCHES.with(|r| r.borrow()[title]);
                assert!(at.left() >= hits[0].1.right() && at.right() <= px(width), "switch outside row: {at:?}");
            }
            let about = texts.iter().map(|(t, _)| t.as_str()).find(|t| t.contains(tr("Pendant les outils", "During tool use"))).expect("progress help");
            for word in [tr("Désactivé par défaut", "Off by default"), tr("messages publics", "public messages"),
                tr("Jamais la réflexion cachée", "Never hidden reasoning"), tr("Une voix en ligne reçoit ces phrases", "An online voice receives these phrases")] {
                assert!(about.contains(word), "help lacks {word:?}");
            }
            let tool_about = texts.iter().map(|(t, _)| t.as_str()).find(|t| t.contains(tr("utilise vraiment un outil", "actually uses a tool"))).expect("tool help");
            for word in [tr("Désactivé par défaut", "Off by default"), tr("le HUD et la voix", "the HUD and the voice"),
                tr("description générique", "generic description"), tr("sans ses arguments", "without its arguments"),
                tr("Repli si le modèle ne commente pas", "Fallback if the model does not comment"),
                tr("Fonctionne aussi seul", "Also works on its own"), tr("La mission ne l’attend pas", "The task does not wait for it")] {
                assert!(tool_about.contains(word), "tool help lacks {word:?}");
            }
            let state = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).cfg.voice);
            // Outils seuls d'abord, puis chaque interrupteur ne bascule que sa propre option.
            for (title, flip) in [(tools, (false, false, true)), (thinking, (true, false, true)), (progress, (true, true, true)),
                (tools, (true, true, false)), (thinking, (false, true, false)), (progress, (false, false, false))] {
                observe(cx, &view);
                click(cx, SWITCHES.with(|r| r.borrow()[title]).center());
                let want = VoiceCfg { thinking_phrases: flip.0, model_progress: flip.1, tool_progress: flip.2 };
                assert_eq!(state(cx), want, "{title}");
                clicks += 1;
            }
        }

        clicks
    }
}

fn main() {
    for lang in [Language::Fr, Language::En] {
        // Les traces de rendu sont communes au thread. Isoler les fenêtres et leurs minuteries.
        let probe = || {
            let mut test = TestAppContext::single();
            test.update(|cx| { gpui_component::init(cx); apply_theme(cx); });
            test
        };
        let clicks = exercise(&mut probe(), lang);
        assert_eq!(clicks, 256);
        messages(&mut probe());
        hud::check(&mut probe());
        let activity = activity::check(&mut probe());
        let methods = skills::check(&mut probe());
        let watches = watches::check(&mut probe());
        let hands_free = hands_free::check(&mut probe());
        assert_eq!(announcements::check(&mut probe()), 12);
        println!("GPUI {lang:?}: {clicks} clicks, 16 lookup states, 9 message checks, keyboard, 5 HUD prompts, 2 destination checks, 4 installation pages, 14 transcription layouts, 2 list layouts, {activity} activity clicks, {methods} method cards, {watches} watch clicks, {hands_free} hands-free clicks and end phrase edits, 12 voice announcement clicks OK");
    }
}
