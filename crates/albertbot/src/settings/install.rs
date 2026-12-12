//! Page « Installation » : guide de démarrage et téléchargement des modèles.
use super::ui::{self, c, Kind};
use super::{go, Page, Settings};
use crate::config::Config;
use crate::models::{self, State};
use crate::theme::*;
use gpui::{prelude::*, *};

/// Taille lisible : Mo en dessous d'un Go, Go avec une décimale au-delà.
pub fn size(bytes: u64) -> String {
    if bytes < 1_000_000_000 {
        format!("{} Mo", (bytes + 500_000) / 1_000_000)
    } else {
        format!("{:.1} Go", bytes as f64 / 1e9).replace('.', ",")
    }
}

pub fn percent(done: u64, total: u64) -> u64 {
    if total == 0 { 0 } else { (done * 100 / total).min(100) }
}

/// État des quatre étapes : transcription, voix, modèle de langage, touches.
pub fn steps(cfg: &Config, transcription: bool, voice: bool) -> [bool; 4] {
    let brain = cfg.providers.get(&cfg.brain.provider).is_some_and(|p| !p.model.trim().is_empty());
    [transcription, voice, brain, !cfg.keys.agent.is_empty()]
}

const KOKORO_FIRST: [&str; 2] = ["parakeet-int8", "kokoro"];

fn step(cx: &mut Context<Settings>, n: usize, title: &'static str, done: bool, action: (&'static str, Option<Page>)) -> Div {
    let (label, page) = action;
    div()
        .h(px(ROW_H))
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().w(px(14.)).text_size(px(TEXT_META)).text_color(c(FAINT)).child(n.to_string()))
        .child(ui::dot(if done { GREEN } else { FAINT }))
        .child(div().flex_1().text_color(c(if done { MUTED } else { TEXT })).child(title))
        // Les téléchargements faits n'ont plus de bouton ; les pages restent accessibles.
        .when(!done || page.is_some(), |d| {
            d.child(ui::button(("step", n), label, Kind::Secondary).h(px(28.)).px(px(10.)).text_size(px(TEXT_META)).on_click(
                cx.listener(move |this, _, _, cx| {
                    match page {
                        Some(p) => go(this, p),
                        None => models::download(KOKORO_FIRST[n - 1]),
                    }
                    cx.notify();
                }),
            ))
        })
}

/// Mention d'un lot : la transcription conseillée tant qu'aucune n'est installée,
/// ou si seule l'ancienne version complète de Parakeet est là. Whisper installé
/// suffit : rien n'est alors réclamé.
fn badge(p: &models::Pack, installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    if !p.required || installed(p.id) {
        return None;
    }
    let any = models::PACKS.iter().any(|q| q.transcription && installed(q.id));
    if !any {
        Some("Indispensable")
    } else if installed("parakeet") && !models::AUTO_ORDER.iter().any(|id| id.starts_with("whisper-") && installed(id)) {
        Some("Recommandé · 1,7 Go de mémoire en moins")
    } else {
        None
    }
}

