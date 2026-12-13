//! Vraie liste « Activité » : rangées, Arrêter, Reprendre et dépliage du bilan.
//! Missions simulées. Arrêt et reprise ne font que noter l'appel.
use super::{begin_frame, frame, painted, theme::*, tr, ui::{self, c, Kind}};
use gpui::{prelude::*, *};
use std::cell::RefCell;

thread_local! { static CALLS: RefCell<Vec<String>> = RefCell::new(Vec::new()); }

mod subagents {
    #[derive(Clone, PartialEq)]
    pub enum State { Running, Done, Blocked, Failed, Stopped, Interrupted }
    #[derive(Clone)]
    pub struct Info {
        pub id: String, pub task: String, pub state: State, pub minutes: u64, pub last_note: String,
        pub resumable: bool, pub decision: String, pub outcome: String,
    }
    /// Ordre de lancement, comme le registre réel.
    pub fn snapshot() -> Vec<Info> {
        let info = |id: &str, state, resumable, decision: &str, outcome: &str| Info {
            id: id.into(), task: "Corrige le test\n  vite".into(), state, minutes: 3, last_note: String::new(),
            resumable, decision: decision.into(), outcome: outcome.into(),
        };
        vec![
            info("s1", State::Running, false, "", ""),
            info("s2", State::Interrupted, true, "Valider la fusion ?", "Deux fichiers modifiés.\nTests verts."),
        ]
    }
    pub fn stop(id: &str) -> Result<String, String> {
        super::CALLS.with(|c| c.borrow_mut().push(format!("stop {id}")));
        Ok(format!("{id} arrêtée"))
    }
}
mod orchestrator {
    pub fn resume_mission(id: &str) -> bool {
        super::CALLS.with(|c| c.borrow_mut().push(format!("resume {id}")));
        true
    }
}
use subagents::{Info, State};

pub struct Subagents { list: Vec<Info>, open: Option<String> }
impl Subagents {
    pub fn reload(&mut self) { self.list = newest_first(subagents::snapshot()); }
}
pub struct Settings { subagents: Subagents, page_focus: FocusHandle, note: String, compact: bool }
include!("activity_view.rs");
impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(render_list(&self.subagents, self.compact, cx))
    }
}

type Texts = Vec<(String, Bounds<Pixels>)>;
fn observe(cx: &mut VisualTestContext, view: &Entity<Settings>) -> (Vec<(f32, f32, char)>, Texts) {
    begin_frame();
    Window::test_text(true);
    view.update_in(cx, |_, _, cx| cx.notify());
    cx.run_until_parked();
    let scene = frame();
    (scene, Window::test_text(false))
}

/// Bloc unique, entier dans la fenêtre et lisible sur une ligne.
fn find(scene: &[(f32, f32, char)], texts: &Texts, text: &str, width: f32) -> Bounds<Pixels> {
    let hits: Vec<_> = texts.iter().filter(|(t, _)| t == text).collect();
    assert_eq!(hits.len(), 1, "expected one {text:?}");
    let b = hits[0].1;
    assert!(b.left() >= px(0.) && b.right() <= px(width) && painted(scene, b, text), "unreadable {text:?}: {b:?}");
    b
}

fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

pub fn check(test: &mut TestAppContext) -> usize {
    let (view, cx) = test.add_window_view(|_, cx| {
        let mut list = Subagents { list: Vec::new(), open: None };
        list.reload();
        Settings { subagents: list, page_focus: cx.focus_handle(), note: String::new(), compact: false }
    });
    let stop = tr("Arrêter", "Stop");
    let resume = tr("Reprendre", "Resume");
    let decide = crate::tr_fmt!("À décider : {}", "To decide: {}", "Valider la fusion ?");
    let mut clicks = 0;
    for (width, compact) in [(760., false), (480., true)] {
        cx.simulate_resize(size(px(width), px(400.)));
        view.update_in(cx, |v, _, _| { v.compact = compact; v.subagents.open = None; v.note.clear(); });
        CALLS.with(|c| c.borrow_mut().clear());
        let (scene, texts) = observe(cx, &view);
        // Plus récente en haut, décision visible repliée, bilan masqué.
        let s2 = find(&scene, &texts, "s2", width);
        let s1 = find(&scene, &texts, "s1", width);
        assert!(s2.top() < s1.top(), "newest mission must be first");
        for t in [tr("interrompu", "interrupted"), tr("en cours", "running"), decide.as_str()] { find(&scene, &texts, t, width); }
        assert!(!texts.iter().any(|(t, _)| t == tr("Bilan", "Outcome")), "outcome shown while folded");
        let stop_at = find(&scene, &texts, stop, width);
        let resume_at = find(&scene, &texts, resume, width);
        // Chaque bouton n'agit que sur sa rangée et ne déplie pas la mission.
        assert!((stop_at.center().y - s1.center().y).abs() < px(ROW_H / 2.) && (resume_at.center().y - s2.center().y).abs() < px(ROW_H / 2.));

        click(cx, stop_at.center());
        clicks += 1;
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.subagents.open.is_none(), "Stop expanded the row");
            assert_eq!(v.note, crate::tr_fmt!("Mission {}.", "Mission {}.", "s1 arrêtée"));
        });
        click(cx, resume_at.center());
        clicks += 1;
        cx.update(|_, cx| {
            let v = view.read(cx);
            assert!(v.subagents.open.is_none(), "Resume expanded the row");
            assert_eq!(v.note, crate::tr_fmt!("Reprise de {} demandée.", "Resume of {} requested.", "s2"));
        });
        assert_eq!(CALLS.with(|c| c.borrow().clone()), ["stop s1", "resume s2"]);

        // Clic sur l'identifiant : déplier le bilan de la mission à décider.
        click(cx, s2.center());
        clicks += 1;
        assert!(cx.update(|_, cx| view.read(cx).subagents.open.as_deref() == Some("s2")), "row did not expand");
        let (scene, texts) = observe(cx, &view);
        let outcome = find(&scene, &texts, tr("Bilan", "Outcome"), width);
        let first = find(&scene, &texts, "Deux fichiers modifiés.", width);
        let second = find(&scene, &texts, "Tests verts.", width);
        let decision = find(&scene, &texts, decide.as_str(), width);
        let s1 = find(&scene, &texts, "s1", width);
        assert!(decision.bottom() <= outcome.top() && outcome.bottom() <= first.top() && first.bottom() <= second.top() && second.bottom() <= s1.top(), "outcome order");
        find(&scene, &texts, tr("Aucune note pour l'instant.", "No notes yet."), width);
        click(cx, find(&scene, &texts, "s2", width).center());
        clicks += 1;
        assert!(cx.update(|_, cx| view.read(cx).subagents.open.is_none()), "row did not fold");
        assert_eq!(CALLS.with(|c| c.borrow().len()), 2, "row click must not stop or resume");
    }
    clicks
}
