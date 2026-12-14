//! Vraie liste « Activité » : rangées, Arrêter, Reprendre et dépliage du bilan.
//! Missions simulées. Arrêt et reprise ne font que noter l'appel.
//! Processus de fond simulés : texte fixe, aucun vrai processus ni disque.
//! Pagination : missions terminées simulées en plus, navigation par 10.
use super::{begin_frame, frame, painted, theme::*, tr, ui::{self, c, Kind}};
use gpui::{prelude::*, *};
use std::cell::{Cell, RefCell};

thread_local! {
    static CALLS: RefCell<Vec<String>> = RefCell::new(Vec::new());
    /// Missions terminées ajoutées après s1 et s2 : s3, s4…
    static EXTRA: Cell<usize> = Cell::new(0);
}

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
        let mut list = vec![
            info("s1", State::Running, false, "", ""),
            info("s2", State::Interrupted, true, "Valider la fusion ?", "Deux fichiers modifiés.\nTests verts."),
        ];
        let extra = super::EXTRA.with(|e| e.get());
        list.extend((3..3 + extra).map(|i| info(&format!("s{i}"), State::Done, false, "", "")));
        list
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

pub struct Subagents { list: Vec<Info>, open: Option<String>, page: usize, processes: Vec<(String, String, bool)>, all_processes: bool }
impl Subagents {
    pub fn reload(&mut self) { self.list = newest_first(subagents::snapshot()); self.page = paging(self.list.len(), self.page).0; }
}
pub struct Settings { subagents: Subagents, page_focus: FocusHandle, note: String, compact: bool }
include!("activity_view.rs");
impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(render_list(&self.subagents, self.compact, cx)).child(render_processes(&self.subagents, self.compact, cx))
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
        let mut list = Subagents { list: Vec::new(), open: None, page: 0, processes: Vec::new(), all_processes: false };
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
        assert!(!texts.iter().any(|(t, _)| t == tr("Suivant", "Next")), "pager shown for two missions");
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
    clicks + processes(cx, &view) + pages(cx, &view)
}

/// Texte du compteur de pages, comme la vue.
fn counter(first: usize, last: usize, total: usize, n: usize, pages: usize) -> String {
    crate::tr_fmt!("{first}–{last} sur {total} · page {n}/{pages}", "{first}–{last} of {total} · page {n}/{pages}")
}

/// 23 missions : trois pages de 10, plus récente en haut, toutes accessibles.
/// Bornes inactives, page gardée au rafraîchissement, recalée si la liste rétrécit.
fn pages(cx: &mut VisualTestContext, view: &Entity<Settings>) -> usize {
    let (prev, next) = (tr("Précédent", "Previous"), tr("Suivant", "Next"));
    let page = |cx: &mut VisualTestContext| cx.update(|_, cx| view.read(cx).subagents.page);
    let ids = |texts: &Texts, range: std::ops::RangeInclusive<usize>| range.filter(|i| texts.iter().any(|(t, _)| *t == format!("s{i}"))).count();
    let mut clicks = 0;
    for (width, compact) in [(760., false), (480., true)] {
        cx.simulate_resize(size(px(width), px(720.)));
        EXTRA.with(|e| e.set(21));
        view.update_in(cx, |v, _, _| {
            v.compact = compact;
            v.note.clear();
            let a = &mut v.subagents;
            (a.open, a.page, a.processes) = (None, 0, Vec::new());
            a.reload();
        });
        CALLS.with(|c| c.borrow_mut().clear());

        // Page 1 : s23 à s14, Précédent inactif.
        let (scene, texts) = observe(cx, view);
        let count = find(&scene, &texts, &counter(1, 10, 23, 1, 3), width);
        assert!(find(&scene, &texts, "s23", width).bottom() <= find(&scene, &texts, "s14", width).top(), "newest mission must be first");
        assert!(find(&scene, &texts, "s14", width).bottom() <= count.top(), "pager must follow the rows");
        assert_eq!((ids(&texts, 14..=23), ids(&texts, 1..=13)), (10, 0), "page 1 rows");
        click(cx, find(&scene, &texts, prev, width).center());
        clicks += 1;
        assert_eq!(page(cx), 0, "Previous active on the first page");

        // Pages 2 et 3 : s13 à s4, puis s3 à s1 avec leurs actions.
        click(cx, find(&scene, &texts, next, width).center());
        clicks += 1;
        let (scene, texts) = observe(cx, view);
        find(&scene, &texts, &counter(11, 20, 23, 2, 3), width);
        assert_eq!((ids(&texts, 4..=13), ids(&texts, 1..=3) + ids(&texts, 14..=23)), (10, 0), "page 2 rows");
        click(cx, find(&scene, &texts, next, width).center());
        clicks += 1;
        let (scene, texts) = observe(cx, view);
        find(&scene, &texts, &counter(21, 23, 23, 3, 3), width);
        assert_eq!((ids(&texts, 1..=3), ids(&texts, 4..=23)), (3, 0), "page 3 rows");
        for t in [tr("Arrêter", "Stop"), tr("Reprendre", "Resume")] { find(&scene, &texts, t, width); }
        click(cx, find(&scene, &texts, next, width).center());
        clicks += 1;
        assert_eq!(page(cx), 2, "Next active on the last page");

        // Rafraîchissement : même page. Liste réduite à 12 : dernière page affichée.
        view.update_in(cx, |v, _, _| v.subagents.reload());
        let (scene, texts) = observe(cx, view);
        find(&scene, &texts, &counter(21, 23, 23, 3, 3), width);
        EXTRA.with(|e| e.set(10));
        view.update_in(cx, |v, _, _| v.subagents.reload());
        let (scene, texts) = observe(cx, view);
        find(&scene, &texts, &counter(11, 12, 12, 2, 2), width);
        assert_eq!((ids(&texts, 1..=2), ids(&texts, 3..=12)), (2, 0), "clamped page rows");
        click(cx, find(&scene, &texts, prev, width).center());
        clicks += 1;
        let (scene, texts) = observe(cx, view);
        find(&scene, &texts, &counter(1, 10, 12, 1, 2), width);
        assert_eq!((ids(&texts, 3..=12), ids(&texts, 1..=2)), (10, 0), "back to page 1");

        // Navigation seule : aucune mission arrêtée, reprise ou dépliée.
        assert!(CALLS.with(|c| c.borrow().is_empty()), "pager stopped or resumed a mission");
        assert!(cx.update(|_, cx| { let v = view.read(cx); v.subagents.open.is_none() && v.note.is_empty() }), "pager changed a mission");
    }
    EXTRA.with(|e| e.set(0));
    clicks
}

