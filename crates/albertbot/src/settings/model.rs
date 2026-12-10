//! Page « Modèle » : fournisseurs compatibles OpenAI, clé API, effort de raisonnement.
use super::ui::{self, c, Kind};
use super::{field, field_on, input, line, set, tokio, unique_name, Settings};
use crate::config::Provider;
use crate::secrets;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use serde_json::Value;

/// Ajout rapide : nom, libellé, URL de base, variable d'environnement usuelle.
const PRESETS: [(&str, &str, &str, &str); 6] = [
    // Abonnement ChatGPT : pas de clé, la connexion est celle de `codex login`.
    ("chatgpt", "ChatGPT · abonnement", crate::codex::BASE_URL, ""),
    ("basalt", "basalt", "http://127.0.0.1:8080/v1", ""),
    ("ollama", "Ollama", "http://127.0.0.1:11434/v1", ""),
    ("openai", "OpenAI", "https://api.openai.com/v1", "OPENAI_API_KEY"),
    ("openrouter", "OpenRouter", "https://openrouter.ai/api/v1", "OPENROUTER_API_KEY"),
    ("groq", "Groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
];

const EFFORTS: [(&str, &str); 4] = [("", "Non envoyé"), ("low", "low"), ("medium", "medium"), ("high", "high")];

pub enum Lookup {
    Idle,
    Running,
    Done(Vec<String>),
    Failed(String),
}

pub struct Model {
    /// Fournisseur affiché (clé de `cfg.providers`).
    selected: String,
    name: Entity<InputState>,
    url: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    env: Entity<InputState>,
    /// Mis en cache : lire le gestionnaire d'identifiants à chaque rendu serait inutile.
    key_stored: bool,
    models: Lookup,
    /// Filtre de la liste des modèles.
    search: Entity<InputState>,
}

fn current(s: &mut Settings) -> Option<&mut Provider> {
    s.cfg.providers.get_mut(&s.model.selected)
}

impl Model {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        Self {
            selected: String::new(),
            // Renommer déplace une entrée de la table : on attend Entrée ou la sortie du champ.
            name: field_on(window, cx, "nom", line, |s, ev, v, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    rename(s, v, window, cx);
                }
            }),
            url: field(window, cx, "https://exemple.com/v1", line, |s, v| {
                if let Some(p) = current(s) {
                    p.base_url = v.trim().to_string();
                }
            }),
            model: field(window, cx, "identifiant du modèle", line, |s, v| {
                if let Some(p) = current(s) {
                    p.model = v.trim().to_string();
                }
            }),
            key: field_on(window, cx, "Coller la clé", |s| s.masked(true), |s, ev, _, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    store_key(s, false, window, cx);
                }
            }),
            env: field(window, cx, "OPENAI_API_KEY", line, |s, v| {
                if let Some(p) = current(s) {
                    p.api_key_env = v.trim().to_string();
                }
            }),
            key_stored: false,
            models: Lookup::Idle,
            search: field_on(window, cx, "Rechercher un modèle", line, |_, _, _, _, _| {}),
        }
    }
}

/// Affiche un fournisseur ; `None` = l'actif, sinon le premier.
pub fn select(s: &mut Settings, name: Option<String>, window: &mut Window, cx: &mut Context<Settings>) {
    let providers = &s.cfg.providers;
    let name = name
        .filter(|n| providers.contains_key(n))
        .or_else(|| providers.contains_key(&s.cfg.brain.provider).then(|| s.cfg.brain.provider.clone()))
        .or_else(|| providers.keys().next().cloned())
        .unwrap_or_default();
    let p = providers.get(&name).cloned().unwrap_or_default();
    s.model.selected = name.clone();
    s.model.key_stored = !name.is_empty() && secrets::stored(&name).is_some();
    s.model.models = Lookup::Idle;
    set(&s.model.name, name, window, cx);
    set(&s.model.url, p.base_url, window, cx);
    set(&s.model.model, p.model, window, cx);
    set(&s.model.env, p.api_key_env, window, cx);
    set(&s.model.key, "", window, cx);
    set(&s.model.search, "", window, cx);
}

