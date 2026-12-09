//! Petits éléments d'interface au style Prime Agent Studio. Les champs texte
//! viennent de gpui-component ; le reste est écrit ici pour tenir les jetons
//! exacts (les boutons de gpui-component 0.5.1 passent leur texte en rouge au survol).
use crate::theme::*;
use gpui::{prelude::*, *};

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Accent plein : une seule action principale par vue.
    Primary,
    /// Contour discret.
    Secondary,
    /// Texte rouge : action destructrice, toujours nommée.
    Danger,
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, kind: Kind) -> Stateful<Div> {
    let b = div()
        .id(id)
        .h(px(CONTROL_H))
        .px(px(13.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .border_1()
        .text_size(px(TEXT_UI))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(label.into());
    match kind {
        Kind::Primary => b
            .bg(c(ACCENT))
            .border_color(c(ACCENT))
            .text_color(c(ACCENT_INK))
            .hover(|s| s.bg(c(ACCENT_STRONG)).border_color(c(ACCENT_STRONG))),
        Kind::Secondary => b
            .border_color(c(LINE))
            .text_color(c(MUTED))
            .hover(|s| s.bg(c(SURFACE_HOVER)).text_color(c(TEXT))),
        Kind::Danger => b
            .border_color(transparent_black())
            .text_color(c(RED))
            .hover(|s| s.bg(c(SURFACE_HOVER))),
    }
}

/// Point d'état de 6 px.
pub fn dot(color: u32) -> Div {
    div().size(px(6.)).flex_none().rounded_full().bg(c(color))
}

/// Point et mot court : la seule forme d'état de l'interface.
pub fn status(color: u32, word: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(TEXT_META))
        .text_color(c(MUTED))
        .child(dot(color))
        .child(word.into())
}

pub fn label(text: impl Into<SharedString>) -> Div {
    div().text_size(px(TEXT_UI)).font_weight(FontWeight(550.)).text_color(c(TEXT)).child(text.into())
}

pub fn help(text: impl Into<SharedString>) -> Div {
    div().text_size(px(TEXT_META)).line_height(px(17.)).text_color(c(MUTED)).child(text.into())
}

pub fn mono(text: impl Into<SharedString>) -> Div {
    div().font_family(FONT_MONO).text_size(px(TEXT_META)).child(text.into())
}

/// Titre de page et sa ligne de portée.
pub fn page_title(title: &'static str, scope: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pb(px(18.))
        .child(div().text_size(px(20.)).font_weight(FontWeight(550.)).text_color(c(TEXT)).child(title))
        .child(div().text_size(px(TEXT_META)).text_color(c(MUTED)).child(scope))
}

/// Section séparée par une ligne de 1 px : titre, aide, puis contenu.
pub fn section(title: &'static str, about: Option<&'static str>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(9.))
        .py(px(18.))
        .border_t_1()
        .border_color(c(LINE))
        .child(label(title))
        .when_some(about, |d, a| d.child(help(a)))
}

/// Ligne de réglage : libellé et aide à gauche, contrôle à droite.
pub fn setting_row(title: &'static str, about: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(24.))
        .py(px(14.))
        .border_t_1()
        .border_color(c(LINE))
        .child(div().flex_1().flex().flex_col().gap(px(4.)).child(label(title)).child(help(about)))
        .child(div().flex_none().child(control))
}

/// Ligne de liste de 38 px ; sélection = fond accent, texte accent.
pub fn list_row(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(ROW_H))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(RADIUS))
        .text_size(px(TEXT_UI))
        .cursor_pointer()
        .map(|d| {
            if selected {
                d.bg(c(ACCENT_BG)).text_color(c(ACCENT_TEXT))
            } else {
                d.text_color(c(MUTED)).hover(|s| s.bg(c(SURFACE)).text_color(c(TEXT)))
            }
        })
}

/// Case à cocher de 14 px.
pub fn checkbox(checked: bool) -> Div {
    div()
        .size(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .text_size(px(10.))
        .map(|d| {
            if checked {
                d.bg(c(ACCENT)).border_color(c(ACCENT)).text_color(c(ACCENT_INK)).child("✓")
            } else {
                d.border_color(c(MUTED))
            }
        })
}

/// Option d'un choix segmenté (cadre posé par `segmented`).
pub fn segment(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .text_size(px(TEXT_UI))
        .cursor_pointer()
        .map(|d| {
            if on {
                d.bg(c(ACCENT_BG)).text_color(c(ACCENT_TEXT))
            } else {
                d.text_color(c(MUTED)).hover(|s| s.text_color(c(TEXT)))
            }
        })
        .child(text.into())
}

pub fn segmented(options: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .flex()
        .gap(px(2.))
        .p(px(3.))
        .rounded(px(10.))
        .bg(c(SURFACE))
        .border_1()
        .border_color(c(LINE))
        .children(options)
}

/// Champ empilé : libellé au-dessus, contrôle et aide en dessous.
pub fn block(title: &'static str) -> Div {
    div().flex().flex_col().gap(px(7.)).child(label(title))
}
