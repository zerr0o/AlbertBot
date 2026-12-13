//! Vraie fiche « Méthodes » de la page Skills. Fiche simulée : aucun dossier lu.
use super::{begin_frame, frame, painted, theme::*, tr, ui::{self, c}, wrapped};
use gpui::{prelude::*, *};

mod skills {
    pub struct Skill { pub name: String, pub description: String, pub path: std::path::PathBuf }
}
use skills::Skill;
include!("method_view.rs");

struct Card(Skill, f32);
impl Render for Card {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = method_name(&self.0).expect("method");
        div().w(px(self.1)).child(method_card(&self.0, name))
    }
}

/// Bloc unique, entier dans la fiche.
fn find(texts: &[(String, Bounds<Pixels>)], text: &str, width: f32) -> Bounds<Pixels> {
    let hits: Vec<_> = texts.iter().filter(|(t, _)| t == text).collect();
    assert_eq!(hits.len(), 1, "expected one {text:?}");
    let b = hits[0].1;
    assert!(b.left() >= px(0.) && b.right() <= px(width) && b.size.width > px(0.), "overflow {text:?}: {b:?} in {width}");
    b
}

pub fn check(test: &mut TestAppContext) -> usize {
    let description = tr(
        "Lire le diff, noter chaque risque par fichier, proposer un correctif minimal, relancer les tests concernés puis résumer en trois points.",
        "Read the diff, note each risk per file, propose a minimal fix, rerun the affected tests, then summarize in three points.",
    );
    let skill = Skill { name: "method-revue-code".into(), description: description.into(), path: Default::default() };
    let (view, cx) = test.add_window_view(|_, _| Card(skill, 760.));
    let example = crate::tr_fmt!(
        "Par la voix : « Applique la méthode {} au projet Atlas »",
        "By voice: \"Apply method {} to project Atlas\"", "revue code");
    let mut checks = 0;
    for width in [760., 480.] {
        cx.simulate_resize(size(px(width), px(400.)));
        begin_frame();
        Window::test_text(true);
        view.update_in(cx, |v, _, cx| { v.1 = width; cx.notify(); });
        cx.run_until_parked();
        let scene = frame();
        let texts = Window::test_text(false);
        let name = find(&texts, "revue code", width);
        let id = find(&texts, "method-revue-code", width);
        let about = find(&texts, description, width);
        let voice = find(&texts, &example, width);
        // Nom court et identifiant sur une ligne, puis description et exemple entiers.
        assert!(painted(&scene, name, "revue code") && painted(&scene, id, "method-revue-code"), "unreadable header at {width}");
        assert!(name.right() <= id.left() && name.bottom() <= about.top() && id.bottom() <= about.top(), "header order at {width}");
        assert!(about.bottom() <= voice.top(), "description overlaps example at {width}");
        wrapped(&scene, about, description);
        wrapped(&scene, voice, &example);
        if width == 480. { assert!(about.size.height > px(19.), "description not wrapped at 480"); }
        checks += 1;
    }
    checks
}
