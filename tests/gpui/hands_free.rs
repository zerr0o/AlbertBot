//! Vraie option « Mains libres » de la page Touches (mot « Albert » seul puis une demande), sur un brouillon factice.
//! Ni configuration, ni micro, ni reconnaissance : seuls l'interrupteur et la liste des expressions de fin du brouillon changent.
use super::{begin_frame, frame, painted, theme::*, tr, ui, Language};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use std::cell::Cell;

thread_local! {
    /// Texte et contrôle de la ligne, relevés au préaffichage.
    static ROW: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>> = Cell::new(None);
    /// Aide et champ de la section « Expressions de fin ».
    static PHRASES: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>> = Cell::new(None);
}

pub struct Audio { pub hands_free: bool }
pub struct Cfg { pub language: Language, pub audio: Audio }
pub struct Settings { cfg: Cfg }
include!("keys_view.rs");
impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(hands_free(self, cx).on_children_prepainted(|b, _, _| ROW.set(Some((b[0], b[1])))))
    }
}

/// Vraie section « Expressions de fin » ; le brouillon suit le champ par le vrai InputEvent.
struct Phrases { field: Entity<InputState>, list: Vec<String> }
impl Render for Phrases {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(end_phrases(&self.field).on_children_prepainted(|b, _, _| PHRASES.set(Some((b[1], b[2])))))
    }
}

