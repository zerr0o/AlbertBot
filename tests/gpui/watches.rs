//! Vraies sections « Surveillances » et « Surveillances personnalisées » : rangées de plusieurs
//! sources, règle expliquée localement, Pause, Reprendre, Supprimer, et vrais réglages des sources
//! (météo, anciennes sources visibles seulement si configurées, choix d'un serveur MCP du brouillon).
//! Surveillances et serveurs simulés en mémoire. Ni configuration, ni dossier, ni MCP, ni réseau.
use super::{begin_frame, frame, painted, wrapped, theme::*, tr, i18n::{language, Language}, ui::{self, c, Kind}};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::BTreeMap};

thread_local! {
    static LIST: RefCell<Vec<inbox::watch::Info>> = RefCell::new(Vec::new());
    static CALLS: RefCell<Vec<String>> = RefCell::new(Vec::new());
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
        pub enum Source { #[default] File, Rain, Unreal, Printer, Mail, Stripe, Custom }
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
                    Source::Mail => crate::tr_fmt!("E-mail de {f}", "Email from {f}"),
                    Source::Custom => crate::tr_fmt!("Personnalisée · {f}", "Custom · {f}"),
                    other => format!("{other:?} · {f}"),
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
pub struct Notifications { pub enabled: bool, pub rain: bool, pub unreal: bool, pub printer_mcp: String, pub mail_mcp: String, pub stripe_mcp: String }
pub struct McpServer { pub enabled: bool }
pub struct Cfg { pub notifications: Notifications, pub mcp: BTreeMap<String, McpServer> }
/// `applied` simule les réglages appliqués : une ancienne source y reste visible pour être coupée.
pub struct Settings { note: String, cfg: Cfg, applied: Notifications, sources: bool }
include!("watches_view.rs");
impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.sources { let kept = legacy(&self.applied, &self.cfg.notifications); div().size_full().child(sources(self, cx, kept)) } else { div().size_full().child(watches(cx)) }
    }
}

type Texts = Vec<(String, Bounds<Pixels>)>;
fn observe(cx: &mut VisualTestContext, view: &Entity<Settings>) -> (Vec<(f32, f32, char)>, Texts) {
    // Terminer les rendus du clic ou du redimensionnement précédent avant la mesure.
    cx.run_until_parked();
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

fn click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
}

fn draft(cx: &mut VisualTestContext, view: &Entity<Settings>) -> Notifications {
    cx.update(|_, cx| view.read(cx).cfg.notifications.clone())
}

/// Réglages par source : météo toujours, anciennes sources seulement si configurées (appliquées
/// ou dans le brouillon), seuls les serveurs activés du brouillon, plus une sélection devenue invalide.
fn check_sources(cx: &mut VisualTestContext, view: &Entity<Settings>, width: f32) -> usize {
    let (unreal, printer_t, mail_t) = (tr("Compilations Unreal", "Unreal builds"), tr("Imprimante 3D", "3D printer"), tr("E-mails", "Email"));
    let older = tr("Anciennes sources", "Older sources");
    // Rien de configuré : la météo seule, aucune ancienne source proposée.
    view.update_in(cx, |v, _, _| {
        v.sources = true;
        v.cfg.mcp = [("bambu", true)].iter().map(|&(n, enabled)| (n.to_string(), McpServer { enabled })).collect();
        v.applied = Notifications::default();
        v.cfg.notifications = Notifications { enabled: true, ..Default::default() };
    });
    let (scene, texts) = observe(cx, view);
    find(&scene, &texts, tr("Pluie", "Rain"), width, None);
    for gone in [unreal, printer_t, mail_t, "Stripe", "bambu"] {
        assert!(!texts.iter().any(|(t, _)| t == gone), "unconfigured source shown: {gone}");
    }
    assert!(!texts.iter().any(|(t, _)| t.starts_with(older)), "older sources note without older sources");

    let servers = [("bambu", true), ("gmail", true), ("ancien", false)];
    view.update_in(cx, |v, _, _| {
        v.cfg.mcp = servers.iter().map(|&(n, enabled)| (n.to_string(), McpServer { enabled })).collect();
        // Imprimante et Stripe appliqués, e-mail seulement dans le brouillon.
        v.applied = Notifications { enabled: true, unreal: true, printer_mcp: "bambu".into(), stripe_mcp: "gmail".into(), ..Default::default() };
        v.cfg.notifications = Notifications { enabled: true, mail_mcp: "fantome".into(), ..Default::default() };
    });
    let off = tr("Désactivé", "Off");
    let stale = crate::tr_fmt!("fantome · indisponible", "fantome · unavailable");
    let (scene, texts) = observe(cx, view);
    let rain = find(&scene, &texts, tr("Pluie", "Rain"), width, None);
    let note = texts.iter().filter(|(t, _)| t.starts_with(older)).map(|(_, b)| *b).collect::<Vec<_>>();
    assert_eq!(note.len(), 1, "older sources note");
    let unreal_b = find(&scene, &texts, unreal, width, None);
    let printer = find(&scene, &texts, printer_t, width, None);
    let mail = find(&scene, &texts, mail_t, width, None);
    let stripe = find(&scene, &texts, "Stripe", width, None);
    assert!(rain.bottom() <= note[0].top() && note[0].bottom() <= unreal_b.top(), "weather first, then the note");
    assert!(unreal_b.bottom() <= printer.top() && printer.bottom() <= mail.top() && mail.bottom() <= stripe.top(), "source order");
    assert!(!texts.iter().any(|(t, _)| t.contains("ancien") && !t.starts_with(older)), "disabled server shown");
    assert!(!texts.iter().any(|(t, _)| t.contains("fantome") && *t != stale), "stale name outside its setting");
    option(&scene, &texts, &stale, width, mail, Some(stripe));
    for (above, below) in [(printer, Some(mail)), (mail, Some(stripe)), (stripe, None)] {
        option(&scene, &texts, off, width, above, below);
        option(&scene, &texts, "bambu", width, above, below);
        option(&scene, &texts, "gmail", width, above, below);
    }

    // Choisir un serveur ne modifie que le brouillon de ce réglage.
    click(cx, option(&scene, &texts, "bambu", width, printer, Some(mail)).center());
    let n = draft(cx, view);
    assert_eq!((n.printer_mcp.as_str(), n.mail_mcp.as_str(), n.stripe_mcp.as_str()), ("bambu", "fantome", ""));
    // « Désactivé » efface la sélection invalide ; l'e-mail, absent des réglages appliqués, disparaît.
    let (scene, texts) = observe(cx, view);
    click(cx, option(&scene, &texts, off, width, mail, Some(stripe)).center());
    assert_eq!(draft(cx, view).mail_mcp, "");
    let (scene, texts) = observe(cx, view);
    assert!(!texts.iter().any(|(t, _)| t.contains("fantome")), "cleared stale server still shown");
    assert!(!texts.iter().any(|(t, _)| t == mail_t), "turned-off draft-only source still shown");
    // Stripe appliqué : désactivé dans le brouillon, il reste visible jusqu'à « Appliquer ».
    let stripe = find(&scene, &texts, "Stripe", width, None);
    click(cx, option(&scene, &texts, off, width, stripe, None).center());
    assert_eq!(draft(cx, view).stripe_mcp, "");
    let (scene, texts) = observe(cx, view);
    let stripe = find(&scene, &texts, "Stripe", width, None);
    // Notifications désactivées : choix figés.
    view.update_in(cx, |v, _, _| v.cfg.notifications.enabled = false);
    let (scene, texts) = observe(cx, view);
    click(cx, option(&scene, &texts, "gmail", width, stripe, None).center());
    assert_eq!(draft(cx, view).stripe_mcp, "");
    view.update_in(cx, |v, _, _| v.sources = false);
    4
}

