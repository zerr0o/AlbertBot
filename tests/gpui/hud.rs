//! Vraie vue du bandeau, fenêtre de test et visibilité simulée. Aucun HWND.
use super::{theme, tr, wrapped};
use gpui::{prelude::*, *};
use std::{cell::Cell, sync::{Arc, atomic::{AtomicBool, Ordering}}};

thread_local! {
    static CLEAR: Cell<bool> = Cell::new(false);
    static BOXES: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>> = Cell::new(None);
    static MARKER: Cell<Option<Bounds<Pixels>>> = Cell::new(None);
}
fn visible() -> bool { CLEAR.get() }
include!("hud_view.rs");

pub fn check(test: &mut TestAppContext) {
    let (view, cx) = test.add_window_view(|_, _| Hud {
        state: State::Ready, detail: tr("Essai", "Test").into(), presented: None, live: "".into(),
        retry_prompt: false, opacity: 1., compact: Compact::default(), unread: 123, running: 1, waiting: 0,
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
        let counter = if state == State::Confirm { "M : 1N : 99+".to_string() }
            else { format!("1 mission{}", unread_label(123).unwrap()) };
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
    live(&view, cx, &destinations);
    resize(cx, HUD_HEIGHT);
    missions(&view, cx);
    compact(&view, cx);
}

fn compact(view: &Entity<Hud>, cx: &mut VisualTestContext) {
    CLEAR.set(true);
    for corner in ["tl", "tr", "bl", "br"] {
        let flag = Arc::new(AtomicBool::new(false));
        for (running, unread, waiting, expected) in [
            (0, 0, 0, ""),
            (0, 1, 0, tr("0 mission | 1 notification", "0 missions | 1 notification")),
            (1, 0, 0, tr("1 mission | 0 notification", "1 mission | 0 notifications")),
            (1, 1, 0, "1 mission | 1 notification"),
            (2, 1, 3, "2 missions | 1 notification | 3 questions"),
            (4, 8, 0, "4 missions | 8 notifications"),
            (123, 123, 0, "123 missions | 99+ notifications"),
            (0, 0, 0, ""),
        ] {
            super::begin_frame();
            let already_shown = flag.load(Ordering::Acquire);
            MARKER.set(None);
            BOXES.set(None);
            view.update_in(cx, |v, _, cx| {
                v.state = State::Listening;
                v.detail = "Albert".into();
                v.compact.corner(corner);
                v.compact.show(Face::Standby);
                v.presented = Some(flag.clone());
                v.opacity = 1.;
                v.unread = unread;
                v.waiting = waiting;
                v.tick(running);
                while v.compact.advance() {}
                cx.notify();
            });
            cx.run_until_parked();
            let scene = super::frame();
            assert!(BOXES.get().is_none());
            let b = MARKER.get().expect("missing standby indicator");
            let (w, h) = if expected.is_empty() { (px(12.), px(12.)) } else if waiting > 0 { (px(356.), px(28.)) } else { (px(256.), px(28.)) };
            assert_eq!(b.size, size(w, h), "{corner} {expected}: {b:?}");
            assert_eq!(b.left(), if corner.ends_with('l') { px(0.) } else { px(HUD_WIDTH) - w });
            assert_eq!(b.top(), if corner.starts_with('t') { px(0.) } else { px(HUD_HEIGHT) - h });
            assert!(super::painted(&scene, b, expected), "{corner} {expected}");
            assert_eq!(scene.len(), expected.len());
            assert_eq!(flag.load(Ordering::Acquire), already_shown);
            cx.update(|w, cx| w.test_next_frame(cx));
            assert!(flag.load(Ordering::Acquire));
        }
    }
    // Le fondu du témoin n’est pas une perte de fenêtre, contrairement à une occultation.
    view.update_in(cx, |v, _, cx| { v.opacity = 0.; cx.notify(); });
    cx.run_until_parked();
    view.update_in(cx, |v, _, _| {
        let flag = v.presented.clone().unwrap();
        v.tick(0);
        assert!(flag.load(Ordering::Acquire));
        CLEAR.set(false);
        v.tick(0);
        assert!(!flag.load(Ordering::Acquire));
    });
    CLEAR.set(true);
    super::begin_frame();
    MARKER.set(None);
    view.update_in(cx, |v, _, cx| {
        v.compact.show(Face::Strip);
        v.opacity = 1.;
        v.detail = "Parlez".into();
        v.live = "bonjour".into();
        v.unread = 3;
        v.tick(2);
        cx.notify();
    });
    cx.run_until_parked();
    let scene = super::frame();
    let b = MARKER.get().unwrap();
    assert!(b.size.height < px(HUD_HEIGHT));
    wrapped(&scene, b, "ParlezM : 2 | N : 3bonjour");
}

// Compteur compact lu sur la ligne de titre, zéro compris, sans couper le titre
// ni les notifications, y compris devant un accord ou pendant l’écoute.
fn missions(view: &Entity<Hud>, cx: &mut VisualTestContext) {
    CLEAR.set(true);
    let unread = unread_label(123).unwrap();
    let shown = [State::Ready, State::Listening, State::Thinking, State::Speaking];
    for state in shown.into_iter().chain([State::Boot, State::Dictation, State::Tool, State::Error, State::Confirm]) {
        for (running, presented, messages) in [(0, false, 0), (1, false, 123), (123, false, 123), (2, true, 123), (0, true, 0)] {
            super::begin_frame();
            BOXES.set(None);
            view.update_in(cx, |v, _, cx| {
                v.state = state;
                v.detail = "PTT".into();
                v.presented = presented.then(|| Arc::new(AtomicBool::new(false)));
                v.live = "".into();
                v.unread = messages;
                v.tick(running);
                cx.notify();
            });
            cx.run_until_parked();
            let scene = super::frame();
            let (title, b) = BOXES.get().unwrap();
            let count = match running {
                0 => tr("0 mission", "0 missions").to_string(),
                1 => "1 mission".to_string(),
                n => format!("{n} missions"),
            };
            let count = if state == State::Confirm { format!("M : {running}") } else { count };
            let unread = if state == State::Confirm {
                if messages == 0 { "N : 0" } else { "N : 99+" }
            } else if messages == 0 { tr("0 notification", "0 notifications") } else { &unread };
            let expected: String = [state.label(), count.as_str(), unread].concat();
            let mut line: Vec<_> = scene.iter().filter(|(x, y, c)| !c.is_whitespace() && title.contains(&point(px(*x), px(*y)))).collect();
            line.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(line.iter().map(|g| g.2).eq(expected.chars().filter(|c| !c.is_whitespace())), "{state:?} {running}: clipped or misplaced mission count");
            assert!(title.right() <= px(HUD_WIDTH) && title.bottom() <= b.top());
            assert!(super::painted(&scene, b, "PTT"), "status hidden by the mission count");
        }
    }
    view.update_in(cx, |v, _, _| { v.presented = None; v.state = State::Ready; v.tick(1); });
}

// Transcription provisoire : fin lisible sur une ligne, sous un libellé intact,
// sans retirer l’accusé de la destination présentée ni redessiner pour rien.
fn live(view: &Entity<Hud>, cx: &mut VisualTestContext, destinations: &str) {
    cx.simulate_resize(size(px(HUD_WIDTH), px(HUD_HEIGHT)));
    cx.run_until_parked();
    CLEAR.set(true);
    let speech = tr(
        "je voudrais que tu ouvres le rapport trimestriel puis que tu résumes les trois points importants pour l’équipe de demain matin",
        "I would like you to open the quarterly report and then summarize the three important points for the team tomorrow morning",
    );
    let long_destination = "0123456789abcdef".repeat(10);
    for (shown, detail, speech, room) in [
        (false, tr("Parlez", "Speak").to_string(), speech.to_string(), true),
        (false, "PTT".to_string(), "👍🏽 日本語 é\u{301}".repeat(12) + " fin", true),
        (true, destinations.to_string(), speech.to_string(), true),
        (true, long_destination, speech.to_string(), false),
    ] {
        let flag = shown.then(|| Arc::new(AtomicBool::new(true)));
        super::begin_frame();
        BOXES.set(None);
        let _ = Window::test_text(true);
        view.update_in(cx, |v, _, cx| {
            v.state = State::Listening;
            v.detail = detail.clone().into();
            v.presented = flag.clone();
            v.live = "".into();
            v.opacity = 1.;
            assert!(v.live_text(live_tail(&speech), flag.as_ref()), "live text refused");
            assert!(!v.live_text(live_tail(&speech), flag.as_ref()), "redraw for the same text");
            cx.notify();
        });
        cx.run_until_parked();
        let scene = super::frame();
        let texts = Window::test_text(false);
        let (_, b) = BOXES.get().unwrap();
        let end = speech.rsplit(' ').next().unwrap();
        let line = texts.iter().find(|(t, _)| t.ends_with(end) && *t != detail);
        if shown { wrapped(&scene, b, &detail); }
        if !room {
            assert!(line.is_none(), "provisional text displaced a full destination");
        } else {
            let (text, bounds) = line.expect("provisional text not shown");
            assert!(text.starts_with('…') && speech.ends_with(text.trim_start_matches('…')), "unreadable end {text:?}");
            assert!(bounds.top() >= b.bottom() && bounds.bottom() <= px(HUD_HEIGHT) && bounds.right() <= px(HUD_WIDTH - 16.));
            // Les émojis de la sonde sont polychromes, hors de la trace monochrome.
            let mut glyphs: Vec<_> = scene.iter().filter(|(x, y, c)| !c.is_whitespace() && bounds.contains(&point(px(*x), px(*y)))).collect();
            glyphs.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(glyphs.windows(2).all(|p| (p[1].1 - p[0].1).abs() <= 1.), "provisional text wrapped");
            assert!(glyphs.iter().map(|g| g.2).eq(text.chars().filter(|c| !c.is_whitespace() && c.len_utf16() == 1)), "clipped provisional text {text:?}");
        }
        cx.update(|w, cx| w.test_next_frame(cx));
        if let Some(flag) = flag { assert!(flag.load(Ordering::Acquire), "acknowledgment lost"); }
    }
    view.update_in(cx, |v, _, _| { v.presented = None; v.live = "".into(); v.state = State::Ready; });
}
