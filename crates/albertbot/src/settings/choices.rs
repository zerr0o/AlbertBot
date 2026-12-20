use super::{field_on, input, line, set, ui, Settings};
use crate::{i18n::tr, theme::*};
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};

pub(super) struct Picker {
    pub search: Entity<InputState>,
    pub scroll: ScrollHandle,
    pub open: bool,
}

impl Picker {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let scroll = ScrollHandle::new();
        let reset = scroll.clone();
        let search = field_on(window, cx, hint(), line, move |_, ev, _, _, _| {
            if matches!(ev, InputEvent::Change) { reset.set_offset(Point::default()); }
        });
        Self { search, scroll, open: false }
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut App) {
        self.open = false;
        self.scroll.set_offset(Point::default());
        set(&self.search, "", window, cx);
    }

    pub fn translate(&self, window: &mut Window, cx: &mut App) {
        self.search.update(cx, |i, cx| i.set_placeholder(hint(), window, cx));
    }
}

fn hint() -> &'static str { tr("Rechercher un modèle", "Search models") }

/// Une même liste, avec ou sans recherche. La valeur de retour est toujours l’identifiant.
pub(super) fn select<'a>(
    id: &'static str, picker: Option<&Picker>, current: &str,
    items: impl Iterator<Item = (&'a str, &'a str, Option<String>)>,
    choose: fn(&mut Settings, &str, &mut Window, &mut Context<Settings>),
    cx: &mut Context<Settings>,
) -> Div {
    let query = picker.map(|p| p.search.read(cx).value().trim().to_lowercase()).unwrap_or_default();
    let rows = items.filter(|(key, label, _)| matches_query(key, label, &query))
        .enumerate().map(|(i, (key, label, detail))| {
            let pick = key.to_owned();
            ui::list_row((id, i), key == current).h_auto().min_h(px(36.)).py(px(6.))
                .child(div().min_w(px(0.)).flex_1().flex().flex_col().gap(px(2.))
                    .child(div().min_w(px(0.)).child(label.to_owned()))
                    .when_some(detail, |d, text| d.child(ui::mono(text).min_w(px(0.)).text_color(ui::c(MUTED)))))
                .on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                    if e.click_count() != 1 { return; }
                    choose(s, &pick, window, cx);
                    cx.notify();
                }))
        }).collect::<Vec<_>>();
    let count = rows.len();
    let rows = ui::choices().children(rows);
    let Some(p) = picker else { return rows };
    let mut list = div().flex_none().w_full().min_w(px(0.)).flex().flex_col().gap(px(6.))
        .child(input(&p.search, false));
    if count == 0 { return list.child(ui::help(tr("Aucun résultat", "No results"))); }
    list = list.child(ui::scroll(id, &p.scroll, rows.pl(px(4.)).pr(px(18.)).py(px(4.)))
        .flex_none().w_full().overflow_hidden().h(px(208.)).border_1().border_color(ui::c(LINE)).rounded(px(RADIUS)));
    list
}

pub(super) fn matches_query(key: &str, label: &str, query: &str) -> bool {
    query.is_empty() || key.to_lowercase().contains(query) || label.to_lowercase().contains(query)
}
