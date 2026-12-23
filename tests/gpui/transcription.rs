//! Vraie page « Transcription » dans la vraie fenêtre de réglages : vraies options
//! du catalogue, vrais badges CPU/GPU. États des lots simulés : aucun disque,
//! aucun moteur, aucun téléchargement.
use crate::install::{percent, size};
use crate::ui::{self, c, Kind};
use crate::i18n::tr;
use crate::stt::Load;
use crate::theme::*;
use crate::{begin_frame, click, frame, painted, Page, Settings};
use gpui::{prelude::*, *};
use models::{hardware, transcriptions, State, AUTO};
use std::{cell::{Cell, RefCell}, collections::BTreeMap};

pub(crate) mod models {
    pub use crate::install::catalog::{auto_order, hardware, pack, transcriptions, Pack, State, AUTO, PACKS};
    use crate::i18n::tr;
    pub const INSTALLED: &str = "whisper-large-v3-turbo-q5";
    pub const MISSING: &str = "whisper-large-v3";
    /// Un état de chaque sorte : installé, téléchargement, absent, deux échecs.
    pub fn state(id: &str) -> State {
        match id {
            INSTALLED | "parakeet-int8" => State::Installed,
            "parakeet" => State::Downloading(250_000_000, 1_000_000_000),
            "whisper-large-v3-q5" => State::Failed(crate::install::catalog::mismatch(&pack(id).unwrap().files[0])),
            "whisper-medium" => State::Failed("ab".repeat(60)),
            _ => State::Missing,
        }
    }
    pub fn installed(id: &str) -> bool { state(id) == State::Installed }
    pub fn download(_: &str) { panic!("no real download") }
    pub fn resolve_transcription(choice: &str, installed: impl Fn(&str) -> bool) -> Result<&'static Pack, String> {
        match pack(choice.trim()).filter(|p| p.transcription) {
            Some(p) if installed(p.id) => Ok(p),
            Some(p) => Err(crate::tr_fmt!("transcription « {} » non installée", "transcription \"{}\" is not installed", tr(p.name, p.name_en))),
            None => auto_order(crate::cuda::available()).iter().find(|id| installed(id)).and_then(|id| pack(id))
                .ok_or_else(|| tr("modèle de transcription absent", "transcription model missing").to_string()),
        }
    }
}

fn load_error() -> String { panic!("no real engine") }

thread_local! {
    /// Limites de chaque option, relevées au préaffichage.
    static ROW_BOUNDS: RefCell<BTreeMap<&'static str, Bounds<Pixels>>> = RefCell::new(BTreeMap::new());
    /// Noms allongés : vrais identifiants, vraies descriptions, vrais badges.
    static LONG: Cell<bool> = Cell::new(false);
    static LEAKED: RefCell<BTreeMap<String, &'static str>> = RefCell::new(BTreeMap::new());
}

fn longer(name: &'static str, extra: &'static str) -> &'static str {
    let text = format!("{name}{extra}");
    LEAKED.with(|l| *l.borrow_mut().entry(text.clone()).or_insert_with(|| &*Box::leak(text.into_boxed_str())))
}

/// Options affichées par `render` : le catalogue réel, noms allongés en mode LONG.
fn rows() -> Vec<(&'static str, Text, Text)> {
    transcriptions().into_iter().map(|(value, name, about)| {
        if !LONG.get() { return (value, name, about); }
        (value, (longer(name.0, " · moteur local de transcription vocale haute précision"),
                 longer(name.1, " · high accuracy local speech transcription engine")), about)
    }).collect()
}

include!("transcription_view.rs");

/// Lignes de glyphes visibles (sans espaces), en ordre de lecture.
fn lines(scene: &[(f32, f32, char)], b: Bounds<Pixels>) -> Vec<String> {
    let mut g: Vec<_> = scene.iter().filter(|(x, y, ch)| !ch.is_whitespace() && b.contains(&point(px(*x), px(*y)))).copied().collect();
    g.sort_by(|p, q| p.1.total_cmp(&q.1).then(p.0.total_cmp(&q.0)));
    let mut out: Vec<(f32, f32, String)> = Vec::new();
    for (x, y, ch) in g {
        match out.last_mut() {
            Some((top, last, line)) if y - *top <= 1. => {
                assert!(x > *last, "overlapping glyphs in {b:?}");
                *last = x;
                line.push(ch);
            }
            _ => out.push((y, x, ch.to_string())),
        }
    }
    out.into_iter().map(|l| l.2).collect()
}

/// Coupure aux espaces seulement : jamais un mot sur deux lignes, jamais une lettre par ligne.
fn whole_words(scene: &[(f32, f32, char)], b: Bounds<Pixels>, text: &str) -> usize {
    let lines = lines(scene, b);
    let mut words = text.split_whitespace();
    for line in &lines {
        let mut rest = line.as_str();
        while !rest.is_empty() {
            rest = words.next().and_then(|w| rest.strip_prefix(w))
                .unwrap_or_else(|| panic!("{text:?} broken inside a word or vertical: {lines:?} in {b:?}"));
        }
    }
    assert!(words.next().is_none() && !lines.is_empty(), "{text:?} clipped: {lines:?} in {b:?}");
    lines.len()
}

