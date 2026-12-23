//! Page « Transcription » : choix du moteur qui transforme la voix en texte.
//! Le réglage `audio.transcription` est appliqué à chaud par « Appliquer ».
//! Rien n'est téléchargé sans un clic sur « Télécharger ».
use super::install::{percent, size};
use super::ui::{self, c, Kind};
use super::Settings;
use crate::i18n::tr;
use crate::models::{self, State, AUTO, transcriptions, hardware};
use crate::stt::Load;
use crate::theme::*;
use gpui::{prelude::*, *};

/// Une option peut être choisie : `auto`, un lot installé, ou le choix
/// actuel (même absent, il reste affiché comme choisi).
fn selectable(value: &str, current: &str, installed: impl Fn(&str) -> bool) -> bool {
    value == AUTO || value == current || installed(value)
}

/// Distinguer les fichiers présents du chargement réel, et la cible du matériel observé.
pub(super) fn description(pack: &models::Pack, load: Option<Load>) -> (u32, String) {
    let name = transcriptions().iter().find(|t| t.0 == pack.id).map_or(tr(pack.name, pack.name_en), |t| tr(t.1 .0, t.1 .1));
    let (color, state) = match load {
        None => (MUTED, tr("Sélection", "Selection")),
        Some(Load::Preparing) => (BLUE, tr("Préparation", "Preparing")),
        Some(Load::Slow) => (AMBER, tr("Chargement long", "Slow load")),
        Some(Load::Loaded) => (GREEN, tr("Chargé", "Loaded")),
        Some(Load::Failed) => (RED, tr("Échec du chargement", "Load failed")),
    };
    (color, format!("{state} · {} · {name}", hardware(pack.id)))
}

fn summary(choice: &str, installed: impl Fn(&str) -> bool) -> (u32, String) {
    match models::resolve_transcription(choice, installed) {
        Ok(p) => description(p, crate::stt::status(p.id)),
        Err(e) => (AMBER, format!("{e:#}")),
    }
}

type Text = (&'static str, &'static str);

fn option_row(s: &Settings, cx: &mut Context<Settings>, (value, name, about): (&'static str, Text, Text)) -> Div {
    let (name, about) = (tr(name.0, name.1), tr(about.0, about.1));
    let current = s.cfg.audio.transcription.trim();
    // Ancien fichier ou valeur inconnue : c'est le choix automatique qui s'applique.
    let known = transcriptions().iter().any(|t| t.0 == current);
    let chosen = value == current || (value == AUTO && !known);
    let can = selectable(value, current, models::installed);
    let state = if value == AUTO { State::Installed } else { models::state(value) };
    let side = match &state {
        _ if value == AUTO => div(),
        State::Installed => div().child(ui::status(GREEN, tr("Installé", "Installed"))),
        State::Downloading(done, total) => div().child(ui::status(BLUE, crate::tr_fmt!("Téléchargement · {} %", "Downloading · {}%", percent(*done, *total)))),
        State::Missing | State::Failed(_) => {
            let label = if matches!(state, State::Failed(_)) { tr("Réessayer", "Retry") } else { tr("Télécharger", "Download") };
            let weight = models::pack(value).map(|p| size(p.size())).unwrap_or_default();
            div().flex().items_center().gap(px(10.)).child(ui::mono(weight).text_color(c(FAINT))).child(
                ui::button(SharedString::from(format!("tr-dl-{value}")), label, Kind::Secondary).on_click(cx.listener(
                    move |_, _, _, cx| {
                        models::download(value);
                        cx.notify();
                    },
                )),
            )
        }
    };
    let tag = hardware(value);
    let row = ui::list_row(SharedString::from(format!("tr-{value}")), chosen)
        .h_auto()
        .py(px(10.))
        .child(ui::dot(if chosen { ACCENT } else { LINE }))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().min_w(px(0.)).font_weight(FontWeight::MEDIUM).text_color(c(if can { TEXT } else { MUTED })).child(name))
                        .when(!tag.is_empty(), |d| d.child(ui::mono(tag).flex_none().text_color(c(MUTED)))),
                )
                .child(ui::help(about))
                .when_some(
                    match &state {
                        State::Failed(e) => Some(e.clone()),
                        _ => None,
                    },
                    |d, e| d.child(div().text_size(px(TEXT_META)).text_color(c(RED)).child(e)),
                ),
        )
        .child(div().flex_none().child(side))
        .when(can, |d| {
            d.on_click(cx.listener(move |this, _, _, cx| {
                this.cfg.audio.transcription = value.to_string();
                cx.notify();
            }))
        })
        .when(!can, |d| d.tab_stop(false).cursor_default());
    div().child(row)
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let (color, word) = summary(&s.cfg.audio.transcription, models::installed);
    div()
        .child(ui::page_title("Transcription", if crate::cuda::available() {
            tr("CUDA détecté · Whisper essaie le GPU NVIDIA, puis le CPU si l’initialisation échoue.",
               "CUDA detected · Whisper tries the NVIDIA GPU, then the CPU if initialization fails.")
        } else {
            tr("CPU · Aucune accélération CUDA disponible. Préférez Parakeet INT8 pour la rapidité.",
               "CPU · CUDA acceleration unavailable. Choose Parakeet INT8 for speed.")
        }))
        .child(
            ui::section(
                tr("Moteur", "Engine"),
                Some(tr(
                    "Un moteur non installé ne peut être choisi qu'après son téléchargement. « Appliquer » enregistre le choix et recharge la transcription, sans redémarrer.",
                    "You can choose an engine only after you download it. \"Apply\" saves the choice and reloads transcription without a restart.",
                )),
            )
            .child(ui::status(color, word))
            .when(color == RED, |d| d.child(ui::help(crate::stt::load_error())))
            .child(ui::choices().children(transcriptions().iter().map(|&t| option_row(s, cx, t)))),
        )
}

