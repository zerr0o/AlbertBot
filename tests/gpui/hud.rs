//! Vraie vue du bandeau, fenêtre de test et visibilité simulée. Aucun HWND.
use super::{theme, tr, wrapped};
use gpui::{prelude::*, *};
use std::{cell::Cell, sync::{Arc, atomic::{AtomicBool, Ordering}}};

thread_local! {
    static CLEAR: Cell<bool> = Cell::new(false);
    static BOXES: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>> = Cell::new(None);
}
fn visible() -> bool { CLEAR.get() }
include!("hud_view.rs");

pub fn check(test: &mut TestAppContext) {
    let (view, cx) = test.add_window_view(|_, _| Hud {
        state: State::Ready, detail: tr("Essai", "Test").into(), presented: None,
        retry_prompt: false, opacity: 1., unread: 123, running: 1,
    });
    let resize = |cx: &mut VisualTestContext, height| {
        cx.simulate_resize(size(px(HUD_WIDTH), px(height)));
        cx.run_until_parked();
    };
    resize(cx, HUD_HEIGHT);
    let normal = Window::take_test_frames().pop().unwrap();
    let (_, b) = BOXES.get().unwrap();
    assert!(super::painted(&normal, b, tr("Essai", "Test")), "missing ordinary status");
    let destinations = tr(
        "Contexte vers https://model.example.org:8443 · voix : https://voice.example.org",
        "Context to https://model.example.org:8443 · voice: https://voice.example.org",
    );
    for (state, clear, detail) in [
        (State::Listening, false, destinations.to_string()),
        (State::Listening, true, destinations.to_string()),
        (State::Confirm, false, tr("Lire le fichier de test ?", "Read the test file?").to_string()),
        (State::Confirm, true, tr("Déplacer le fichier de test ?", "Move the test file?").to_string()),
        (State::Confirm, true, "0123456789abcdef".repeat(10)),
    ] {
        let height = if state == State::Listening { HUD_HEIGHT } else { CONFIRM_HEIGHT };
        resize(cx, height);
        assert!(detail.chars().count() <= DETAIL_LIMIT);
        let flag = Arc::new(AtomicBool::new(false));
        CLEAR.set(clear);
        BOXES.set(None);
        super::begin_frame();
        view.update_in(cx, |v, _, cx| {
            v.state = state;
            v.detail = detail.clone().into();
            v.presented = Some(flag.clone());
            v.opacity = 0.; // Le fondu du pointeur ne doit pas masquer la question.
            cx.notify();
        });
        cx.run_until_parked();
        let scene = super::frame();
        let (title, b) = BOXES.get().unwrap();
        assert!(title.top() >= px(0.) && title.bottom() <= b.top());
        assert!(b.left() >= px(0.) && b.right() <= px(HUD_WIDTH) && b.bottom() <= px(height));
        let heading = state.label();
        let counter = unread_label(123).unwrap();
        let mut line: Vec<_> = scene.iter().filter(|(x, y, _)| title.contains(&point(px(*x), px(*y)))).collect();
        line.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(line.iter().map(|g| g.2).eq(heading.chars().chain(counter.chars())), "clipped title or counter");
        wrapped(&scene, b, &detail);
        assert!(!flag.load(Ordering::Acquire), "premature acknowledgment");
        cx.update(|w, cx| w.test_next_frame(cx));
        assert_eq!(flag.load(Ordering::Acquire), clear, "acknowledgment despite coverage or not issued");
        if !clear {
            // Comme dans le pont : pas de redessin si tous les autres indicateurs restent fixes.
            let tick = |cx: &mut VisualTestContext| {
                let redraw = view.update_in(cx, |v, _, cx| {
                    let changed = v.tick(v.running);
                    if changed { cx.notify(); }
                    changed
                });
                cx.run_until_parked();
                redraw
            };
            super::begin_frame();
            assert!(!tick(cx), "redrawing a covered prompt");
            CLEAR.set(true);
            assert!(tick(cx), "uncovered prompt never redrawn");
            let scene = super::frame();
            let (_, b) = BOXES.get().unwrap();
            wrapped(&scene, b, &detail);
            assert!(!flag.load(Ordering::Acquire), "acknowledgment before fresh frame");
            cx.update(|w, cx| w.test_next_frame(cx));
            assert!(flag.load(Ordering::Acquire), "uncovered prompt never acknowledged");
            assert!(!tick(cx), "redrawing a visible prompt unnecessarily");
            CLEAR.set(false);
            tick(cx);
            assert!(!flag.load(Ordering::Acquire), "approval survived loss of visibility");
            CLEAR.set(true);
            assert!(!tick(cx));
            cx.update(|w, cx| w.test_next_frame(cx));
            assert!(!flag.load(Ordering::Acquire), "a revoked approval was revived");
        } else {
            resize(cx, 50.);
            assert!(!flag.load(Ordering::Acquire), "approval survived clipping");
            resize(cx, height);
            cx.update(|w, cx| w.test_next_frame(cx));
            assert!(!flag.load(Ordering::Acquire), "a lost approval was revived");
        }
    }
    // Comme dans le pont natif, changement d’état puis de taille, avant le rappel.
    // Une trame initiale illisible ou devenue trop étroite ne doit jamais suffire.
    for initially_small in [true, false] {
        let flag = Arc::new(AtomicBool::new(false));
        CLEAR.set(true);
        resize(cx, if initially_small { 50. } else { HUD_HEIGHT });
        view.update_in(cx, |v, _, cx| {
            v.state = State::Confirm;
            v.detail = tr("Lire ceci ?", "Read this?").into();
            v.presented = Some(flag.clone());
            cx.notify();
        });
        cx.run_until_parked();
        if !initially_small { resize(cx, 50.); }
        cx.update(|w, cx| w.test_next_frame(cx));
        assert!(!flag.load(Ordering::Acquire), "clipped before acknowledgment");
        resize(cx, CONFIRM_HEIGHT);
        let scene = Window::take_test_frames().pop().unwrap();
        let (_, b) = BOXES.get().unwrap();
        wrapped(&scene, b, tr("Lire ceci ?", "Read this?"));
        cx.update(|w, cx| w.test_next_frame(cx));
        assert!(flag.load(Ordering::Acquire), "first complete presentation not acknowledged");
    }
    resize(cx, HUD_HEIGHT);
}
