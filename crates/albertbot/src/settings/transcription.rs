//! Page « Transcription » : choix du moteur qui transforme la voix en texte.
//! Le réglage `audio.transcription` est appliqué à chaud par « Appliquer ».
//! Rien n'est téléchargé sans un clic sur « Télécharger ».
use super::install::{percent, size};
use super::ui::{self, c, Kind};
use super::Settings;
use crate::models::{self, State, AUTO, TRANSCRIPTIONS};
use crate::theme::*;
use gpui::{prelude::*, *};

/// Une option peut être choisie : `auto`, un lot installé, ou le choix
/// actuel (même absent, il reste affiché comme choisi).
fn selectable(value: &str, current: &str, installed: impl Fn(&str) -> bool) -> bool {
    value == AUTO || value == current || installed(value)
}

/// Ligne d'état : moteur réellement utilisé par le réglage, ou l'erreur.
fn summary(choice: &str, installed: impl Fn(&str) -> bool) -> (u32, String) {
    match models::resolve_transcription(choice, installed) {
        Ok(p) => {
            let name = TRANSCRIPTIONS.iter().find(|t| t.0 == p.id).map_or(p.name, |t| t.1);
            (GREEN, format!("Moteur utilisé : {name}"))
        }
        Err(e) => (AMBER, format!("{e:#}")),
    }
}

/// Matériel en un mot, pour l'étiquette de l'option.
fn hardware(value: &str) -> &'static str {
    match value {
        AUTO => "",
        id if cfg!(feature = "cuda") && id.starts_with("whisper-") => "GPU",
        _ => "CPU",
    }
}

fn option_row(s: &Settings, cx: &mut Context<Settings>, (value, name, about): (&'static str, &'static str, &'static str)) -> Div {
    let current = s.cfg.audio.transcription.trim();
    // Ancien fichier ou valeur inconnue : c'est le choix automatique qui s'applique.
    let known = TRANSCRIPTIONS.iter().any(|t| t.0 == current);
    let chosen = value == current || (value == AUTO && !known);
    let can = selectable(value, current, models::installed);
    let state = if value == AUTO { State::Installed } else { models::state(value) };
    let side = match &state {
        _ if value == AUTO => div(),
        State::Installed => div().child(ui::status(GREEN, "Installé")),
        State::Downloading(done, total) => div().child(ui::status(BLUE, format!("Téléchargement · {} %", percent(*done, *total)))),
        State::Missing | State::Failed(_) => {
            let label = if matches!(state, State::Failed(_)) { "Réessayer" } else { "Télécharger" };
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
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(div().font_weight(FontWeight::MEDIUM).text_color(c(if can { TEXT } else { MUTED })).child(name))
                        .when(!tag.is_empty(), |d| d.child(ui::mono(tag).text_color(c(FAINT)))),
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
        .when(!can, |d| d.cursor_default());
    div().child(row)
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let (color, word) = summary(&s.cfg.audio.transcription, models::installed);
    div()
        .child(ui::page_title("Transcription", "Moteur · carte graphique ou processeur"))
        .child(
            ui::section(
                "Moteur",
                Some("Un moteur non installé ne peut être choisi qu'après son téléchargement. « Appliquer » enregistre le choix et recharge la transcription, sans redémarrer."),
            )
            .child(div().flex().flex_col().gap(px(2.)).children(TRANSCRIPTIONS.iter().map(|&t| option_row(s, cx, t)))),
        )
        .child(div().pt(px(14.)).border_t_1().border_color(c(LINE)).child(ui::status(color, word)))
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
    fn summary_names_the_engine_in_use() {
        let all = |_: &str| true;
        assert!(summary("auto", all).1.contains("Whisper"));
        assert!(summary("whisper-medium", all).1.contains("Whisper Medium"));
        assert_eq!(hardware("whisper-medium"), hardware("whisper-large-v3"));
        assert!(summary("parakeet-int8", all).1.contains("compressé"));
        assert!(summary("auto", |_: &str| false).1.contains("absent"));
        assert_eq!((hardware("whisper-large-v3"), hardware("parakeet"), hardware("auto")), (if cfg!(feature = "cuda") { "GPU" } else { "CPU" }, "CPU", ""));
    }

    #[test]
    fn q5_variants_are_named_and_use_the_gpu() {
        let all = |_: &str| true;
        assert!(summary("whisper-large-v3-q5", all).1.ends_with("Whisper Large-v3 Q5"));
        assert!(summary("whisper-large-v3-turbo-q5", all).1.ends_with("Whisper Large-v3 Turbo Q5"));
        assert_eq!(hardware("whisper-large-v3-q5"), hardware("whisper-large-v3"));
        assert_eq!(hardware("whisper-large-v3-turbo-q5"), hardware("whisper-large-v3"));
        // Auto garde large-v3 complet quand il est installé, sinon prend une variante Q5.
        assert!(summary("auto", all).1.ends_with("Whisper Large-v3"));
        assert!(summary("auto", |id: &str| id.ends_with("-q5")).1.ends_with("Whisper Large-v3 Q5"));
        let only_turbo = |id: &str| id == "whisper-large-v3-turbo-q5";
        assert!(selectable("whisper-large-v3-turbo-q5", "auto", only_turbo));
        assert!(!selectable("whisper-large-v3-q5", "auto", only_turbo));
        assert!(summary("whisper-large-v3-q5", only_turbo).1.contains("non installée"));
    }
}
