//! Vraies sections « Surveillances » et « Surveillances personnalisées » : rangées de plusieurs
//! sources, règle expliquée localement, Pause, Reprendre, Supprimer, et vrai interrupteur « Pluie ».
//! Les anciennes sources dédiées (Unreal, imprimante, e-mail, Stripe) n'apparaissent jamais.
//! Surveillances simulées en mémoire. Ni configuration, ni dossier, ni MCP, ni réseau.
use super::{click, find, observe, painted, wrapped, Texts, theme::*, tr, i18n::{language, Language}, ui::{self, c, Kind}};
use gpui::{prelude::*, *};
use std::cell::{Cell, RefCell};

thread_local! {
    static LIST: RefCell<Vec<inbox::watch::Info>> = RefCell::new(Vec::new());
    static CALLS: RefCell<Vec<String>> = RefCell::new(Vec::new());
    /// Texte et interrupteur de la ligne « Pluie », relevés au préaffichage.
    static RAIN: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>> = Cell::new(None);
}

mod inbox {
    pub mod watch {
        use crate::tr;
        #[derive(Debug, Clone, PartialEq)]
        pub enum Command {
            Add { file: String, change: bool }, Track { source: Source, target: String },
            Pause(u64), Resume(u64), Remove(u64), List, Help,
        }
        #[derive(Debug, Clone, Copy, Default, PartialEq)]
        pub enum Source { #[default] File, Rain, Custom }
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub enum Status { Pending, Active, Unavailable }
        #[derive(Clone, PartialEq)]
        pub struct Info { pub id: u64, pub file: String, pub change: bool, pub paused: bool, pub source: Source, pub status: Status }
        impl Info {
            // Description fictive : la vue ne doit qu'afficher ce texte.
            pub fn description(&self) -> String {
                let f = &self.file;
                match self.source {
                    Source::File => format!("{f} · {}", if self.change { tr("modification", "change") } else { tr("arrivée", "arrival") }),
                    Source::Rain => crate::tr_fmt!("Pluie dans l’heure · {f}", "Rain in the next hour · {f}"),
                    Source::Custom => crate::tr_fmt!("Personnalisée · {f}", "Custom · {f}"),
                }
            }
            // Règle fictive : la vue l'affiche telle quelle, sans modèle.
            pub fn custom_summary(&self) -> String {
                let f = &self.file;
                crate::tr_fmt!("Règle locale : {f}, lecture seule, toutes les 60 s.", "Local rule: {f}, read-only, every 60 s.")
            }
        }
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
use inbox::watch::{Info, Source, Status};

#[derive(Clone, Default)]
pub struct Notifications { pub enabled: bool, pub rain: bool }
pub struct Cfg { pub notifications: Notifications }
pub struct Settings { note: String, cfg: Cfg, sources: bool }
include!("watches_view.rs");
impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.sources {
            div().size_full().child(rain(self, cx).on_children_prepainted(|b, _, _| RAIN.set(Some((b[0], b[1])))))
        } else {
            div().size_full().child(watches(cx))
        }
    }
}

/// Libellés des anciennes sources dédiées : plus aucun ne doit être rendu.
fn assert_no_legacy(texts: &Texts) {
    for gone in ["Unreal", "Stripe", tr("Imprimante", "printer"), tr("E-mail", "Email"), tr("Anciennes sources", "Older sources")] {
        assert!(!texts.iter().any(|(t, _)| t.contains(gone)), "legacy source shown: {gone}");
    }
}

/// Option lisible entre deux titres de réglage (`below` exclu si absent : fin de page).
fn option(scene: &[(f32, f32, char)], texts: &Texts, text: &str, width: f32, above: Bounds<Pixels>, below: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    let hits: Vec<_> = texts.iter().filter(|(t, b)| t == text && b.top() > above.bottom()
        && below.is_none_or(|n| b.bottom() <= n.top())).collect();
    assert_eq!(hits.len(), 1, "expected one {text:?} in its setting");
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

fn draft(cx: &mut VisualTestContext, view: &Entity<Settings>) -> Notifications {
    cx.update(|_, cx| view.read(cx).cfg.notifications.clone())
}

/// Clic sur l'interrupteur « Pluie » ; rend l'état du brouillon.
fn toggle_rain(cx: &mut VisualTestContext, view: &Entity<Settings>) -> bool {
    click(cx, RAIN.get().unwrap().1.center());
    let on = draft(cx, view).rain;
    observe(cx, view);
    on
}

/// Seul réglage de source : la pluie, figée sans notifications. Aucune ancienne source.
fn check_rain(cx: &mut VisualTestContext, view: &Entity<Settings>, width: f32) -> usize {
    view.update_in(cx, |v, _, _| {
        v.sources = true;
        v.cfg.notifications = Notifications { enabled: true, ..Default::default() };
    });
    let (scene, texts) = observe(cx, view);
    let title = find(&scene, &texts, tr("Pluie", "Rain"), width, None);
    let (text, control) = RAIN.get().unwrap();
    assert!(text.contains(&title.center()), "rain title outside its row");
    assert!(control.left() >= text.right() && control.right() <= px(width), "switch outside row: {control:?}");
    assert_no_legacy(&texts);
    assert!(toggle_rain(cx, view) && !toggle_rain(cx, view), "rain switch must follow clicks");
    // Notifications désactivées : interrupteur figé.
    view.update_in(cx, |v, _, _| v.cfg.notifications.enabled = false);
    observe(cx, view);
    assert!(!toggle_rain(cx, view), "rain switch must stay off without notifications");
    view.update_in(cx, |v, _, _| v.sources = false);
    3
}

pub fn check(test: &mut TestAppContext) -> usize {
    let cfg = Cfg { notifications: Notifications::default() };
    let (view, cx) = test.add_window_view(|_, _| Settings { note: String::new(), cfg, sources: false });
    let info = |id, file: &str, change, paused, source, status| Info { id, file: file.into(), change, paused, source, status };
    let line = |id, what: String, state: &str| crate::tr_fmt!("N° {} · {}", "No. {} · {}", id, what) + state;
    let (arrival, change) = (tr("arrivée", "arrival"), tr("modification", "change"));
    let (paused, first, unavailable) = (tr(" · en pause", " · paused"), tr(" · première vérification", " · first check"), tr(" · source indisponible", " · source unavailable"));
    let rain = crate::tr_fmt!("Pluie dans l’heure · {}", "Rain in the next hour · {}", "Lyon");
    let paris = crate::tr_fmt!("Pluie dans l’heure · {}", "Rain in the next hour · {}", "Paris");
    let (pause, resume, remove) = (tr("Pause", "Pause"), tr("Reprendre", "Resume"), tr("Supprimer", "Remove"));
    let custom = |f: &str| crate::tr_fmt!("Personnalisée · {}", "Custom · {}", f);
    let rule = |f: &str| crate::tr_fmt!("Règle locale : {}, lecture seule, toutes les 60 s.", "Local rule: {}, read-only, every 60 s.", f);
    let how = if matches!(language(), Language::En) { CUSTOM_EN } else { CUSTOM };
    // Bas de la rangée : texte ou boutons, selon le plus bas.
    let lowest = |a: Bounds<Pixels>, b: Bounds<Pixels>| if b.bottom() > a.bottom() { b } else { a };
    let mut clicks = 0;
    for width in [760., 480.] {
        cx.simulate_resize(size(px(width), px(900.)));
        clicks += check_rain(cx, &view, width);
        LIST.with(|l| *l.borrow_mut() = vec![
            info(1, "rapport.pdf", false, false, Source::File, Status::Active),
            info(2, "notes.txt", true, true, Source::File, Status::Unavailable),
            info(3, "Lyon", false, false, Source::Rain, Status::Pending),
            info(4, "Paris", false, false, Source::Rain, Status::Unavailable),
            info(5, "boutique", false, false, Source::Custom, Status::Active),
            info(6, "stock", false, true, Source::Custom, Status::Unavailable),
        ]);
        CALLS.with(|c| c.borrow_mut().clear());
        view.update_in(cx, |v, _, _| v.note.clear());
        let (scene, texts) = observe(cx, &view);
        find(&scene, &texts, tr("Surveillances", "Watches"), width, None);
        let one = find_line(&scene, &texts, &line(1, format!("rapport.pdf · {arrival}"), ""), width);
        // La pause prime sur l'état de la source.
        let two = find_line(&scene, &texts, &line(2, format!("notes.txt · {change}"), paused), width);
        let three = find_line(&scene, &texts, &line(3, rain.clone(), first), width);
        let four = find_line(&scene, &texts, &line(4, paris.clone(), unavailable), width);
        assert_no_legacy(&texts);
        find(&scene, &texts, pause, width, Some(four));
        assert!(one.bottom() <= two.top() && two.bottom() <= three.top() && three.bottom() <= four.top(), "watch order");
        find(&scene, &texts, resume, width, Some(two));
        find(&scene, &texts, remove, width, Some(two));
        // Personnalisées : section à part, sous les autres, avec la règle expliquée sous chaque ligne.
        let heading = find(&scene, &texts, tr("Surveillances personnalisées", "Custom watches"), width, None);
        assert!(four.bottom() <= heading.top(), "custom watches after the others");
        let intro = how.map(|t| find_line(&scene, &texts, t, width));
        assert!(heading.bottom() <= intro[0].top() && intro[0].bottom() <= intro[1].top(), "explanation under the heading");
        let five = find_line(&scene, &texts, &line(5, custom("boutique"), ""), width);
        let rule5 = find_line(&scene, &texts, &rule("boutique"), width);
        let six = find_line(&scene, &texts, &line(6, custom("stock"), paused), width);
        let rule6 = find_line(&scene, &texts, &rule("stock"), width);
        assert!(intro[1].bottom() <= five.top() && five.bottom() <= rule5.top() && rule5.bottom() <= six.top() && six.bottom() <= rule6.top(), "custom order: {intro:?} {five:?} {rule5:?} {six:?} {rule6:?}");
        assert!(!texts.iter().any(|(t, _)| t.starts_with(tr("Règle locale", "Local rule")) && *t != rule("boutique") && *t != rule("stock")), "rule shown for a non-custom watch");
        assert!(!texts.iter().any(|(t, _)| t == tr("Aucune surveillance personnalisée.", "No custom watches.")), "empty note with custom watches");

        // Pause d'une personnalisée, puis reprise de l'autre : seule sa rangée change.
        let pause5 = option(&scene, &texts, pause, width, intro[1], Some(six));
        let remove5 = option(&scene, &texts, remove, width, intro[1], Some(six));
        option(&scene, &texts, resume, width, lowest(rule5, remove5), None);
        click(cx, pause5.center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok pause 5");
        let (scene, texts) = observe(cx, &view);
        let five = find_line(&scene, &texts, &line(5, custom("boutique"), paused), width);
        let rule5 = find_line(&scene, &texts, &rule("boutique"), width);
        let six = find_line(&scene, &texts, &line(6, custom("stock"), paused), width);
        let intro = how.map(|t| find_line(&scene, &texts, t, width));
        assert!(intro[1].bottom() <= five.top(), "custom order after pause");
        let remove5 = option(&scene, &texts, remove, width, intro[1], Some(six));
        option(&scene, &texts, resume, width, intro[1], Some(six));
        let resume6 = option(&scene, &texts, resume, width, lowest(rule5, remove5), None);
        click(cx, resume6.center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok resume 6");
        let (scene, texts) = observe(cx, &view);
        find_line(&scene, &texts, &line(5, custom("boutique"), paused), width);
        find_line(&scene, &texts, &line(6, custom("stock"), unavailable), width);
        find_line(&scene, &texts, &rule("stock"), width);

        // Pause : la rangée 1 passe en pause et propose Reprendre.
        click(cx, find(&scene, &texts, pause, width, Some(one)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok pause 1");
        let (scene, texts) = observe(cx, &view);
        let one = find_line(&scene, &texts, &line(1, format!("rapport.pdf · {arrival}"), paused), width);
        find(&scene, &texts, resume, width, Some(one));

        click(cx, find(&scene, &texts, resume, width, Some(one)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok resume 1");
        let (scene, texts) = observe(cx, &view);
        let one = find_line(&scene, &texts, &line(1, format!("rapport.pdf · {arrival}"), ""), width);
        find(&scene, &texts, pause, width, Some(one));

        // Pause d'une autre source : son état laisse place à « en pause ».
        click(cx, find(&scene, &texts, pause, width, Some(three)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok pause 3");
        let (scene, texts) = observe(cx, &view);
        find_line(&scene, &texts, &line(3, rain.clone(), paused), width);

        // Supprimer n'agit que sur sa rangée.
        click(cx, find(&scene, &texts, remove, width, Some(one)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok remove 1");
        let (_, texts) = observe(cx, &view);
        assert!(!texts.iter().any(|(t, _)| t.starts_with(&line(1, String::new(), ""))), "removed watch still shown");
        for text in [line(2, format!("notes.txt · {change}"), paused), line(3, rain.clone(), paused), line(4, paris.clone(), unavailable)] {
            let (scene, texts) = observe(cx, &view);
            let row = find_line(&scene, &texts, &text, width);
            click(cx, find(&scene, &texts, remove, width, Some(row)).center());
            clicks += 1;
        }
        let (scene, texts) = observe(cx, &view);
        find(&scene, &texts, tr("Aucune surveillance.", "No watches."), width, None);
        // Supprimer une personnalisée laisse l'autre et sa règle.
        let intro = how.map(|t| find_line(&scene, &texts, t, width));
        let six = find_line(&scene, &texts, &line(6, custom("stock"), unavailable), width);
        click(cx, option(&scene, &texts, remove, width, intro[1], Some(six)).center());
        clicks += 1;
        assert_eq!(cx.update(|_, cx| view.read(cx).note.clone()), "ok remove 5");
        let (scene, texts) = observe(cx, &view);
        assert!(!texts.iter().any(|(t, _)| t.starts_with(&line(5, String::new(), "")) || *t == rule("boutique")), "removed custom watch still shown");
        find_line(&scene, &texts, &line(6, custom("stock"), unavailable), width);
        find_line(&scene, &texts, &rule("stock"), width);
        let intro = how.map(|t| find_line(&scene, &texts, t, width));
        click(cx, option(&scene, &texts, remove, width, intro[1], None).center());
        clicks += 1;
        let (scene, texts) = observe(cx, &view);
        find(&scene, &texts, tr("Aucune surveillance personnalisée.", "No custom watches."), width, None);
        assert!(!texts.iter().any(|(t, _)| t.starts_with(tr("Règle locale", "Local rule"))), "rule left without its watch");
        // L'explication reste, même sans surveillance personnalisée.
        for t in how { find_line(&scene, &texts, t, width); }
        assert_eq!(CALLS.with(|c| c.borrow().clone()), ["pause 5", "resume 6", "pause 1", "resume 1", "pause 3", "remove 1", "remove 2", "remove 3", "remove 4", "remove 5", "remove 6"]);
    }
    clicks
}