/// Aide lisible, champ dans la fenêtre, séparateurs « ; » et lignes, virgule conservée.
fn check_phrases(test: &mut TestAppContext) -> usize {
    let (view, cx) = test.add_window_view(|window, cx| {
        let field = cx.new(|cx| InputState::new(window, cx).auto_grow(2, 6));
        cx.subscribe(&field, |this: &mut Phrases, field, ev: &InputEvent, cx| {
            if let InputEvent::Change = ev { this.list = phrases(&field.read(cx).value()); }
        }).detach();
        Phrases { field, list: Vec::new() }
    });
    let mut edits = 0;
    for width in [760., 520.] {
        cx.simulate_resize(size(px(width), px(600.)));
        let cases: [(&str, &[&str]); 4] = [
            ("OK\nMerci\nStop\nOK, merci", &["OK", "Merci", "Stop", "OK, merci"]),
            ("OK; Merci\nStop ;ok", &["OK", "Merci", "Stop"]),
            ("OK, merci, Stop", &["OK, merci, Stop"]),
            ("", &[]),
        ];
        for (text, expected) in cases {
            view.update_in(cx, |v, window, cx| v.field.update(cx, |s, cx| s.set_value(text, window, cx)));
            cx.run_until_parked();
            assert!(cx.update(|_, cx| view.read(cx).list == expected), "wrong end phrases for {text:?}");
            begin_frame();
            Window::test_text(true);
            view.update_in(cx, |_, _, cx| cx.notify());
            cx.run_until_parked();
            let scene = frame();
            let texts = Window::test_text(false);
            let (help, field) = PHRASES.get().unwrap();
            assert!(field.left() >= px(0.) && field.right() <= px(width) && field.size.height >= px(CONTROL_H), "field outside window: {field:?}");
            let about = tr("Une par ligne ou séparées par « ; »", "One per line or separated by “;”");
            let hits: Vec<_> = texts.iter().filter(|(t, b)| t.contains(about) && help.contains(&b.center())).collect();
            assert_eq!(hits.len(), 1, "expected one end phrase help");
            readable(&scene, hits[0].1, &hits[0].0, px(width));
            for word in [tr("Dite seule", "Said alone"), tr("« OK, merci »", "“OK, merci”"), tr("Liste vide", "Empty list"), tr("Appliquer", "Apply")] {
                assert!(hits[0].0.contains(word), "help lacks {word:?}");
            }
            if !text.is_empty() { readable(&scene, field, text, px(width)); }
            edits += 1;
        }
    }
    edits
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

/// Aide sur plusieurs lignes : tous les signes, dans l'ordre, sans débordement.
fn readable(scene: &[(f32, f32, char)], b: Bounds<Pixels>, text: &str, right: Pixels) {
    assert!(b.size.width > px(0.) && b.left() >= px(0.) && b.right() <= right, "overflow {text:?}: {b:?}");
    let mut glyphs: Vec<_> = scene.iter().filter(|(x, y, c)| !c.is_whitespace() && b.contains(&point(px(*x), px(*y)))).collect();
    glyphs.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
    assert!(glyphs.iter().map(|g| g.2).eq(text.chars().filter(|c| !c.is_whitespace())), "clipped help {text:?}: {b:?}");
}

/// Clic au centre du contrôle préaffiché ; rend l'état du brouillon.
fn click(cx: &mut VisualTestContext, view: &Entity<Settings>) -> bool {
    let at = ROW.get().unwrap().1.center();
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let on = cx.update(|_, cx| view.read(cx).cfg.audio.hands_free);
    observe(cx, view);
    on
}

pub fn check(test: &mut TestAppContext) -> usize {
    let cfg = Cfg { language: Language::Fr, audio: Audio { hands_free: false } };
    let (view, cx) = test.add_window_view(|_, _| Settings { cfg });
    let title = tr("Mains libres (français)", "Hands-free (French only)");
    let mut clicks = 0;
    for width in [760., 520.] {
        cx.simulate_resize(size(px(width), px(600.)));
        for lang in [Language::Fr, Language::En] {
            view.update_in(cx, |v, _, _| { v.cfg.language = lang; v.cfg.audio.hands_free = false; });
            let (scene, texts) = observe(cx, &view);
            let (text, control) = ROW.get().unwrap();
            assert!(control.left() >= text.right() && control.right() <= px(width), "switch outside row: {control:?}");
            let hits: Vec<_> = texts.iter().filter(|(t, _)| t == title).collect();
            assert!(hits.len() == 1 && painted(&scene, hits[0].1, title), "unreadable title");
            let help: Vec<_> = texts.iter().filter(|(t, b)| t != title && text.contains(&b.center())).collect();
            assert_eq!(help.len(), 1, "expected one help text");
            let (about, b) = help[0];
            readable(&scene, *b, about, control.left());
            if lang == Language::Fr {
                for word in ["« Albert »", tr("bip d'appui", "press beep"), tr("Sons d'appui", "Press sounds"), tr("une seule demande", "one request"),
                    tr("0,5 s de silence", "0.5 s of silence"), tr("sous 5 s", "within 5 s"), tr("veille", "standby"), tr("Touche de parole", "Talk key"),
                    "« Annule »", tr("droits de l'agent", "agent's rights"), tr("Toute voix audible", "Any audible voice"),
                    tr("Reconnaissance locale", "Local recognition"), tr("Activé par défaut", "On by default"),
                    tr("Échap annule sans couper la veille", "Esc cancels without turning off standby"),
                    "« Suspends l’écoute »", tr("Appliquer", "Apply"), tr("touche", "key")] {
                    assert!(about.contains(word), "help lacks {word:?}");
                }
                // Bip de fin, réponse directe après toute réponse jouée (même affirmation), retour au mot après silence,
                // protections : pas après erreur, interruption ou notification ; confirmations sensibles à la touche.
                for word in [tr("bip de fin", "end beep"), tr("Après chaque réponse vocale jouée", "After each spoken reply played"),
                    tr("action réussie sans annonce", "successful silent action"),
                    tr("sans redire « Albert »", "without saying « Albert » again"), tr("« oui » ou « non »", "« oui » or « non »"),
                    tr("veille, « Albert » requis", "standby, « Albert » needed"), tr("attendez le bandeau", "wait for the banner"),
                    tr("erreur, interruption ou notification", "error, interruption or notification"),
                    tr("Confirmations sensibles : touche seulement", "Sensitive confirmations: key only")] {
                    assert!(about.contains(word), "help lacks {word:?}");
                }
                // Ancien aperçu retiré : ni « Corrige », ni délai de 2 s, ni « Albert, … », ni « relance » au sens de redémarrage,
                // ni question finale obligatoire.
                for old in ["Corrige", "2 s", "« Albert, … »", tr("Appliquer ou relance", "Confirmations: key only"),
                    tr("question", "question"), tr("relance", "follow-up")] {
                    assert!(!about.contains(old), "help keeps obsolete {old:?}");
                }
                // Français : activer puis désactiver le brouillon.
                assert!(click(cx, &view) && !click(cx, &view), "French switch must follow clicks");
            } else {
                assert!(about.contains(tr("anglais", "English")), "help lacks the English limit");
                // Anglais : jamais activer, toujours pouvoir désactiver.
                assert!(!click(cx, &view), "English switch must stay off");
                view.update_in(cx, |v, _, _| v.cfg.audio.hands_free = true);
                observe(cx, &view);
                assert!(!click(cx, &view) && !click(cx, &view), "English switch must only turn off");
            }
            clicks += 3 - (lang == Language::Fr) as usize;
        }
    }
    clicks + check_phrases(test)
}
