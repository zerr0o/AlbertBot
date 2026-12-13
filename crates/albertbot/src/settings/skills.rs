//! Page « Skills » : fiches de savoir-faire du dossier `skills`.
use super::ui::{self, c, Kind};
use super::Settings;
use crate::config;
use crate::skills::{self, Skill};
use crate::i18n::tr;
use crate::theme::*;
use gpui::{prelude::*, *};

/// Skills lus à l'ouverture de la page ou par « Actualiser ».
#[derive(Default)]
pub struct Skills(Vec<Skill>);

pub fn reload(s: &mut Settings) {
    s.skills.0 = skills::list(&config::skills_dir());
}

/// Ouvre le dossier dans l'Explorateur ; il est créé s'il manque.
fn open_dir(s: &mut Settings) {
    let dir = config::skills_dir();
    let opened = std::fs::create_dir_all(&dir).and_then(|_| std::process::Command::new("explorer.exe").arg(&dir).spawn());
    if let Err(e) = opened {
        s.note = crate::tr_fmt!("Dossier impossible à ouvrir : {e}", "Cannot open the folder: {e}");
    }
}

pub fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let list = &s.skills.0;
    div()
        .child(ui::page_title("Skills", tr("Fiches de savoir-faire · dossier skills", "Know-how sheets · skills folder")))
        .child(
            ui::section(
                tr("Dossier", "Folder"),
                Some(tr(
                    "Un skill est une fiche de savoir-faire que le modèle lit quand une demande s'y rapporte. Une fiche = un dossier avec un fichier SKILL.md, ou un fichier .md. Ce dossier est toujours autorisé.",
                    "A skill is a know-how sheet that the model reads when a request relates to it. One sheet = a folder with a SKILL.md file, or a .md file. This folder is always allowed.",
                )),
            )
            .child(ui::mono(config::skills_dir().display().to_string()).text_color(c(TEXT)).truncate())
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        ui::button("k-open", tr("Ouvrir le dossier", "Open folder"), Kind::Secondary)
                            .on_click(cx.listener(|this, _, _, cx| {
                                open_dir(this);
                                cx.notify();
                            })),
                    )
                    .child(ui::button("k-reload", tr("Actualiser", "Refresh"), Kind::Secondary).on_click(cx.listener(|this, _, _, cx| {
                        reload(this);
                        cx.notify();
                    }))),
            ),
        )
        .child(
            ui::section(
                "Skills",
                Some(tr(
                    "Un nouveau skill est pris en compte après « Appliquer » ou à la prochaine reconnexion.",
                    "A new skill takes effect after \"Apply\" or at the next reconnection.",
                )),
            )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .when(list.is_empty(), |d| d.child(ui::status(FAINT, tr("Aucun skill", "No skills"))))
                        .children(list.iter().map(|k| {
                            div()
                                .h(px(ROW_H))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(12.))
                                .rounded(px(RADIUS))
                                .bg(c(SURFACE))
                                .child(ui::mono(k.name.clone()).flex_none().text_color(c(TEXT)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .truncate()
                                        .text_size(px(TEXT_META))
                                        .text_color(c(MUTED))
                                        .child(k.description.clone()),
                                )
                        })),
                ),
        )
}
