//! Vraie section « Surveillances de fichiers » : rangées, Pause, Reprendre, Supprimer.
//! Surveillances simulées en mémoire. Ni configuration, ni dossier, ni notification.
use super::{begin_frame, frame, painted, wrapped, theme::*, tr, ui::{self, c, Kind}};
use gpui::{prelude::*, *};
use std::cell::RefCell;

thread_local! {
    static LIST: RefCell<Vec<inbox::watch::Info>> = RefCell::new(Vec::new());
    static CALLS: RefCell<Vec<String>> = RefCell::new(Vec::new());
}

mod inbox {
    pub mod watch {
        #[derive(Debug, Clone, PartialEq)]
        pub enum Command { Add { file: String, change: bool }, Pause(u64), Resume(u64), Remove(u64), List, Help }
        #[derive(Clone, PartialEq)]
        pub struct Info { pub id: u64, pub file: String, pub change: bool, pub paused: bool }
        pub fn snapshot() -> Vec<Info> { super::super::LIST.with(|l| l.borrow().clone()) }
        pub fn apply(cmd: Command) -> String {
            let call = match &cmd {
                Command::Pause(id) => format!("pause {id}"),
                Command::Resume(id) => format!("resume {id}"),
                Command::Remove(id) => format!("remove {id}"),
                other => panic!("unexpected command {other:?}"),
            };
            super::super::LIST.with(|l| {
                let mut l = l.borrow_mut();
                match cmd {
                    Command::Pause(id) | Command::Resume(id) => {
                        let w = l.iter_mut().find(|w| w.id == id).expect("unknown watch");
                        w.paused = matches!(cmd, Command::Pause(_));
                    }
                    Command::Remove(id) => l.retain(|w| w.id != id),
                    _ => unreachable!(),
                }
            });
            super::super::CALLS.with(|c| c.borrow_mut().push(call.clone()));
            format!("ok {call}")
        }
    }
}

pub struct Settings { note: String }
include!("watches_view.rs");
impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(watches(cx))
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

/// Bloc lisible sur une ligne, entier dans la fenêtre. `row` limite la recherche à une rangée.
fn find(scene: &[(f32, f32, char)], texts: &Texts, text: &str, width: f32, row: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let hits: Vec<_> = texts.iter().filter(|(t, b)| t == text
        && row.is_none_or(|r| (b.center().y - r.center().y).abs() < px(ROW_H / 2.))).collect();
    assert_eq!(hits.len(), 1, "expected one {text:?}");
    let b = hits[0].1;
    assert!(b.left() >= px(0.) && b.right() <= px(width) && painted(scene, b, text), "unreadable {text:?}: {b:?}");
    b
}

/// Libellé de surveillance : peut passer à la ligne à côté des boutons, jamais rogné.
fn find_line(scene: &[(f32, f32, char)], texts: &Texts, text: &str, width: f32) -> Bounds<Pixels> {
    let hits: Vec<_> = texts.iter().filter(|(t, _)| t == text).collect();
    assert_eq!(hits.len(), 1, "expected one {text:?}");
    let b = hits[0].1;
    assert!(b.left() >= px(0.) && b.right() <= px(width), "overflow {text:?}: {b:?}");
    wrapped(scene, b, text);
    b
}

fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

pub fn check(test: &mut TestAppContext) -> usize {
    let (view, cx) = test.add_window_view(|_, _| Settings { note: String::new() });
    let info = |id, file: &str, change, paused| inbox::watch::Info { id, file: file.into(), change, paused };
    let line = |id, file, what, paused: bool| {
        let l = crate::tr_fmt!("N° {} · {} · {}", "No. {} · {} · {}", id, file, what);
        if paused { l + tr(" · en pause", " · paused") } else { l }
    };
    let (arrival, change) = (tr("arrivée", "arrival"), tr("modification", "change"));
    let (pause, resume, remove) = (tr("Pause", "Pause"), tr("Reprendre", "Resume"), tr("Supprimer", "Remove"));
    let mut clicks = 0;
    for width in [760., 480.] {
        cx.simulate_resize(size(px(width), px(400.)));
        LIST.with(|l| *l.borrow_mut() = vec![info(1, "rapport.pdf", false, false), info(2, "notes.txt", true, true)]);
        CALLS.with(|c| c.borrow_mut().clear());
        view.update_in(cx, |v, _, _| v.note.clear());
        let (scene, texts) = observe(cx, &view);
        find(&scene, &texts, tr("Surveillances de fichiers", "File watches"), width, None);
        let one = find_line(&scene, &texts, &line(1, "rapport.pdf", arrival, false), width);
        let two = find_line(&scene, &texts, &line(2, "notes.txt", change, true), width);
        assert!(one.bottom() <= two.top(), "watch order");
        find(&scene, &texts, resume, width, Some(two));
        find(&scene, &texts, remove, width, Some(two));

        // Pause : la rangée 1 passe en pause et propose Reprendre.
        click(cx, find(&scene, &texts, pause, width, Some(one)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok pause 1");
        let (scene, texts) = observe(cx, &view);
        let one = find_line(&scene, &texts, &line(1, "rapport.pdf", arrival, true), width);
        assert!(!texts.iter().any(|(t, _)| t == pause), "Pause still shown");

        click(cx, find(&scene, &texts, resume, width, Some(one)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok resume 1");
        let (scene, texts) = observe(cx, &view);
        let one = find_line(&scene, &texts, &line(1, "rapport.pdf", arrival, false), width);
        find(&scene, &texts, pause, width, Some(one));

        // Supprimer n'agit que sur sa rangée.
        click(cx, find(&scene, &texts, remove, width, Some(one)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok remove 1");
        let (scene, texts) = observe(cx, &view);
        let gone = [line(1, "rapport.pdf", arrival, false), line(1, "rapport.pdf", arrival, true)];
        assert!(!texts.iter().any(|(t, _)| gone.contains(t)), "removed watch still shown");
        let two = find_line(&scene, &texts, &line(2, "notes.txt", change, true), width);
        click(cx, find(&scene, &texts, remove, width, Some(two)).center());
        clicks += 1;
        let (scene, texts) = observe(cx, &view);
        find(&scene, &texts, tr("Aucune surveillance.", "No watches."), width, None);
        assert_eq!(CALLS.with(|c| c.borrow().clone()), ["pause 1", "resume 1", "remove 1", "remove 2"]);
    }
    clicks
}