#[cfg(test)]
mod tests {
    use super::{hardware, selectable, summary};

    #[test]
    fn only_installed_or_current_engines_can_be_chosen() {
        let only_int8 = |id: &str| id == "parakeet-int8";
        assert!(selectable("auto", "parakeet", only_int8));
        assert!(selectable("parakeet-int8", "auto", only_int8));
        assert!(!selectable("whisper-large-v3", "auto", only_int8));
        // Le choix actuel reste affiché comme choisi, même si ses fichiers manquent.
        assert!(selectable("whisper-large-v3", "whisper-large-v3", only_int8));
    }

    #[test]
    fn installed_files_do_not_prove_transcription_is_running() {
        use crate::i18n::Language;
        for language in [Language::Fr, Language::En] {
            let cfg = crate::config::Config { language, ..Default::default() };
            crate::config::TEST_CONFIG.sync_scope(cfg.into(), || {
                let (color, line) = summary("whisper-large-v3-turbo-q5", |_| true);
                assert_ne!(color, crate::theme::GREEN);
                assert!(line.contains("Whisper Large-v3 Turbo Q5"));
                assert!(line.contains(if crate::cuda::available() { "CUDA" } else { "CPU" }));
            });
        }
    }

    #[test]
    fn hardware_and_load_are_separate_in_both_languages() {
        use crate::{config::{Config, TEST_CONFIG}, i18n::Language, models::PACKS, stt::Load, theme::*};
        for language in [Language::Fr, Language::En] {
            TEST_CONFIG.sync_scope(Config { language, ..Default::default() }.into(), || {
                for pack in PACKS.iter().filter(|p| p.transcription) {
                    let gpu = pack.id.starts_with("whisper-") && crate::cuda::available();
                    let tag = hardware(pack.id);
                    if gpu {
                        assert!(tag.contains("GPU") && tag.contains(if language == Language::Fr { "demandé" } else { "requested" }));
                    } else { assert_eq!(tag, "CPU"); }
                    for (state, expected) in [(Load::Preparing, BLUE), (Load::Slow, AMBER), (Load::Loaded, GREEN), (Load::Failed, RED)] {
                        let (color, label) = super::description(pack, Some(state));
                        assert!(label.contains(tag));
                        assert_eq!(color, expected);
                    }
                }
            });
        }
    }

    #[test]
    fn summary_names_the_selected_engine() {
        let all = |_: &str| true;
        assert!(summary("auto", all).1.contains(if crate::cuda::available() { "Whisper" } else { "Parakeet" }));
        assert!(summary("whisper-medium", all).1.contains("Whisper Medium"));
        assert_eq!(hardware("whisper-medium"), hardware("whisper-large-v3"));
        assert!(summary("parakeet-int8", all).1.contains("compressé"));
        assert!(summary("auto", |_: &str| false).1.contains("absent"));
        assert_eq!((hardware("whisper-large-v3"), hardware("parakeet"), hardware("auto")), (if crate::cuda::available() { "GPU CUDA demandé" } else { "CPU" }, "CPU", ""));
    }

    #[test]
    fn q5_variants_follow_the_same_hardware_as_whisper() {
        let all = |_: &str| true;
        assert!(summary("whisper-large-v3-q5", all).1.ends_with("Whisper Large-v3 Q5"));
        assert!(summary("whisper-large-v3-turbo-q5", all).1.ends_with("Whisper Large-v3 Turbo Q5"));
        assert_eq!(hardware("whisper-large-v3-q5"), hardware("whisper-large-v3"));
        assert_eq!(hardware("whisper-large-v3-turbo-q5"), hardware("whisper-large-v3"));
        assert!(summary("auto", |id| id.starts_with("whisper-")).1.ends_with("Whisper Large-v3"));
        assert!(summary("auto", |id: &str| id.ends_with("-q5")).1.ends_with("Whisper Large-v3 Q5"));
        let only_turbo = |id: &str| id == "whisper-large-v3-turbo-q5";
        assert!(selectable("whisper-large-v3-turbo-q5", "auto", only_turbo));
        assert!(!selectable("whisper-large-v3-q5", "auto", only_turbo));
        assert!(summary("whisper-large-v3-q5", only_turbo).1.contains("non installée"));
    }
}