fn rename(s: &mut Settings, new: &str, window: &mut Window, cx: &mut Context<Settings>) {
    let new = new.trim();
    let old = s.model.selected.clone();
    if old.is_empty() || new == old {
        return;
    }
    if new.is_empty() || s.cfg.providers.contains_key(new) {
        s.note = format!("Nom refusé : « {new} » est vide ou déjà pris.");
        set(&s.model.name, old, window, cx);
        return;
    }
    let p = s.cfg.providers.remove(&old).unwrap_or_default();
    s.cfg.providers.insert(new.to_string(), p);
    if s.cfg.brain.provider == old {
        s.cfg.brain.provider = new.to_string();
    }
    // La clé est rangée sous le nom du fournisseur : on la copie. L'ancienne
    // entrée reste, car le fichier n'est peut-être pas encore enregistré.
    if let Some(key) = secrets::stored(&old) {
        let _ = secrets::store(new, &key);
    }
    s.model.selected = new.to_string();
}

fn add(s: &mut Settings, base: &str, url: &str, env: &str, window: &mut Window, cx: &mut Context<Settings>) {
    let name = unique_name(&s.cfg.providers, base);
    let p = Provider { base_url: url.into(), model: String::new(), api_key_env: env.into() };
    s.cfg.providers.insert(name.clone(), p);
    select(s, Some(name), window, cx);
}

fn remove(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    s.cfg.providers.remove(&s.model.selected);
    // Sans fournisseur actif valide, AlbertBot ne démarrerait pas : on bascule sur un restant.
    if !s.cfg.providers.contains_key(&s.cfg.brain.provider) {
        s.cfg.brain.provider = s.cfg.providers.keys().next().cloned().unwrap_or_default();
    }
    select(s, None, window, cx);
}

/// Enregistre la clé saisie, ou l'efface. La valeur n'est jamais réaffichée.
fn store_key(s: &mut Settings, clear: bool, window: &mut Window, cx: &mut Context<Settings>) {
    let name = s.model.selected.clone();
    let key = if clear { String::new() } else { s.model.key.read(cx).value().trim().to_string() };
    if name.is_empty() || (!clear && key.is_empty()) {
        return;
    }
    s.note = match secrets::store(&name, &key) {
        Ok(()) if clear => "Clé effacée.".into(),
        Ok(()) => "Clé enregistrée dans le gestionnaire d'identifiants Windows.".into(),
        Err(e) => format!("La clé n'a pas pu être enregistrée : {e:#}"),
    };
    s.model.key_stored = secrets::stored(&name).is_some();
    set(&s.model.key, "", window, cx);
}

/// `GET {base_url}/models` au format OpenAI, avec la clé si elle existe.
fn list_models(s: &mut Settings, cx: &mut Context<Settings>) {
    let name = s.model.selected.clone();
    let Some(p) = s.cfg.providers.get(&name) else { return };
    let url = format!("{}/models", p.base_url.trim_end_matches('/'));
    let key = secrets::api_key(&name, &p.api_key_env);
    s.model.models = Lookup::Running;
    let job = tokio().spawn(async move {
        if crate::codex::is_codex(&url) {
            return crate::codex::models().await.map_err(|e| format!("{e:#}"));
        }
        let mut req = reqwest::Client::new().get(url).timeout(std::time::Duration::from_secs(20));
        if let Some(key) = key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(|e| e.without_url().to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status()));
        }
        let body: Value = resp.json().await.map_err(|e| e.without_url().to_string())?;
        Ok(model_ids(&body))
    });
    cx.spawn(async move |this, cx| {
        let result = job.await.unwrap_or_else(|e| Err(e.to_string()));
        let _ = this.update(cx, |s, cx| {
            // La sélection a pu changer pendant l'appel.
            if s.model.selected == name {
                s.model.models = match result {
                    Ok(ids) => Lookup::Done(ids),
                    Err(e) => Lookup::Failed(e),
                };
                cx.notify();
            }
        });
    })
    .detach();
}

