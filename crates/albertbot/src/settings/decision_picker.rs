use super::{ui::{self, Kind}, Settings};
use crate::{config::DEFAULT_DECISION, decision::{self, Model}, i18n::tr};
use gpui::{prelude::*, *};
use serde_json::Value;

pub(super) struct Decisions {
    pub models: Option<Vec<Model>>,
    loading: bool,
    pub picker: super::choices::Picker,
}

impl Decisions {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self { models: None, loading: false, picker: super::choices::Picker::new(window, cx) }
    }
}

fn load(s: &mut Settings, cx: &mut Context<Settings>) {
    if s.decisions.loading { return; }
    s.decisions.loading = true;
    cx.notify();
    let job = crate::runtime().spawn(decision::catalog());
    cx.spawn(async move |this, cx| {
        let result = job.await.ok().flatten().unwrap_or_default();
        let _ = this.update(cx, |s, cx| {
            let decisions = &mut s.decisions;
            decisions.loading = false;
            decisions.models = Some(result);
            decisions.picker.open = true;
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
    let inactive = choice.provider.is_empty();
    let accounts = s.cfg.providers.iter().filter(|(name,p)| !name.is_empty() && p.openrouter());
    let mut page = div().child(ui::page_title(tr("Décision", "Decision"), tr(
        "OpenRouter · Chaque décision activée peut entraîner un appel facturé. En cas de doute ou d’échec, Albert conserve le comportement habituel.",
        "OpenRouter · Each enabled decision may incur a charge. If unsure or unavailable, Albert keeps the usual behavior.")));
    if accounts.clone().next().is_none() && inactive {
        return page.child(ui::section(tr("Configuration", "Configuration"), Some(tr(
            "Ajoutez OpenRouter et sa clé API dans Modèle, puis sélectionnez cette configuration ici.",
            "Add OpenRouter and its API key under Model, then select that configuration here."))));
    }
    let off = tr("Désactivé", "Off");
    let providers = std::iter::once(("", off, None)).chain(accounts.map(|(n,_)| (n.as_str(), n.as_str(), None)));
    page = page.child(ui::section(tr("Configuration OpenRouter", "OpenRouter configuration"), None)
        .child(super::choices::select("decision-account", None, &choice.provider, providers, |s, id, _, _| {
            if id.is_empty() || decision::key(&s.cfg, id).is_some() {
                s.cfg.decision.provider = id.to_owned();
                s.note.clear();
            } else {
                s.note = tr("Enregistrez une clé OpenRouter ou renseignez sa variable d’environnement.",
                    "Save an OpenRouter key or set its environment variable.").into();
            }
        }, cx)));
    let catalog = &s.decisions;
    let mut model = ui::section(tr("Modèle de décision", "Decision model"), None)
        .child(ui::mono(choice.model.clone()).min_w(px(0.)))
        .child(div().flex().flex_wrap().gap(px(6.))
            .child(ui::button("decision-list", if catalog.loading { tr("Chargement…", "Loading…") }
                else if catalog.picker.open { tr("Fermer", "Close") } else { tr("Modèles et tarifs", "Models and pricing") }, Kind::Secondary)
                .on_click(cx.listener(|s, _, w, cx| {
                    if s.decisions.picker.open { s.decisions.picker.close(w, cx); cx.notify(); }
                    else { load(s, cx); }
                })))
            .child(ui::button("decision-default", tr("Par défaut", "Default"), Kind::Secondary)
                .on_click(cx.listener(|s, _, w, cx| {
                    s.cfg.decision.model = DEFAULT_DECISION.into();
                    s.decisions.picker.close(w, cx);
                    cx.notify();
                }))));
    if let Some(list) = catalog.models.as_ref().filter(|_| catalog.picker.open) {
        if list.is_empty() {
            model = model.child(ui::help(tr("Catalogue indisponible. Réessayez.", "Catalog unavailable. Try again.")));
        } else {
            if !list.iter().any(|m| m.id == choice.model) {
                model = model.child(ui::help(tr("Modèle absent du catalogue.", "Model not listed.")));
            }
            model = model.child(ui::help(tr("Texte et image · USD par million de tokens · ? = tarif inconnu",
                "Text and image · USD per million tokens · ? = unknown price")))
                .child(super::choices::select("decision-models", Some(&catalog.picker), &choice.model,
                    list.iter().map(|m| (m.id.as_str(), m.id.as_str(), Some(price(&m.pricing)))),
                    |s, id, window, cx| {
                        s.cfg.decision.model = id.to_owned();
                        s.decisions.picker.close(window, cx);
                        s.page_focus.focus(window);
                    }, cx));
        }
    }
    page.child(model)
        .child(ui::setting_row(tr("Filtrer les demandes vocales", "Filter voice requests"), tr(
            "En mains libres, envoie la phrase finale et jusqu’à deux échanges récents. La touche de parole évite ce filtre.",
            "Sends the final hands-free transcript and up to two recent exchanges. Push-to-talk skips this filter."),
            ui::toggle("decision-speech", !inactive && choice.filter_speech, inactive, cx.listener(|s, v: &bool, _, cx| {
                s.cfg.decision.filter_speech = *v; cx.notify();
            }))))
        .child(ui::setting_row(tr("Décider de relancer l’écoute", "Decide whether to listen again"), tr(
            "Envoie la fin de la réponse d’Albert, même après un appui manuel. Si le sujet est clos, Albert revient en veille sans rouvrir le micro pour une réponse.",
            "Sends the end of Albert’s reply, even after push-to-talk. If the topic is closed, Albert returns to standby without listening for a reply."),
            ui::toggle("decision-follow", !inactive && choice.filter_follow_up, inactive, cx.listener(|s, v: &bool, _, cx| {
                s.cfg.decision.filter_follow_up = *v; cx.notify();
            }))))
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
