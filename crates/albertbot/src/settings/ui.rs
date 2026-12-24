//! Petits éléments d'interface au style Prime Agent Studio. Les champs texte
//! viennent de gpui-component ; le reste est écrit ici pour tenir les jetons
//! exacts (les boutons de gpui-component 0.5.1 passent leur texte en rouge au survol).
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::{Disableable, Sizable, scroll::ScrollableElement, switch::Switch};
use std::{cell::Cell, rc::Rc};

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

/// Après Tab, GPUI déplace le focus mais ne fait pas défiler les Div. La cible
/// transmet sa position à chaque zone défilante, de la plus proche à la page.
#[derive(Action, Clone, Default, PartialEq)]
#[action(namespace = settings, no_json)]
pub(super) struct Reveal(Cell<Option<Bounds<Pixels>>>);

fn target() -> Div {
    let bounds = Rc::new(Cell::new(None));
    let measured = bounds.clone();
    div().on_children_prepainted(move |children, _, _| {
        measured.set(children.into_iter().reduce(|a, b| a.union(&b)));
    }).on_action(move |event: &Reveal, _, cx| {
        if event.0.get().is_none() { event.0.set(bounds.get()); }
        cx.propagate();
    })
}

/// Le champ doit recevoir sa largeur sur l’axe principal, et pas uniquement
/// par étirement transversal : dans une colonne, GPUI peut donner une largeur
/// nulle à TextElement malgré un Input large. Le curseur masque alors le texte.
/// En ligne, appliquer flex_1 à la cible directement, sans bloc intermédiaire.
pub fn input_target(editor: impl Styled + IntoElement) -> Div {
    target().flex().flex_row().child(editor.w(Length::Auto).flex_1().min_w(px(0.)))
}

/// Marge pour le contour, le libellé et le contexte d'un champ.
fn reveal_y(view: Bounds<Pixels>, target: Bounds<Pixels>, offset: Pixels, max: Pixels) -> Pixels {
    let top = view.top() + px(24.);
    let bottom = view.bottom() - px(16.);
    let delta = if target.top() < top || target.size.height > bottom - top {
        top - target.top()
    } else {
        (bottom - target.bottom()).min(px(0.))
    };
    (offset + delta).clamp(-max, px(0.))
}

/// Zone défilante, dimensionnée par l’appelant et jamais par son contenu. Celui-ci est
/// hors flux : Taffy 0.9 le remesure sinon à l’essai et peut garder cette mesure pour la
/// trame. La liste des modèles tombait ainsi à 66 px de large, sans défilement.
pub fn scroll(id: &'static str, handle: &ScrollHandle, content: impl IntoElement) -> Stateful<Div> {
    let scroller = handle.clone();
    let (wheel, before) = (handle.clone(), handle.offset().y);
    div().id(id).relative()
        // Une liste sous la souris défile seule ; la page prend le relais à ses extrémités.
        .on_scroll_wheel(move |_, _, cx| {
            let bounded = |y: Pixels| y.clamp(-wheel.max_offset().height, px(0.));
            if bounded(wheel.offset().y) != bounded(before) { cx.stop_propagation(); }
        })
        .child(div().id("content").absolute().inset_0().overflow_y_scroll().track_scroll(handle)
            .child(content).on_action(move |event: &Reveal, window, cx| {
                if let Some(mut target) = event.0.get() {
                    let old = scroller.offset();
                    let y = reveal_y(scroller.bounds(), target, old.y, scroller.max_offset().height);
                    if y != old.y {
                        scroller.set_offset(point(old.x, y));
                        target.origin.y += y - old.y;
                        event.0.set(Some(target));
                        window.refresh();
                    }
                }
                cx.propagate();
            }))
        .vertical_scrollbar(handle)
}

/// GPUI traduit Entrée et Espace en un seul clic, au relâchement.
pub fn control(id: impl Into<ElementId>) -> Stateful<Div> {
    target().id(id).tab_index(0).border_1().border_color(transparent_black())
        .focus(|s| s.border_color(c(ACCENT)))
}