/// Identifiants qui contiennent `query`, sans tenir compte de la casse.
fn filter<'a>(ids: &'a [String], query: &str) -> Vec<&'a String> {
    let q = query.trim().to_lowercase();
    ids.iter().filter(|id| id.to_lowercase().contains(&q)).collect()
}

/// Identifiants triés de `data[].id`.
fn model_ids(body: &Value) -> Vec<String> {
    let mut ids: Vec<String> = body["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(String::from))
        .collect();
    ids.sort();
    ids
}

pub fn render(s: &Settings, _window: &mut Window, cx: &mut Context<Settings>) -> Div {
    let list = div()
        .w(px(208.))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .children(s.cfg.providers.keys().map(|name| {
            let active = *name == s.cfg.brain.provider;
            let n = name.clone();
            ui::list_row(SharedString::from(format!("p-{name}")), *name == s.model.selected)
                .child(ui::dot(if active { GREEN } else { FAINT }))
                .child(div().flex_1().truncate().child(name.clone()))
                .when(active, |d| d.child(div().text_size(px(TEXT_CAPTION)).text_color(c(FAINT)).child("actif")))
                .on_click(cx.listener(move |this, _, window, cx| select(this, Some(n.clone()), window, cx)))
        }))
        .child(
            div().pt(px(8.)).child(ui::button("p-add", "Ajouter un fournisseur", Kind::Secondary).on_click(cx.listener(
                |this, _, window, cx| add(this, "fournisseur", "", "", window, cx),
            ))),
        )
        .child(div().pt(px(14.)).pb(px(4.)).child(ui::help("Ajout rapide")))
        .child(div().flex().flex_wrap().gap(px(6.)).children(PRESETS.iter().map(|&(base, text, url, env)| {
            ui::button(SharedString::from(format!("preset-{base}")), text, Kind::Secondary)
                .h(px(28.))
                .px(px(10.))
                .text_size(px(TEXT_META))
                .on_click(cx.listener(move |this, _, window, cx| add(this, base, url, env, window, cx)))
        })));

    let detail = if s.model.selected.is_empty() {
        div().child(ui::help("Ajoutez un fournisseur pour choisir le modèle d'AlbertBot."))
    } else {
        render_detail(s, cx)
    };

    let effort = ui::segmented(EFFORTS.iter().map(|&(value, text)| {
        ui::segment(SharedString::from(format!("effort-{text}")), text, s.cfg.brain.effort == value).on_click(
            cx.listener(move |this, _, _, cx| {
                this.cfg.brain.effort = value.to_string();
                cx.notify();
            }),
        )
    }));

    div()
        .child(ui::page_title("Modèle", "Fournisseur compatible OpenAI · clé API · raisonnement"))
        .child(
            div()
                .flex()
                .gap(px(28.))
                .py(px(18.))
                .border_t_1()
                .border_color(c(LINE))
                .child(list)
                .child(div().flex_1().min_w(px(0.)).child(detail)),
        )
        .child(
            ui::setting_row(
                "Effort de raisonnement",
                "Valeur de reasoning_effort. Non envoyé : le fournisseur garde son réglage.",
                effort,
            ),
        )
}

fn render_detail(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let m = &s.model;
    let active = m.selected == s.cfg.brain.provider;
    let use_it = if active {
        ui::status(GREEN, "Fournisseur actif").into_any_element()
    } else {
        ui::button("p-use", "Utiliser ce fournisseur", Kind::Secondary)
            .on_click(cx.listener(|this, _, _, cx| {
                this.cfg.brain.provider = this.model.selected.clone();
                cx.notify();
            }))
            .into_any_element()
    };

    let lookup = match &m.models {
        Lookup::Idle => None,
        Lookup::Running => Some(ui::status(BLUE, "Recherche des modèles…")),
        Lookup::Failed(e) => Some(ui::status(RED, format!("Liste indisponible · {e}"))),
        Lookup::Done(ids) if ids.is_empty() => Some(ui::status(AMBER, "Le fournisseur ne liste aucun modèle.")),
        Lookup::Done(_) => None,
    };
    let current_model = s.cfg.providers.get(&m.selected).map(|p| p.model.clone()).unwrap_or_default();
    let picker = match &m.models {
        Lookup::Done(ids) if !ids.is_empty() => {
            let shown = filter(ids, &m.search.read(cx).value());
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(input(&m.search, false))
                    .child(ui::help(format!("{} modèles sur {} · cliquez pour choisir", shown.len(), ids.len())))
                    .child(
                        div()
                            .id("models")
                            .max_h(px(220.))
                            .overflow_y_scroll()
                            .p(px(4.))
                            .rounded(px(RADIUS))
                            .border_1()
                            .border_color(c(LINE))
                            .children(shown.into_iter().map(|id| {
                                let pick = id.clone();
                                ui::list_row(SharedString::from(format!("m-{id}")), *id == current_model)
                                    .h(px(28.))
                                    .flex_none()
                                    .child(ui::mono(id.clone()).truncate())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        set(&this.model.model, pick.clone(), window, cx)
                                    }))
                            })),
                    ),
            )
        }
        _ => None,
    };
    let running = matches!(m.models, Lookup::Running);

    let key_status = if m.key_stored { ui::status(GREEN, "Clé enregistrée") } else { ui::status(FAINT, "Aucune clé enregistrée") };

    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(12.))
                .child(ui::block("Nom").flex_1().child(input(&m.name, false)))
                .child(div().h(px(CONTROL_H)).flex().items_center().child(use_it)),
        )
        .child(ui::block("URL de base").child(input(&m.url, true)))
        .child(
            ui::block("Modèle")
                .child(
                    div().flex().gap(px(8.)).child(div().flex_1().child(input(&m.model, true))).child(
                        ui::button("m-list", "Lister les modèles", Kind::Secondary).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if !running {
                                    list_models(this, cx);
                                    cx.notify();
                                }
                            },
                        )),
                    ),
                )
                .children(lookup)
                .children(picker),
        )
        .child(
            ui::block("Clé API")
                .child(key_status)
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(input(&m.key, false)))
                        .child(
                            ui::button("k-save", "Enregistrer la clé", Kind::Secondary)
                                .on_click(cx.listener(|this, _, window, cx| store_key(this, false, window, cx))),
                        )
                        .when(m.key_stored, |d| {
                            d.child(
                                ui::button("k-clear", "Effacer la clé", Kind::Danger)
                                    .on_click(cx.listener(|this, _, window, cx| store_key(this, true, window, cx))),
                            )
                        }),
                )
                .child(ui::help(
                    "Rangée dans le gestionnaire d'identifiants Windows, jamais dans albertbot.toml. Effet immédiat.",
                )),
        )
        .child(
            ui::block("Variable d'environnement de repli")
                .child(input(&m.env, true))
                .child(ui::help("Lue seulement si aucune clé n'est enregistrée. Vide : sans clé.")),
        )
        .child(div().child(
            ui::button("p-remove", "Supprimer le fournisseur", Kind::Danger)
                .on_click(cx.listener(|this, _, window, cx| remove(this, window, cx))),
        ))
}

#[cfg(test)]
mod tests {
    use super::{filter, model_ids};

    #[test]
    fn filter_ignores_case_and_matches_substrings() {
        let ids = ["GPT-4o".to_string(), "llama-3".to_string(), "gpt-5".to_string()];
        assert_eq!(filter(&ids, " gpt"), [&ids[0], &ids[2]]);
        assert_eq!(filter(&ids, "").len(), 3);
    }

    #[test]
    fn model_ids_are_sorted_and_skip_bad_entries() {
        let body = serde_json::json!({ "data": [{ "id": "b" }, { "object": "model" }, { "id": "a" }] });
        assert_eq!(model_ids(&body), ["a", "b"]);
        assert!(model_ids(&serde_json::json!({ "error": "x" })).is_empty());
    }
}