/// Deux actifs puis cinq terminés : actifs et trois récents visibles, le reste replié.
fn processes(cx: &mut VisualTestContext, view: &Entity<Settings>) -> usize {
    let rows: Vec<(String, String, bool)> = (1..=7).map(|i| {
        let active = i <= 2;
        let state = if active { format!("{} 10:0{i}", tr("en cours depuis", "running since")) } else { format!("{} 09:0{i}", tr("terminé à", "ended at")) };
        (format!("p{i} · build"), state, active)
    }).collect();
    let mut clicks = 0;
    for (width, compact) in [(760., false), (480., true)] {
        cx.simulate_resize(size(px(width), px(640.)));
        view.update_in(cx, |v, _, _| {
            v.compact = compact;
            v.subagents.open = None;
            v.subagents.processes = rows.clone();
            v.subagents.all_processes = false;
        });
        let (scene, texts) = observe(cx, view);
        let mut top = find(&scene, &texts, "s1", width).bottom();
        for (name, state, _) in &rows[..5] {
            let n = find(&scene, &texts, name, width);
            let s = find(&scene, &texts, state, width);
            assert!(n.top() >= top && s.top() >= n.top() - px(1.), "process order: {name}");
            top = n.bottom();
        }
        assert!(!texts.iter().any(|(t, _)| t == &rows[5].0), "finished process not folded");
        // Lecture seule : aucun bouton d'arrêt de plus que celui de la mission s1.
        assert_eq!(texts.iter().filter(|(t, _)| t == tr("Arrêter", "Stop")).count(), 1);
        let more = crate::tr_fmt!("Afficher les terminés (+{})", "Show finished (+{})", 2);
        click(cx, find(&scene, &texts, &more, width).center());
        clicks += 1;
        let (scene, texts) = observe(cx, view);
        for (name, state, _) in &rows[5..] { find(&scene, &texts, name, width); find(&scene, &texts, state, width); }
        click(cx, find(&scene, &texts, tr("Masquer les terminés", "Hide finished"), width).center());
        clicks += 1;
        let (_, texts) = observe(cx, view);
        assert!(!texts.iter().any(|(t, _)| t == &rows[6].0), "finished process not folded again");
        assert!(cx.update(|_, cx| view.read(cx).subagents.open.is_none()) && CALLS.with(|c| c.borrow().len()) == 2, "process list changed missions");
    }
    clicks
}
