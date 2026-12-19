//! Page Installation originale. Seules les données et les opérations externes
//! sont factices : aucun appel au disque, au réseau ou aux périphériques.
use std::{cell::Cell, collections::BTreeSet};
use super::{begin_frame, frame, painted, wrapped, Language};
include!("install_view.rs");

// Démarrage sans modèles, puis installation partielle avec opérations en cours.
thread_local! { static PARTIAL: Cell<bool> = Cell::new(false); }
const ENGINE: &str = "whisper-large-v3-turbo-q5";
const FAILED: &str = "whisper-large-v3-q5";
const LONG: &str = "whisper-medium";

pub(crate) mod catalog {
    use super::{tr, ENGINE, FAILED, LONG, PARTIAL};
    include!("packs.rs");

    pub fn state(id: &str) -> State {
        if !PARTIAL.get() { return State::Missing; }
        match id {
            ENGINE | "kokoro" => State::Installed,
            "parakeet" => State::Downloading(250_000_000, 1_000_000_000),
            FAILED => State::Failed(mismatch(&pack(id).unwrap().files[0])),
            LONG => State::Failed("ab".repeat(60)),
            _ => State::Missing,
        }
    }
    pub fn installed(id: &str) -> bool { state(id) == State::Installed }
    pub fn transcription_pack(_: &str) -> Result<&'static Pack, ()> {
        pack(ENGINE).filter(|p| installed(p.id)).ok_or(())
    }
    pub fn download(_: &str) { panic!("no real download") }
}

#[derive(Default)]
pub struct Audio { pub transcription: String }
#[derive(Default)]
pub struct Keys { pub agent: Vec<String> }
pub(crate) mod keys {
    pub enum Trigger { Key(u16), Button(u16) }
    pub fn parse_chord(_: &str) -> Option<Vec<Trigger>> { None }
}
pub(crate) mod stt {
    include!("load.rs");
    pub fn status(_: &str) -> Option<Load> { Some(Load::Slow) }
}
#[derive(Clone, Default)]
pub struct Voice { pub provider: String }
pub(crate) mod tts {
    use super::{Language, PARTIAL, Voice};
    pub fn local_choice(_: &Voice, _: Language) -> Option<(&'static str, String, Option<()>)> {
        PARTIAL.get().then(|| ("kokoro", "Kokoro".into(), None))
    }
}
#[derive(Default)]
pub struct Preview { speaker: Speaker }
#[derive(Default)]
struct Speaker { faults: Faults }
#[derive(Default)]
struct Faults;
impl Faults { fn failed(&self) -> bool { false } }
impl Speaker {
    fn preview_status(&self) -> Result<Option<()>, String> { Ok(None) }
    fn preview(&self, _: &Voice, _: &str) { panic!("no real voice") }
    fn stop_preview(&self) { panic!("no real voice") }
}

pub fn check(cx: &mut VisualTestContext, view: &Entity<Settings>) {
    for (width, height) in [(760., 360.), (1120., 780.)] {
        cx.simulate_resize(gpui::size(px(width), px(height)));
        cx.run_until_parked();
        for partial in [false, true] {
            PARTIAL.set(partial);
            let mut buttons = vec![
                tr("Ouvrir Touches", "Open Shortcuts"),
                tr("Vérifier dans Modèle", "Check in Model"),
                tr("Télécharger", "Download"),
            ];
            if partial {
                buttons.extend([tr("Choisir", "Choose"), tr("Tester", "Test"),
                    tr("Vérifier et réparer", "Verify and repair"), tr("Réessayer", "Retry")]);
            } else {
                buttons.extend([tr("Télécharger Kokoro", "Download Kokoro"),
                    tr("Tout installer : transcription et Kokoro", "Install all: transcription and Kokoro")]);
            }
            view.update_in(cx, |s, w, cx| {
                s.page = Page::Install;
                s.focus.focus(w);
                s.cfg.brain.provider = "chatgpt".into();
                let other = crate::claude::ModelInfo { id: "different-model".into(), label: "Other model 1.0".into() };
                brain::simulate(s, brain::Lookup::Done(vec![other]));
                s.load_error = partial.then(|| tr("Fichier incorrect à la ligne 12", "Invalid file on line 12").into());
                s.note = if partial { super::failure().1.into() } else { String::new() };
                s.page_scroll.set_offset(Point::default());
                cx.notify();
            });
            cx.run_until_parked();
            let scroll = cx.update(|_, cx| view.read(cx).page_scroll.clone());
            let page = scroll.bounds();
            assert!(page.size.height >= px(3. * ROW_H), "no room for installation: {page:?}");
            let mut seen = BTreeSet::new();
            // Demi-page pour observer chaque bloc entier au moins une fois.
            let mut offset = px(0.);
            let end = scroll.max_offset().height;
            loop {
                begin_frame();
                Window::test_text(true);
                view.update_in(cx, |_, _, cx| {
                    scroll.set_offset(point(px(0.), -offset));
                    cx.notify();
                });
                cx.run_until_parked();
                let scene = frame();
                for (text, b) in Window::test_text(false) {
                    if b.left() < page.left() || b.top() < page.top() || b.bottom() > page.bottom() { continue; }
                    assert!(b.right() <= page.right(), "overflow {text:?}: {b:?} vs {page:?}");
                    if buttons.contains(&text.as_str()) {
                        assert!(painted(&scene, b, &text), "button {text:?}: {b:?}");
                    } else {
                        wrapped(&scene, b, &text);
                    }
                    seen.insert(text);
                }
                if offset == end { break; }
                offset = (offset + page.size.height / 2.).min(end);
            }
            for p in models::PACKS {
                for label in [tr(p.name, p.name_en), tr(p.about, p.about_en)] {
                    assert!(seen.contains(label), "missing pack text {label:?}");
                }
            }
            for label in &buttons {
                assert!(seen.contains(*label), "missing installation button {label:?}");
            }
            for step in ["Transcription", tr("Voix", "Voice"), tr("Modèle de langage", "Language model"),
                         tr("Touche de parole", "Talk key")] {
                assert!(seen.contains(step), "missing step {step:?}");
            }
            assert!(seen.contains(models::hardware(ENGINE)), "missing target hardware");
            assert!(seen.contains(brain::proof_text(Proof::Absent).1));
            if partial {
                let (_, engine) = super::transcription::description(models::pack(ENGINE).unwrap(), Some(stt::Load::Slow));
                assert!(seen.contains(&engine));
                for label in [tr("Installé", "Installed"), tr("Téléchargement", "Downloading"),
                    tr("25 % · 250 Mo sur 1,0 Go", "25% · 250 MB of 1.0 GB")] {
                    assert!(seen.contains(label), "missing progress {label:?}");
                }
                for id in [FAILED, LONG] {
                    let State::Failed(reason) = models::state(id) else { unreachable!() };
                    assert!(seen.contains(&reason), "missing error for {id}");
                }
            }
        }
    }
}