pub fn check(test: &mut TestAppContext) -> usize {
    let cfg = Cfg { notifications: Notifications::default(), mcp: BTreeMap::new() };
    let (view, cx) = test.add_window_view(|_, _| Settings { note: String::new(), cfg, applied: Notifications::default(), sources: false });
    let info = |id, file: &str, change, paused, source, status| Info { id, file: file.into(), change, paused, source, status };
    let line = |id, what: String, state: &str| crate::tr_fmt!("N° {} · {}", "No. {} · {}", id, what) + state;
    let (arrival, change) = (tr("arrivée", "arrival"), tr("modification", "change"));
    let (paused, first, unavailable) = (tr(" · en pause", " · paused"), tr(" · première vérification", " · first check"), tr(" · source indisponible", " · source unavailable"));
    let rain = crate::tr_fmt!("Pluie dans l’heure · {}", "Rain in the next hour · {}", "Lyon");
    let mail = crate::tr_fmt!("E-mail de {}", "Email from {}", "Pierre");
    let (pause, resume, remove) = (tr("Pause", "Pause"), tr("Reprendre", "Resume"), tr("Supprimer", "Remove"));
    let custom = |f: &str| crate::tr_fmt!("Personnalisée · {}", "Custom · {}", f);
    let rule = |f: &str| crate::tr_fmt!("Règle locale : {}, lecture seule, toutes les 60 s.", "Local rule: {}, read-only, every 60 s.", f);
    let how = if matches!(language(), Language::En) { CUSTOM_EN } else { CUSTOM };
    // Bas de la rangée : texte ou boutons, selon le plus bas.
    let lowest = |a: Bounds<Pixels>, b: Bounds<Pixels>| if b.bottom() > a.bottom() { b } else { a };
    let mut clicks = 0;
    for width in [760., 480.] {
        cx.simulate_resize(size(px(width), px(900.)));
        clicks += check_sources(cx, &view, width);
        LIST.with(|l| *l.borrow_mut() = vec![
            info(1, "rapport.pdf", false, false, Source::File, Status::Active),
            info(2, "notes.txt", true, true, Source::File, Status::Unavailable),
            info(3, "Lyon", false, false, Source::Rain, Status::Pending),
            info(4, "Pierre", false, false, Source::Mail, Status::Unavailable),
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
        let four = find_line(&scene, &texts, &line(4, mail.clone(), unavailable), width);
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
        for text in [line(2, format!("notes.txt · {change}"), paused), line(3, rain.clone(), paused), line(4, mail.clone(), unavailable)] {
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