/// Texte long (une erreur peut être un seul mot) : complet, ordonné, pas une lettre par ligne.
fn readable(scene: &[(f32, f32, char)], b: Bounds<Pixels>, text: &str) {
    let lines = lines(scene, b);
    assert!(lines.concat().chars().eq(text.chars().filter(|ch| !ch.is_whitespace())), "clipped or overlapping {text:?}: {lines:?} in {b:?}");
    let short = lines.iter().rev().skip(1).any(|l| l.chars().count() < 4);
    assert!(!short, "vertical lettering in {text:?}: {lines:?}");
}

fn overlap(a: Bounds<Pixels>, b: Bounds<Pixels>) -> bool {
    let e = px(0.5);
    a.left() < b.right() - e && b.left() < a.right() - e && a.top() < b.bottom() - e && b.top() < a.bottom() - e
}

type Frame = (Vec<(f32, f32, char)>, Vec<(String, Bounds<Pixels>)>, BTreeMap<&'static str, Bounds<Pixels>>);
fn shot(cx: &mut VisualTestContext, view: &Entity<Settings>, offset: Pixels) -> Frame {
    cx.run_until_parked();
    begin_frame();
    ROW_BOUNDS.with(|r| r.borrow_mut().clear());
    Window::test_text(true);
    view.update_in(cx, |s, _, cx| { s.page_scroll.set_offset(point(px(0.), -offset)); cx.notify(); });
    cx.run_until_parked();
    let scene = frame();
    (scene, Window::test_text(false), ROW_BOUNDS.take())
}

/// Textes attendus dans une option, hors nom : badge, description, erreur, colonne de droite.
fn expected(value: &'static str, name: &str, about: &str) -> Vec<String> {
    let mut all = vec![name.to_string(), about.to_string()];
    if !hardware(value).is_empty() { all.push(hardware(value).into()); }
    match models::state(value) {
        _ if value == AUTO => {}
        State::Installed => all.push(tr("Installé", "Installed").into()),
        State::Downloading(done, total) => all.push(crate::tr_fmt!("Téléchargement · {} %", "Downloading · {}%", percent(done, total))),
        state => {
            all.push(size(models::pack(value).unwrap().size()));
            let label = if let State::Failed(e) = state { all.push(e); tr("Réessayer", "Retry") } else { tr("Télécharger", "Download") };
            all.push(label.into());
        }
    }
    all.sort();
    all
}

/// Une option entière : textes lisibles, titre (nom + badge) sans lettres
/// verticales, au-dessus de la description, sans chevaucher l'état à droite.
fn check_row(scene: &[(f32, f32, char)], texts: &[(String, Bounds<Pixels>)], row: Bounds<Pixels>,
             (value, name, about): (&'static str, &str, &str)) -> (Bounds<Pixels>, Bounds<Pixels>) {
    let mine: Vec<_> = texts.iter().filter(|(_, b)| row.contains(&b.center())).collect();
    let mut seen: Vec<_> = mine.iter().map(|(t, _)| t.clone()).collect();
    seen.sort();
    assert_eq!(seen, expected(value, name, about), "texts of {value} at {row:?}");
    let at = |text: &str| mine.iter().find(|(t, _)| t == text).unwrap().1;
    let e = px(0.5);
    for (i, (text, b)) in mine.iter().enumerate() {
        assert!(b.size.width > px(0.) && b.left() >= row.left() - e && b.right() <= row.right() + e
            && b.top() >= row.top() - e && b.bottom() <= row.bottom() + e, "{text:?} outside its option {value}: {b:?} vs {row:?}");
        for (other, o) in &mine[i + 1..] { assert!(!overlap(*b, *o), "{text:?} overlaps {other:?} in {value}: {b:?} / {o:?}"); }
    }
    let n = at(name);
    let mut title = vec![n];
    // Vrais noms : une seule ligne ; noms longs : coupure entre les mots.
    if LONG.get() { whole_words(scene, n, name); } else { assert!(painted(scene, n, name), "name not on one line: {name:?} {n:?}"); }
    let tag = hardware(value);
    if !tag.is_empty() {
        let t = at(tag);
        assert!(painted(scene, t, tag), "badge not on one line: {tag:?} {t:?}");
        assert!(t.top() >= n.bottom() - e || (t.left() >= n.right() - e && t.top() < n.bottom()), "badge misplaced: {t:?} vs name {n:?}");
        title.push(t);
    }
    let a = at(about);
    readable(scene, a, about);
    let mut content = vec![a];
    for t in &title { assert!(t.bottom() <= a.top() + e && t.left() >= a.left() - e, "title over description in {value}: {t:?} vs {a:?}"); }
    if let State::Failed(err) = models::state(value) {
        let r = at(&err);
        readable(scene, r, &err);
        assert!(r.top() >= a.bottom() - e, "error above description in {value}");
        content.push(r);
    }
    content.extend(&title);
    let side = mine.iter().filter(|(t, _)| t != name && t != about && t != tag && !matches!(models::state(value), State::Failed(ref f) if f == t));
    for (text, s) in side {
        assert!(painted(scene, *s, text), "unreadable status {text:?}: {s:?}");
        for b in &content { assert!(b.right() <= s.left() + e, "{value} text {b:?} reaches status {text:?} {s:?}"); }
    }
    (n, a)
}

/// 955 x 960, puis plus étroit, plus large et retour : même mise en page à 955.
pub fn check(cx: &mut VisualTestContext, view: &Entity<Settings>) {
    let sizes = [(955., 960.), (860., 960.), (760., 960.), (760., 600.), (1000., 960.), (1440., 960.), (955., 960.)];
    let mut clicks = 0;
    for long in [false, true] {
        LONG.set(long);
        let mut first: BTreeMap<&str, (Size<Pixels>, Size<Pixels>)> = BTreeMap::new();
        for (pass, &(width, height)) in sizes.iter().enumerate() {
            let choice = if pass % 2 == 0 { "parakeet-int8" } else { models::MISSING };
            cx.simulate_resize(gpui::size(px(width), px(height)));
            view.update_in(cx, |s, _, cx| {
                s.page = Page::Transcription;
                s.cfg.audio.transcription = choice.into();
                s.load_error = None;
                s.save_error = None;
                s.external = false;
                s.note.clear();
                cx.notify();
            });
            cx.run_until_parked();
            let scroll = cx.update(|_, cx| view.read(cx).page_scroll.clone());
            let (page, end) = (scroll.bounds(), scroll.max_offset().height);
            assert!(page.size.height >= px(3. * ROW_H), "no room for options: {page:?}");
            let options: Vec<_> = rows().into_iter().map(|(v, n, a)| (v, tr(n.0, n.1), tr(a.0, a.1))).collect();
            let summary = summary(choice, models::installed).1;
            let mut seen = BTreeMap::new();
            let mut offset = px(0.);
            loop {
                let (scene, texts, bounds) = shot(cx, view, offset);
                assert_eq!(bounds.len(), options.len(), "missing option rows");
                let mut previous: Option<Bounds<Pixels>> = None;
                for &(value, name, about) in &options {
                    let row = bounds[value];
                    assert!(row.left() >= page.left() && row.right() <= page.right() + px(0.5), "{value} wider than page: {row:?} vs {page:?}");
                    if let Some(p) = previous { assert!(row.top() >= p.bottom() - px(0.5), "options overlap: {value}"); }
                    previous = Some(row);
                    if row.top() < page.top() || row.bottom() > page.bottom() { continue; }
                    let (n, a) = check_row(&scene, &texts, row, (value, name, about));
                    if width == 955. {
                        let got = (n.size, a.size);
                        let want = *first.entry(value).or_insert(got);
                        let same = |p: Size<Pixels>, q: Size<Pixels>| f32::from(p.width - q.width).abs() <= 0.5 && f32::from(p.height - q.height).abs() <= 0.5;
                        assert!(same(got.0, want.0) && same(got.1, want.1), "{value} differs after resize: {got:?} vs {want:?}");
                    }
                    seen.insert(value, n.center());
                }
                for (text, b) in texts.iter().filter(|(t, _)| *t == summary) {
                    if b.top() >= page.top() && b.bottom() <= page.bottom() {
                        readable(&scene, *b, text);
                        assert!(bounds.values().all(|r| !overlap(*b, *r)), "engine status over an option: {b:?}");
                    }
                }
                if offset >= end { break; }
                offset = (offset + page.size.height / 2.).min(end);
            }
            assert_eq!(seen.len(), options.len(), "some options never fully visible at {width}x{height}");
            // Le titre reste cliquable : un lot installé est choisi, un lot absent non.
            if pass == 0 {
                for (value, want) in [(models::MISSING, choice), (models::INSTALLED, models::INSTALLED)] {
                    let (_, _, bounds) = shot(cx, view, px(0.));
                    let row = bounds[value];
                    let at = if row.top() >= page.top() && row.bottom() <= page.bottom() { px(0.) } else { end.min(row.top() - page.top()) };
                    let (scene, texts, bounds) = shot(cx, view, at);
                    let option = options.iter().find(|o| o.0 == value).unwrap();
                    let (n, _) = check_row(&scene, &texts, bounds[value], *option);
                    click(cx, n.center());
                    cx.update(|_, cx| assert_eq!(view.read(cx).cfg.audio.transcription, want, "click on {value} name"));
                    clicks += 1;
                }
            }
        }
    }
    LONG.set(false);
    assert_eq!(clicks, 4);
}