fn pack_row(cx: &mut Context<Settings>, p: &'static models::Pack) -> Div {
    let state = models::state(p.id);
    let id = SharedString::from(format!("pk-{}", p.id));
    let download = |label: &'static str| {
        ui::button(id.clone(), label, Kind::Secondary).on_click(cx.listener(move |_, _, _, cx| {
            models::download(p.id);
            cx.notify();
        }))
    };
    let side = match &state {
        State::Missing => div().child(download("Télécharger")),
        State::Installed => div().child(ui::status(GREEN, "Installé")),
        State::Downloading(..) => div().child(ui::status(BLUE, "Téléchargement")),
        State::Failed(_) => div().child(download("Réessayer")),
    };
    let detail = match state {
        State::Downloading(done, total) => {
            let pc = percent(done, total);
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .h(px(3.))
                            .rounded_full()
                            .bg(c(LINE))
                            .child(div().h_full().w(relative(pc as f32 / 100.)).rounded_full().bg(c(ACCENT))),
                    )
                    .child(ui::help(format!("{pc} % · {} sur {}", size(done), size(total)))),
            )
        }
        State::Failed(e) => Some(div().text_size(px(TEXT_META)).text_color(c(RED)).child(e)),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .py(px(14.))
        .border_t_1()
        .border_color(c(LINE))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(24.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(ui::label(p.name))
                                .child(ui::mono(size(p.size())).text_color(c(FAINT)))
                                .when_some(badge(p, models::installed), |d, word| {
                                    d.child(div().text_size(px(TEXT_META)).text_color(c(AMBER)).child(word))
                                }),
                        )
                        .child(ui::help(p.about)),
                )
                .child(div().flex_none().child(side)),
        )
        .children(detail)
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let voice = models::PACKS.iter().any(|p| !p.transcription && models::installed(p.id));
    let done = steps(&s.cfg, models::transcription_installed(), voice);
    let missing = !done[0] || !models::installed("kokoro");
    div()
        .child(ui::page_title("Installation", "Démarrage · transcription · voix"))
        .child(
            ui::section("Bien démarrer", None)
                .gap(px(2.))
                .child(step(cx, 1, "Installer la transcription", done[0], ("Télécharger", None)))
                .child(step(cx, 2, "Installer une voix", done[1], ("Télécharger Kokoro", None)))
                .child(step(cx, 3, "Choisir un modèle de langage", done[2], ("Ouvrir Modèle", Some(Page::Model))))
                .child(step(cx, 4, "Choisir les touches", done[3], ("Ouvrir Touches", Some(Page::Keys)))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .py(px(18.))
                .border_t_1()
                .border_color(c(LINE))
                .child(div().flex_1().child(ui::label("Modèles")))
                .when(missing, |d| {
                    d.child(ui::button("all", "Tout installer : transcription et Kokoro", Kind::Primary).on_click(cx.listener(
                        |_, _, _, cx| {
                            if !models::transcription_installed() {
                                models::download(KOKORO_FIRST[0]);
                            }
                            models::download(KOKORO_FIRST[1]);
                            cx.notify();
                        },
                    )))
                }),
        )
        .children(models::PACKS.iter().map(|p| pack_row(cx, p)))
        .child(div().pt(px(18.)).border_t_1().border_color(c(LINE)).child(ui::help(
            "Les modèles sont téléchargés depuis Hugging Face et rangés dans le dossier models, à côté d'AlbertBot. Un téléchargement interrompu reprend où il s'était arrêté. Le moteur de transcription se choisit page Transcription.",
        )))
}

#[cfg(test)]
mod tests {
    use super::{badge, percent, size, steps};
    use crate::config::{Config, Provider};
    use crate::models::pack;

    #[test]
    fn transcription_badge_follows_what_is_installed() {
        let int8 = pack("parakeet-int8").unwrap();
        assert_eq!(badge(int8, |_: &str| false), Some("Indispensable"));
        assert!(badge(int8, |id: &str| id == "parakeet").is_some_and(|w| w.starts_with("Recommandé")));
        assert_eq!(badge(int8, |id: &str| id == "whisper-large-v3"), None);
        assert_eq!(badge(int8, |id| matches!(id, "whisper-medium" | "parakeet")), None);
        assert_eq!(badge(int8, |_: &str| true), None);
        assert_eq!(badge(pack("whisper-large-v3").unwrap(), |_: &str| false), None);
        // Une variante Q5 installée suffit aussi.
        assert_eq!(badge(int8, |id| matches!(id, "whisper-large-v3-turbo-q5" | "parakeet")), None);
        assert_eq!(badge(int8, |id: &str| id == "whisper-large-v3-q5"), None);
        assert_eq!(badge(pack("whisper-large-v3-q5").unwrap(), |_: &str| false), None);
    }

    #[test]
    fn q5_variants_are_listed_for_installation() {
        let ids: Vec<&str> = crate::models::PACKS.iter().filter(|p| p.transcription).map(|p| p.id).collect();
        assert!(ids.contains(&"whisper-large-v3-q5") && ids.contains(&"whisper-large-v3-turbo-q5"));
        assert_eq!(size(pack("whisper-large-v3-q5").unwrap().size()), "1,1 Go");
        assert_eq!(size(pack("whisper-large-v3-turbo-q5").unwrap().size()), "574 Mo");
    }

    #[test]
    fn readable_size() {
        assert_eq!(size(63_221_984), "63 Mo");
        assert_eq!(size(999_400_000), "999 Mo");
        assert_eq!(size(2_552_487_649), "2,6 Go");
    }

    #[test]
    fn percent_is_bounded() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(50, 200), 25);
        assert_eq!(percent(300, 200), 100);
    }

    #[test]
    fn four_steps() {
        let mut cfg = Config::default();
        cfg.brain.provider = "p".into();
        cfg.keys.agent.clear();
        assert_eq!(steps(&cfg, false, false), [false; 4]);
        cfg.providers.insert("p".into(), Provider { model: " ".into(), ..Provider::default() });
        assert!(!steps(&cfg, true, false)[2]);
        cfg.providers.get_mut("p").unwrap().model = "gpt".into();
        cfg.keys.agent = vec!["F13".into()];
        assert_eq!(steps(&cfg, true, true), [true; 4]);
    }
}