/// Le Switch natif dessine l'état. Un seul gestionnaire pour souris et clavier.
pub fn toggle(id: &'static str, checked: bool, disabled: bool,
    on_change: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    control(id).rounded(px(RADIUS)).p(px(5.))
        .child(Switch::new("state").small().checked(checked).disabled(disabled))
        .when(disabled, |d| d.tab_stop(false))
        .when(!disabled, |d| d.cursor_pointer().on_click(move |e, window, cx| {
            if e.click_count() == 1 { on_change(&!checked, window, cx); }
        }))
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
    let b = control(id)
        .h(px(CONTROL_H))
        .px(px(13.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .text_size(px(TEXT_UI))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .cursor_pointer()
        .child(label.into());
    match kind {
        Kind::Primary => b
            .focus(|s| s.border_color(c(ACCENT_INK)))
            .bg(c(ACCENT))
            .border_color(c(ACCENT))
            .text_color(c(ACCENT_INK))
            .hover(|s| s.bg(c(ACCENT_STRONG)).border_color(c(ACCENT_STRONG))),
        Kind::Secondary => b
            .border_color(c(LINE))
            .text_color(c(MUTED))
            .hover(|s| s.bg(c(SURFACE_HOVER)).text_color(c(TEXT))),
        Kind::Danger => b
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
        // Donner au libellé l’espace restant : sans flex_1 il peut s’écraser
        // à 0 en mode compact, sans minimum nul les erreurs longues débordent.
        .child(div().flex_1().min_w(px(0.)).child(word.into()))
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
        .child(div().flex_1().min_w(px(0.)).flex().flex_col().gap(px(4.)).child(label(title)).child(help(about)))
        .child(div().flex_none().child(control))
}

/// Conteneur commun des listes de choix, y compris les rangées avec action secondaire.
pub fn choices() -> Div {
    div().min_w(px(0.)).flex().flex_col().gap(px(2.))
}

/// Ligne de liste de 38 px ; sélection = fond accent, texte accent.
pub fn list_row(id: impl Into<ElementId>, selected: bool) -> Stateful<Div> {
    control(id)
        .flex_none()
        .min_w(px(0.)).overflow_hidden()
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
    control(id)
        .max_w_full()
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
        .child(div().truncate().child(text.into()))
}

pub fn segmented(options: impl IntoIterator<Item = Stateful<Div>>) -> Div {
    div()
        .flex()
        .gap(px(2.))
        .flex_wrap()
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

/// Le bloc dépend de l’étirement du parent flex_col. Un pourcentage sur le bloc lui-même
/// peut le réduire à son libellé pendant la mesure intrinsèque de la page.
pub fn base_url(field: Div) -> Div {
    block(crate::i18n::tr("URL de base", "Base URL")).child(field)
}

#[cfg(test)]
mod tests {
    use super::reveal_y;
    use gpui::{Bounds, Pixels, point, px, size};

    #[test]
    fn base_url_block_has_no_own_width() {
        use gpui::Styled;
        let mut row = super::base_url(super::input_target(gpui::div().size_full()));
        assert!(row.style().size.width.is_none());
        assert!(row.style().max_size.width.is_none());
    }

    #[test]
    fn input_target_replaces_percentage_on_editor_itself() {
        use gpui::{Div, IntoElement, Length, StyleRefinement, Styled, div};
        use std::cell::Cell;

        // Partir du 100 % de gpui-component. Vérifier le champ, pas seulement son parent.
        struct Editor<'a>(Div, &'a Cell<Option<Length>>);
        impl Styled for Editor<'_> {
            fn style(&mut self) -> &mut StyleRefinement { self.0.style() }
        }
        impl IntoElement for Editor<'_> {
            type Element = Div;
            fn into_element(mut self) -> Div {
                assert_eq!(self.0.style().flex_grow, Some(1.));
                assert_eq!(self.0.style().min_size.width, Some(gpui::px(0.).into()));
                self.1.set(self.0.style().size.width);
                self.0
            }
        }
        let width = Cell::new(None);
        let _ = super::input_target(Editor(div().w_full(), &width));
        assert_eq!(width.get(), Some(Length::Auto));
    }

    #[test]
    fn stacked_status_and_input_keep_the_column_width() {
        use gpui::Styled;
        for word in ["Appliqué", "Modifications non appliquées", "Configured · try it", "Unapplied changes"] {
            let mut row = super::status(super::MUTED, word);
            assert!(row.style().min_size.width.is_none());
        }
        assert!(super::button("apply", "Appliquer", super::Kind::Primary).style().size.width.is_none());
        assert!(super::button("list", "List models", super::Kind::Secondary).style().size.width.is_none());
        assert!(super::segment("fr", "Français", true).style().size.width.is_none());
        let mut field = super::input_target(gpui::div().size_full());
        assert!(field.style().min_size.width.is_none());
        assert!(field.style().size.width.is_none());
        assert_eq!(field.style().display, Some(gpui::Display::Flex));
        assert_eq!(field.style().flex_direction, Some(gpui::FlexDirection::Row));
    }

    fn area(y: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(y)), size(px(196.), px(height)))
    }

    #[test]
    fn tab_reveals_both_ends_without_moving_visible_controls() {
        let view = area(67., 153.);
        let scroll = |y, offset| reveal_y(view, area(y, 38.), px(offset), px(325.));
        assert_eq!(scroll(67., 0.), px(0.));
        assert_eq!(scroll(111., -40.), px(-40.));
        assert_eq!(scroll(507., 0.), px(-325.));
        assert_eq!(scroll(-258., -325.), px(0.));
        assert_eq!(reveal_y(view, area(110., 320.), px(-40.), px(325.)), px(-59.));
    }

    #[test]
    fn nested_model_scroll_passes_adjusted_position_to_page() {
        let mut selected = area(935., 28.);
        let dy = reveal_y(area(420., 220.), selected, px(0.), px(550.));
        selected.origin.y += dy;
        assert_eq!(selected.bottom(), px(624.));
        let page = area(0., 344.);
        let outer = reveal_y(page, selected, px(0.), px(1000.));
        assert_eq!(selected.bottom() + outer, page.bottom() - px(16.));
    }
}
