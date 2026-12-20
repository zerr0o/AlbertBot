use super::{ui::{self, Kind}, Settings};
use crate::{config::{Decision, DEFAULT_DECISION}, decision::{self, Model}, i18n::tr};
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
        "OpenRouter · Chaque décision activée peut entraîner un appel facturé. Les décisions compatibles sont regroupées. Sauf pour la validation des notes, Albert garde le comportement habituel en cas de doute ou d’échec.",
        "OpenRouter · Each enabled decision may incur a charge. Compatible checks are grouped. Except for note validation, uncertainty or failure keeps the usual behavior.")));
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
    page = page.child(model).child(ui::section(tr("Décisions", "Decisions"), Some(tr(
        "Chaque option envoie à OpenRouter seulement ce qui est indiqué. Les nouvelles options sont désactivées par défaut. La touche de parole évite le filtre vocal et l’attente de fin de phrase ; les options de sujet, de longueur et d’outils, si elles sont activées, peuvent aussi envoyer une demande manuelle explicite.",
        "Each option sends OpenRouter only what is stated. New options are off by default. Push-to-talk skips the voice filter and the unfinished-sentence check; the topic, length and tool options, when on, may also send an explicit manual request."))));
    let mut shown = choice.clone();
    for (id, title, about, flag) in options() {
        page = page.child(ui::setting_row(title, about,
            ui::toggle(id, !inactive && *flag(&mut shown), inactive, cx.listener(move |s, v: &bool, _, cx| {
                *flag(&mut s.cfg.decision) = *v; cx.notify();
            }))));
    }
    page
}

type Flag = fn(&mut Decision) -> &mut bool;

/// Interrupteurs de la page, dans l’ordre d’affichage. Chaque aide dit ce qui est envoyé.
fn options() -> [(&'static str, &'static str, &'static str, Flag); 9] {
    [
        ("decision-speech", tr("Filtrer les demandes vocales", "Filter voice requests"), tr(
            "En mains libres, envoie la phrase finale et jusqu’à deux échanges récents. La touche de parole évite ce filtre.",
            "Sends the final hands-free transcript and up to two recent exchanges. Push-to-talk skips this filter."),
            |d| &mut d.filter_speech),
        ("decision-follow", tr("Décider de relancer l’écoute", "Decide whether to listen again"), tr(
            "Envoie la fin de la réponse d’Albert, même après un appui manuel. Si le sujet est clos, Albert revient en veille sans rouvrir le micro pour une réponse.",
            "Sends the end of Albert’s reply, even after push-to-talk. If the topic is closed, Albert returns to standby without listening for a reply."),
            |d| &mut d.filter_follow_up),
        ("decision-incomplete", tr("Attendre la fin d’une phrase", "Wait for unfinished sentences"), tr(
            "Mains libres seulement. Envoie la phrase transcrite après une pause ; si la phrase semble inachevée, Albert écoute encore un court instant. La touche de parole évite ce contrôle.",
            "Hands-free only. Sends the transcribed phrase after a pause; if the sentence seems unfinished, Albert listens a little longer. Push-to-talk skips this check."),
            |d| &mut d.incomplete),
        ("decision-topic", tr("Détecter un nouveau sujet", "Detect a new topic"), tr(
            "Envoie la demande, même manuelle, et jusqu’à deux échanges récents. Pour un nouveau sujet, Albert n’ajoute pas les tours précédents.",
            "Sends the request, even a manual one, and up to two recent exchanges. For a new topic, Albert leaves out earlier turns."),
            |d| &mut d.topic),
        ("decision-length", tr("Adapter la longueur des réponses", "Adapt reply length"), tr(
            "Envoie la demande, même manuelle, pour choisir une réponse brève ou détaillée.",
            "Sends the request, even a manual one, to choose a short or detailed reply."),
            |d| &mut d.length),
        ("decision-tools", tr("Choisir les outils utiles", "Select useful tools"), tr(
            "Envoie la demande, même manuelle, et les noms des outils disponibles. Un outil écarté reste récupérable à la demande.",
            "Sends the request, even a manual one, and the names of available tools. A skipped tool can still be recovered on demand."),
            |d| &mut d.tools),
        ("decision-memory", tr("Valider une note de projet", "Confirm a project note"), tr(
            "Envoie uniquement la note de projet que vous proposez. Sans validation claire, même en cas de panne, la note n’est pas écrite.",
            "Sends only the project note you propose. Without clear approval, even on failure, the note is not saved."),
            |d| &mut d.memory),
        ("decision-methods", tr("Proposer d’enregistrer une méthode", "Suggest saving a method"), tr(
            "Après une action réussie, envoie un extrait filtré de la demande et du résultat. Albert peut suggérer une méthode, sans l’enregistrer.",
            "After a successful action, sends filtered excerpts of the request and result. Albert may suggest a method without saving it."),
            |d| &mut d.methods),
        ("decision-vision", tr("Vérifier une fenêtre par image", "Check a window by image"), tr(
            "Envoie la demande et une capture déjà autorisée à OpenRouter, destinataire distinct du modèle principal. Tout ce qui est visible peut être transmis. Pas de nouvelle capture.",
            "Sends the request and an already approved screenshot to OpenRouter, a separate destination from the main model. Anything visible may be shared. No new capture."),
            |d| &mut d.vision),
    ]
}

#[cfg(test)]
mod tests {
    use super::{options, price, tr};
    use crate::config::Decision;
    use serde_json::{json, Value};

    #[test]
    fn each_switch_has_its_own_flag_id_and_title() {
        let none = Decision { filter_speech: false, ..Default::default() };
        let list = options();
        let mut seen = Vec::new();
        for (id, title, about, flag) in list {
            let mut d = none.clone();
            *flag(&mut d) = true;
            assert!(d.enabled() && !seen.contains(&d) && !about.is_empty(), "{id}");
            assert_eq!(list.iter().filter(|o| o.0 == id || o.1 == title).count(), 1);
            seen.push(d);
        }
        assert_eq!(seen.len(), 9);
    }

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
