use super::{ui::{self, Kind}, Settings};
use crate::{config::DEFAULT_DECISION, decision::{self, Model}, i18n::tr};
use gpui::{prelude::*, *};
use serde_json::Value;

#[derive(Default)]
pub(super) struct Picker {
    pub models: Option<Vec<Model>>,
    loading: bool,
    scroll: ScrollHandle,
}

fn load(s: &mut Settings, cx: &mut Context<Settings>) {
    if s.model.picker.loading { return; }
    s.model.picker.loading = true;
    cx.notify();
    let job = crate::runtime().spawn(decision::catalog());
    cx.spawn(async move |this, cx| {
        let result = job.await.ok().flatten().unwrap_or_default();
        let _ = this.update(cx, |s, cx| {
            let picker = &mut s.model.picker;
            picker.loading = false;
            picker.models = Some(result);
            picker.scroll.set_offset(Point::default());
            cx.notify();
        });
    }).detach();
}

fn price(p: &Value) -> String {
    let amount = |key: &str| p[key].as_f64().or_else(|| p[key].as_str()?.parse().ok())
        .filter(|n| n.is_finite() && *n >= 0.);
    let show = |n: Option<f64>| match n {
        Some(v) if v > 0. && v < 0.000001 => "<0.000001".into(),
        Some(v) => format!("{v:.6}").trim_end_matches('0').trim_end_matches('.').to_string(),
        None => "?".into(),
    };
    let input = amount("prompt");
    let output = amount("completion");
    let extras = [("request", tr("requête", "request")), ("image", "image")];
    if input == Some(0.) && output == Some(0.) && extras.iter().all(|(k,_)| p.get(k).is_none() || amount(k) == Some(0.)) {
        return tr("Gratuit", "Free").into();
    }
    let mut label = format!("{} {} · {} {}", tr("Entrée", "Input"), show(input.map(|n| n * 1e6)),
        tr("sortie", "output"), show(output.map(|n| n * 1e6)));
    for (key, unit) in extras {
        if p.get(key).is_some() && amount(key) != Some(0.) {
            label.push_str(&format!(" · {} USD/{unit}", show(amount(key))));
        }
    }
    label
}

pub(super) fn render(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let choice = &s.cfg.decision;
    let picker = &s.model.picker;
    let accounts = s.cfg.providers.iter().filter(|(name,p)| !name.is_empty() && p.openrouter());
    let mut section = ui::section(tr("Filtre vocal · OpenRouter", "Voice filter · OpenRouter"), Some(tr(
        "Choisir une configuration envoie à OpenRouter la transcription finale des demandes vocales pour écarter les paroles sans rapport. Ni son, ni image, ni veille. En cas de doute ou d’échec, le modèle principal répond.",
        "Choosing a configuration sends the final text of voice requests to OpenRouter to filter out unrelated speech. No audio, images or standby speech. If unsure or unavailable, the main model responds.",
    )));
    if accounts.clone().next().is_none() && choice.provider.is_empty() {
        return section.child(ui::help(tr("Désactivé. Ajoutez OpenRouter et sa clé API ci-dessus.", "Off. Add OpenRouter and its API key above.")));
    }
    let off = ui::segment("decision-off", tr("Désactivé", "Off"), choice.provider.is_empty())
        .on_click(cx.listener(|s, _, _, cx| { s.cfg.decision.provider.clear(); cx.notify(); }));
    section = section.child(ui::segmented(std::iter::once(off).chain(accounts.map(|(name,_)| {
        let id = name.clone();
        ui::segment(SharedString::from(format!("decision-account-{name}")), name.clone(), *name == choice.provider)
            .on_click(cx.listener(move |s, _, _, cx| {
                if decision::key(&s.cfg, &id).is_some() {
                    s.cfg.decision.provider.clone_from(&id);
                    s.note.clear();
                } else {
                    s.note = tr("Enregistrez une clé OpenRouter ou renseignez sa variable d’environnement.",
                        "Save an OpenRouter key or set its environment variable.").into();
                }
                cx.notify();
            }))
    }))));
    let list = picker.models.as_deref();
    let title = if picker.loading { tr("Chargement…", "Loading…") } else { tr("Modèles et tarifs", "Models and pricing") };
    section = section.child(ui::mono(choice.model.clone())).child(div().flex().flex_wrap().gap(px(6.))
        .child(ui::button("decision-list", title, Kind::Secondary).on_click(cx.listener(|s, _, _, cx| load(s, cx))))
        .child(ui::button("decision-default", tr("Par défaut", "Default"), Kind::Secondary)
            .on_click(cx.listener(|s, _, _, cx| { s.cfg.decision.model = DEFAULT_DECISION.into(); cx.notify(); }))));
    let Some(list) = list else { return section };
    if list.is_empty() { return section.child(ui::help(tr("Catalogue indisponible. Réessayez.", "Catalog unavailable. Try again."))); }
    if !list.iter().any(|m| m.id == choice.model) {
        section = section.child(ui::help(tr("Modèle absent du catalogue. Choisissez un autre modèle.", "Model not listed. Choose another model.")));
    }
    section.child(ui::help(tr("Décision · texte et image · USD par million de tokens · ? = tarif inconnu",
        "Decision · text and image · USD per million tokens · ? = unknown price")))
        .child(ui::scroll("decision-models", &picker.scroll, div().pr(px(12.)).children(list.iter().map(|m| {
            let id = m.id.clone();
            ui::list_row(SharedString::from(format!("dec-{}", id)), id == choice.model)
                .h_auto().py(px(5.)).flex_none().child(div().min_w(px(0.)).flex().flex_col()
                    .child(ui::mono(id.clone())).child(ui::help(price(&m.pricing))))
                .on_click(cx.listener(move |s, _, _, cx| { s.cfg.decision.model.clone_from(&id); cx.notify(); }))
        }))).h(px(204.)))
}

#[cfg(test)]
mod tests {
    use super::{price, tr};
    use serde_json::{json, Value};

    #[test]
    fn prices_are_per_million_but_extras_are_per_unit_and_unknown_is_not_free() {
        let free = tr("Gratuit", "Free");
        assert_eq!(price(&json!({"prompt":"0", "completion":0})), free);
        let paid = price(&json!({"prompt":"0.000000021","completion":"0.0000015","image":"0.003"}));
        assert!(paid.contains("0.021") && paid.contains("1.5") && paid.contains("0.003 USD/image"));
        assert!(price(&json!({"prompt":0,"completion":0,"request":"0.01"})).contains("0.01 USD/"));
        assert!(price(&json!({"prompt":-1,"completion":null})).contains('?'));
        assert_ne!(price(&Value::Null), free);
    }
}
