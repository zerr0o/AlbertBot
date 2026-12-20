//! Page « Modèle » : fournisseurs compatibles OpenAI, clé API, effort de raisonnement.
use super::ui::{self, c, Kind};
use super::{field, field_on, input, line, set, unique_name, Settings};
use crate::claude::ModelInfo;
use crate::config::Provider;
use crate::i18n::tr;
use crate::secrets;
use crate::theme::*;
use gpui::{prelude::*, *};
use gpui_component::input::{InputEvent, InputState};
use serde_json::Value;

/// Ajout rapide : nom, libellé FR, libellé EN, URL de base, variable d'environnement usuelle.
const PRESETS: [(&str, &str, &str, &str, &str); 7] = [
    // Abonnement ChatGPT : pas de clé, la connexion est celle de `codex login`.
    ("chatgpt", "ChatGPT · abonnement", "ChatGPT · subscription", crate::codex::BASE_URL, ""),
    // Abonnement Claude : pas de clé, la connexion est celle de `claude auth login`.
    ("claude", "Claude · abonnement", "Claude · subscription", crate::claude::BASE_URL, ""),
    ("basalt", "basalt", "basalt", "http://127.0.0.1:8080/v1", ""),
    ("ollama", "Ollama", "Ollama", "http://127.0.0.1:11434/v1", ""),
    ("openai", "OpenAI", "OpenAI", "https://api.openai.com/v1", "OPENAI_API_KEY"),
    ("openrouter", "OpenRouter", "OpenRouter", crate::config::OPENROUTER, "OPENROUTER_API_KEY"),
    ("groq", "Groq", "Groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
];

/// Abonnement sans clé API, reconnu à son URL de base réservée.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Plan {
    Codex,
    Claude,
}

fn plan(base_url: &str) -> Option<Plan> {
    if crate::codex::is_codex(base_url) {
        Some(Plan::Codex)
    } else if crate::claude::is_claude(base_url) {
        Some(Plan::Claude)
    } else {
        None
    }
}

/// `none` coupe le raisonnement (réponse vocale la plus rapide) sur les modèles
/// qui l'acceptent ; il n'est jamais choisi d'office.
pub const EFFORTS: [(&str, &str); 5] =
    [("", "Non envoyé"), ("none", "none"), ("low", "low"), ("medium", "medium"), ("high", "high")];

/// Libellé affiché d'un effort ; le texte FR de `EFFORTS` reste l'identifiant stable.
pub fn effort_text(text: &'static str) -> &'static str {
    if text == EFFORTS[0].1 { tr(text, "Not sent") } else { text }
}

pub enum Lookup {
    Idle,
    Running,
    /// `id` est transmis au fournisseur ; `label` n'est que l'affichage.
    Done(Vec<ModelInfo>),
    Failed(&'static str, Option<u16>),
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
    pub(super) picker: super::decision_picker::Picker,
    lookup_id: u64,
    results_scroll: ScrollHandle,
    /// Filtre de la liste des modèles.
    search: Entity<InputState>,
}

fn current(s: &mut Settings) -> Option<&mut Provider> {
    s.cfg.providers.get_mut(&s.model.selected)
}

/// Placeholders traduits : nom, URL, modèle, clé, recherche.
fn hints() -> [&'static str; 5] {
    [
        tr("nom", "name"),
        tr("https://exemple.com/v1", "https://example.com/v1"),
        tr("identifiant du modèle", "model ID"),
        tr("Coller la clé", "Paste the key"),
        tr("Rechercher un modèle", "Search models"),
    ]
}

impl Model {
    pub fn new(window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let [name, url, model, key, search] = hints();
        Self {
            selected: String::new(),
            // Renommer déplace une entrée de la table : on attend Entrée ou la sortie du champ.
            name: field_on(window, cx, name, line, |s, ev, v, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    rename(s, v, window, cx);
                }
            }),
            url: field(window, cx, url, line, |s, v| {
                if let Some(p) = current(s).filter(|p| p.base_url != v.trim()) {
                    p.base_url = v.trim().to_string();
                    if !p.openrouter() && s.cfg.decision.provider == s.model.selected { s.cfg.decision.provider.clear(); }
                    s.model.models = Lookup::Idle;
                }
            }),
            model: field(window, cx, model, line, |s, v| {
                if let Some(p) = current(s) {
                    p.model = v.trim().to_string();
                }
            }),
            key: field_on(window, cx, key, |s| s.masked(true), |s, ev, _, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    store_key(s, false, window, cx);
                }
            }),
            env: field(window, cx, "OPENAI_API_KEY", line, |s, v| {
                if let Some(p) = current(s).filter(|p| p.api_key_env != v.trim()) {
                    p.api_key_env = v.trim().to_string();
                    s.model.models = Lookup::Idle;
                }
            }),
            key_stored: false,
            models: Lookup::Idle,
            picker: Default::default(),
            lookup_id: 0,
            results_scroll: ScrollHandle::new(),
            search: field_on(window, cx, search, line, |s, ev, _, _, _| {
                if matches!(ev, InputEvent::Change) { s.model.results_scroll.set_offset(Point::default()); }
            }),
        }
    }
}

/// Réapplique les placeholders après un changement de langue.
pub fn placeholders(s: &Settings, window: &mut Window, cx: &mut App) {
    let m = &s.model;
    for (state, text) in [&m.name, &m.url, &m.model, &m.key, &m.search].into_iter().zip(hints()) {
        state.update(cx, |i, cx| i.set_placeholder(text, window, cx));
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
        s.note = crate::tr_fmt!("Nom refusé : « {new} » est vide ou déjà pris.", "Name rejected: \"{new}\" is empty or already used.");
        set(&s.model.name, old, window, cx);
        return;
    }
    let p = s.cfg.providers.remove(&old).unwrap_or_default();
    s.cfg.providers.insert(new.to_string(), p);
    if s.cfg.decision.provider == old { s.cfg.decision.provider = new.into(); }
    if s.cfg.brain.provider == old {
        s.cfg.brain.provider = new.to_string();
    }
    // La clé est rangée sous le nom du fournisseur : on la copie. L'ancienne
    // entrée reste, car le fichier n'est peut-être pas encore enregistré.
    if let Some(key) = secrets::stored(&old) {
        let _ = secrets::store(new, &key);
    }
    s.model.selected = new.to_string();
    s.model.models = Lookup::Idle;
}

fn add(s: &mut Settings, base: &str, url: &str, env: &str, window: &mut Window, cx: &mut Context<Settings>) {
    let name = unique_name(&s.cfg.providers, base);
    let p = Provider { base_url: url.into(), model: String::new(), api_key_env: env.into() };
    s.cfg.providers.insert(name.clone(), p);
    select(s, Some(name), window, cx);
}

fn remove(s: &mut Settings, window: &mut Window, cx: &mut Context<Settings>) {
    if s.cfg.decision.provider == s.model.selected { s.cfg.decision.provider.clear(); }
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
    s.note = super::store_secret(&name, &key);
    s.model.models = Lookup::Idle;
    s.model.key_stored = secrets::stored(&name).is_some();
    set(&s.model.key, "", window, cx);
}

/// `GET {base_url}/models` au format OpenAI, avec la clé si elle existe.
fn list_models(s: &mut Settings, cx: &mut Context<Settings>) {
    let name = s.model.selected.clone();
    let Some(p) = s.cfg.providers.get(&name) else { return };
    let subscription = plan(&p.base_url);
    let url = format!("{}/models", p.base_url.trim_end_matches('/'));
    let key = if subscription.is_some() { None } else { secrets::api_key(&name, &p.api_key_env) };
    s.model.lookup_id += 1;
    let lookup_id = s.model.lookup_id;
    s.model.models = Lookup::Running;
    let job = crate::runtime().spawn(async move {
        // Abonnements : la session de la CLI officielle, jamais de requête HTTP ici.
        match subscription {
            Some(Plan::Codex) => return crate::codex::models().await.map(listed),
            Some(Plan::Claude) => return crate::claude::models().await,
            None => {}
        }
        let mut req = reqwest::Client::new().get(url).timeout(std::time::Duration::from_secs(20));
        if let Some(key) = key {
            req = req.bearer_auth(key);
        }
        let body: Value = req.send().await?.error_for_status()?.json().await?;
        Ok(listed(model_ids(&body)))
    });
    cx.spawn(async move |this, cx| {
        let result = job.await.unwrap_or_else(|e| Err(e.into()));
        let _ = this.update(cx, |s, cx| {
            // Le fournisseur, l’adresse ou la clé peuvent avoir changé entre-temps.
            if s.model.lookup_id == lookup_id && matches!(s.model.models, Lookup::Running) {
                s.model.models = match result {
                    Ok(models) => Lookup::Done(models),
                    Err(e) => {
                        let failure = crate::llm::failure(&e);
                        Lookup::Failed(failure.code, failure.status)
                    }
                };
                cx.notify();
            }
        });
    })
    .detach();
}

/// Ce que l'on sait du modèle, sans appeler le fournisseur : seule la liste
/// demandée par l'utilisateur sert de preuve, et elle ne vaut pas un essai de réponse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Proof {
    Missing,
    InvalidUrl,
    Unverified,
    Listed,
    Absent,
    Failed,
}

fn proof_of(model: &str, lookup: &Lookup) -> Proof {
    let model = model.trim();
    match lookup {
        _ if model.is_empty() => Proof::Missing,
        Lookup::Done(ids) if ids.is_empty() => Proof::Unverified,
        Lookup::Done(ids) if ids.iter().any(|m| m.id == model) => Proof::Listed,
        Lookup::Done(_) => Proof::Absent,
        Lookup::Failed(..) => Proof::Failed,
        _ => Proof::Unverified,
    }
}

fn provider_proof(p: Option<&Provider>, lookup: &Lookup) -> Proof {
    let Some(p) = p else { return Proof::Missing };
    // L'adresse réservée de Claude Code n'est pas HTTP : la CLI fait la connexion.
    if !crate::claude::is_claude(&p.base_url) && !reqwest::Url::parse(p.base_url.trim()).is_ok_and(|url|
        matches!(url.scheme(), "http" | "https") && url.host().is_some() && url.fragment().is_none() && url.query().is_none()
    ) { return Proof::InvalidUrl; }
    proof_of(&p.model, lookup)
}

/// Ne pas contacter le fournisseur pour valider la saisie. Seule sa propre
/// liste, si l’utilisateur l’a demandée, peut confirmer la présence du modèle.
pub fn proof(s: &Settings) -> Proof {
    let lookup = if s.model.selected == s.cfg.brain.provider { &s.model.models } else { &Lookup::Idle };
    provider_proof(s.cfg.provider(), lookup)
}

/// Couleur et phrase courte d'un état.
pub fn proof_text(p: Proof) -> (u32, &'static str) {
    match p {
        Proof::Missing => (AMBER, tr("Aucun modèle choisi", "No model chosen")),
        Proof::InvalidUrl => (AMBER, tr("URL de base incorrecte", "Invalid base URL")),
        Proof::Unverified => (MUTED, tr("Configuré · à essayer", "Configured · try it")),
        Proof::Listed => (GREEN, tr("Trouvé dans la liste du fournisseur", "Found in the provider's list")),
        Proof::Absent => (AMBER, tr("Absent de la liste du fournisseur", "Not in the provider's list")),
        Proof::Failed => (RED, tr("Vérification impossible", "Check failed")),
    }
}

/// Action conseillée, toujours depuis la configuration existante.
fn proof_hint(p: Proof, subscription: Option<Plan>) -> &'static str {
    match p {
        Proof::Missing => tr("Saisissez l'identifiant ou cliquez « Lister les modèles » pour le choisir.", "Type the ID or click \"List models\" to choose it."),
        Proof::InvalidUrl => tr("Saisissez une adresse HTTP ou HTTPS sans paramètres ni fragment.", "Enter an HTTP or HTTPS address without a query or fragment."),
        Proof::Unverified => tr("La liste est facultative. Appliquez les réglages, puis posez une question pour tester la réponse.", "Listing models is optional. Apply the settings, then ask a question to test the response."),
        Proof::Listed => tr("Le fournisseur répond et connaît ce modèle. La première réponse d'AlbertBot reste le vrai test.", "The provider answers and knows this model. AlbertBot's first answer is still the real test."),
        Proof::Absent => tr("Corrigez l'identifiant ou choisissez-le dans la liste, puis cliquez « Réessayer ».", "Fix the ID or choose it in the list, then click \"Retry\"."),
        Proof::Failed if subscription == Some(Plan::Codex) => tr("Vérifiez la session Codex ou choisissez un autre fournisseur.", "Check your Codex session or choose a different provider."),
        // La cause précise est déjà affichée par `llm::failure_message` : ne pas la répéter.
        Proof::Failed if subscription == Some(Plan::Claude) => tr(
            "Suivez l'indication ci-dessus, puis cliquez « Réessayer », ou choisissez un autre fournisseur.",
            "Follow the message above, then click \"Retry\", or choose a different provider.",
        ),
        Proof::Failed => tr("Vérifiez l'URL de base et la clé, puis cliquez « Réessayer ».", "Check the base URL and the key, then click \"Retry\"."),
    }
}

/// Modèles dont l'identifiant ou le libellé contient `query`, sans tenir compte de la casse.
fn filter<'a>(models: &'a [ModelInfo], query: &str) -> Vec<&'a ModelInfo> {
    let q = query.trim().to_lowercase();
    models.iter().filter(|m| m.id.to_lowercase().contains(&q) || m.label.to_lowercase().contains(&q)).collect()
}

/// Liste sans libellé propre : l'identifiant sert de libellé.
fn listed(ids: Vec<String>) -> Vec<ModelInfo> {
    ids.into_iter().map(|id| ModelInfo { label: id.clone(), id }).collect()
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
        .when(!s.compact, |d| d.w(px(208.)))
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
                .when(active, |d| d.child(div().text_size(px(TEXT_CAPTION)).text_color(c(FAINT)).child(tr("actif", "active"))))
                .on_click(cx.listener(move |this, _, window, cx| select(this, Some(n.clone()), window, cx)))
        }))
        .child(
            div().pt(px(8.)).child(ui::button("p-add", tr("Ajouter un fournisseur", "Add provider"), Kind::Secondary).on_click(cx.listener(
                |this, e: &ClickEvent, window, cx| {
                    if e.click_count() == 1 { add(this, "fournisseur", "", "", window, cx); }
                },
            ))),
        )
        .child(div().pt(px(14.)).pb(px(4.)).child(ui::help(tr("Ajout rapide", "Quick add"))))
        .child(div().flex().flex_wrap().gap(px(6.)).children(PRESETS.iter().map(|&(base, fr, en, url, env)| {
            ui::button(SharedString::from(format!("preset-{base}")), tr(fr, en), Kind::Secondary)
                .h(px(28.))
                .px(px(10.))
                .text_size(px(TEXT_META))
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    if e.click_count() == 1 { add(this, base, url, env, window, cx); }
                }))
        })));

    let detail = if s.model.selected.is_empty() {
        div().child(ui::help(tr("Ajoutez un fournisseur pour choisir le modèle d'AlbertBot.", "Add a provider to choose AlbertBot's model.")))
    } else {
        render_detail(s, cx)
    };

    let effort = ui::segmented(EFFORTS.iter().map(|&(value, text)| {
        ui::segment(SharedString::from(format!("effort-{text}")), effort_text(text), s.cfg.brain.effort == value).flex_grow().on_click(
            cx.listener(move |this, _, _, cx| {
                this.cfg.brain.effort = value.to_string();
                cx.notify();
            }),
        )
    }));

    div()
        .child(ui::page_title(tr("Modèle", "Model"), tr("Fournisseur compatible OpenAI · clé API · raisonnement", "OpenAI-compatible provider · API key · reasoning")))
        .child(
            div()
                .flex()
                .when(s.compact, |d| d.flex_col())
                .gap(px(20.))
                .py(px(18.))
                .border_t_1()
                .border_color(c(LINE))
                .child(list)
                .child(div().when(!s.compact, |d| d.flex_1()).min_w(px(0.)).child(detail)),
        )
        .child(
            ui::section(
                tr("Effort de raisonnement", "Reasoning effort"),
                Some(tr(
                    "« Non envoyé » laisse le fournisseur décider. « none » désactive le raisonnement si le modèle le permet.",
                    "\"Not sent\" lets the provider decide. \"none\" turns off reasoning if the model supports it.",
                )),
            ).child(effort.w_full().flex_wrap()),
        )
        .child(super::decision_picker::render(s, cx))
}

fn render_detail(s: &Settings, cx: &mut Context<Settings>) -> Div {
    let m = &s.model;
    let active = m.selected == s.cfg.brain.provider;
    let subscription = s.cfg.providers.get(&m.selected).and_then(|p| plan(&p.base_url));
    let use_it = if active {
        ui::status(GREEN, tr("Fournisseur actif", "Active provider")).into_any_element()
    } else {
        ui::button("p-use", tr("Utiliser ce fournisseur", "Use this provider"), Kind::Secondary)
            .on_click(cx.listener(|this, _, _, cx| {
                this.cfg.brain.provider = this.model.selected.clone();
                cx.notify();
            }))
            .into_any_element()
    };

    let lookup = match &m.models {
        Lookup::Idle => None,
        Lookup::Running => Some(ui::status(BLUE, tr("Recherche des modèles…", "Searching for models…"))),
        Lookup::Failed(code, status) => {
            let reason = match status {
                Some(n) => format!("HTTP {n}"),
                None => crate::llm::failure_message(code).1.to_owned(),
            };
            Some(ui::status(RED, crate::tr_fmt!("Liste indisponible · {reason}", "List unavailable · {reason}")))
        }
        Lookup::Done(ids) if ids.is_empty() => Some(ui::status(AMBER, tr("Le fournisseur ne liste aucun modèle.", "The provider lists no models."))),
        Lookup::Done(_) => None,
    };
    let current_model = s.cfg.providers.get(&m.selected).map(|p| p.model.clone()).unwrap_or_default();
    let picker = match &m.models {
        Lookup::Done(ids) if !ids.is_empty() => {
            let shown = filter(ids, &m.search.read(cx).value());
            let results_height = (10. + 28. * shown.len() as f32).min(220.);
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(input(&m.search, false))
                    .child(ui::help(crate::tr_fmt!(
                        "{} modèles sur {} · cliquez pour choisir",
                        "{} of {} models · click to choose",
                        shown.len(),
                        ids.len()
                    )))
                    .child(
                        ui::scroll("models", &m.results_scroll,
                            div().p(px(4.)).pr(px(12.)).children(shown.into_iter().map(|m| {
                                let pick = m.id.clone();
                                // Libellé et identifiant entiers : la version ne doit jamais être coupée.
                                ui::list_row(SharedString::from(format!("m-{}", m.id)), m.id == current_model)
                                    .h_auto()
                                    .min_h(px(28.))
                                    .py(px(4.))
                                    .flex_none()
                                    .child(
                                        div().flex_1().min_w(px(0.)).flex().flex_wrap().gap_x(px(8.))
                                            .child(m.label.clone())
                                            .when(m.label != m.id, |d| d.child(ui::mono(m.id.clone()).text_color(c(FAINT)))),
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        set(&this.model.model, pick.clone(), window, cx)
                                    }))
                            })),
                        ).h(px(results_height)).rounded(px(RADIUS)).border_1().border_color(c(LINE)),
                    ),
            )
        }
        _ => None,
    };
    let running = matches!(m.models, Lookup::Running);
    let checked = provider_proof(s.cfg.providers.get(&m.selected), &m.models);
    let (color, word) = proof_text(checked);
    let list_label = if matches!(m.models, Lookup::Idle | Lookup::Running) { tr("Lister les modèles", "List models") } else { tr("Réessayer", "Retry") };


    div()
        .flex()
        .flex_col()
        .gap(px(18.))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(12.))
                .child(ui::block(tr("Nom", "Name")).flex_1().child(input(&m.name, false)))
                .child(div().h(px(CONTROL_H)).flex().items_center().child(use_it)),
        )
        .child(ui::base_url(input(&m.url, true)))
        .child(
            ui::block(tr("Modèle", "Model"))
                .child(
                    div().flex().gap(px(8.)).child(input(&m.model, true).flex_1().min_w(px(0.))).child(
                        ui::button("m-list", list_label, Kind::Secondary).on_click(cx.listener(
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
                .child(div().flex().flex_col().gap(px(4.)).child(ui::status(color, word)).child(ui::help(proof_hint(checked, subscription))))
                .children(picker),
        )
        .children(subscription.map(|p| ui::help(plan_help(p))))
        // Une ancienne clé ne sert pas à l’abonnement, mais reste effaçable.
        .when(subscription.is_some() && m.key_stored, |d| d.child(
            ui::button("remove-unused-key", tr("Effacer la clé inutilisée", "Remove unused key"), Kind::Danger)
                .on_click(cx.listener(|this, _, window, cx| store_key(this, true, window, cx))),
        ))
        .when(subscription.is_none(), |d| d
            .child(super::key_block(cx, &m.key, m.key_stored, "k", store_key))
            .child(
                ui::block(tr("Variable d'environnement de repli", "Fallback environment variable"))
                    .child(input(&m.env, true))
                    .child(ui::help(tr(
                        "Lue seulement si aucune clé n'est enregistrée. Vide : sans clé.",
                        "Read only if no key is stored. Empty: no key.",
                    ))),
            ))
        .child(div().child(
            ui::button("p-remove", tr("Supprimer le fournisseur", "Remove provider"), Kind::Danger)
                .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                    if e.click_count() != 1 { return; }
                    this.page_focus.focus(window);
                    remove(this, window, cx);
                })),
        ))
}

/// Conditions d'un abonnement, sans promettre la disponibilité d'un modèle.
fn plan_help(p: Plan) -> &'static str {
    match p {
        Plan::Codex => tr(
            "Cet abonnement nécessite une session Codex déjà ouverte, pas de clé API. Sinon, choisissez un autre fournisseur et cliquez sur « Utiliser ce fournisseur ».",
            "This subscription requires an existing Codex session, not an API key. Otherwise choose another provider and click “Use this provider”.",
        ),
        Plan::Claude => tr(
            "Cet abonnement passe par la commande Claude Code (CLI), pas par l'application Claude Desktop ni par une clé API. Si la CLI est déjà connectée, rien à installer. Sinon, connectez-vous hors d'AlbertBot avec « claude auth login ». Les réponses consomment le quota de votre abonnement Claude. La liste montre les versions et alias fournis par la CLI. Gardez l'URL réservée claude-code://local.",
            "This subscription uses the Claude Code command (CLI), not the Claude Desktop app or an API key. If the CLI is already signed in, there is nothing to install. Otherwise, sign in outside AlbertBot with “claude auth login”. Answers use your Claude subscription quota. The list shows the versions and aliases given by the CLI. Keep the reserved URL claude-code://local.",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::{filter, listed, model_ids, proof_of, Lookup, ModelInfo, Plan, Proof};

    #[test]
    fn subscription_check_does_not_ask_for_a_key() {
        use crate::config::{Config, TEST_CONFIG};
        use crate::i18n::Language;
        let lookup = Lookup::Failed("not_configured", None);
        assert_eq!(proof_of("model", &lookup), Proof::Failed);
        for (language, key) in [(Language::Fr, "clé"), (Language::En, "key")] {
            let cfg = Config { language, ..Default::default() };
            TEST_CONFIG.sync_scope(cfg.into(), || {
                let hint = super::proof_hint(Proof::Failed, Some(Plan::Codex));
                assert!(hint.contains("Codex") && !hint.contains(key));
                // La cause vient de `llm::failure_message` : l'indice ne la répète pas.
                let hint = super::proof_hint(Proof::Failed, Some(Plan::Claude));
                assert!(!hint.contains("claude auth") && !hint.contains("install") && !hint.contains(key), "{hint}");
                assert!(super::proof_hint(Proof::Failed, None).contains(key));
            });
        }
    }

    #[test]
    fn claude_preset_uses_the_reserved_url_and_explains_the_plan() {
        use super::{plan, plan_help, provider_proof, Provider, PRESETS};
        use crate::config::{Config, TEST_CONFIG};
        use crate::i18n::Language;
        let url = crate::claude::BASE_URL;
        assert!(PRESETS.iter().any(|&(base, _, en, u, env)| base == "claude" && en == "Claude · subscription" && u == url && env.is_empty()));
        assert_eq!(plan(url), Some(Plan::Claude));
        assert_eq!(plan(crate::codex::BASE_URL), Some(Plan::Codex));
        assert_eq!(plan("https://api.anthropic.com/v1"), None);
        let p = Provider { base_url: url.into(), model: "sonnet".into(), ..Default::default() };
        assert_eq!(provider_proof(Some(&p), &Lookup::Idle), Proof::Unverified);
        for (language, words) in [
            (Language::Fr, ["claude auth login", "Claude Desktop", "rien à installer", "quota", "alias", "claude-code://local", "clé"]),
            (Language::En, ["claude auth login", "Claude Desktop", "nothing to install", "quota", "aliases", "claude-code://local", "key"]),
        ] {
            let cfg = Config { language, ..Default::default() };
            TEST_CONFIG.sync_scope(cfg.into(), || {
                let help = plan_help(Plan::Claude);
                assert!(words.iter().all(|w| help.contains(w)), "{help}");
            });
        }
    }

    #[test]
    fn configuration_requires_a_model_and_a_valid_base_url_but_not_a_listing() {
        use super::{Provider, provider_proof};
        let mut p = Provider { model: "local-test".into(), ..Default::default() };
        assert_eq!(provider_proof(None, &Lookup::Idle), Proof::Missing);
        for base in ["", "broken", "file:///x", "http://", "http://127.0.0.1/v1#bad"] {
            p.base_url = base.into();
            assert_eq!(provider_proof(Some(&p), &Lookup::Idle), Proof::InvalidUrl);
        }
        p.base_url = "http://127.0.0.1:8080/v1".into();
        assert_eq!(provider_proof(Some(&p), &Lookup::Idle), Proof::Unverified);
        assert_eq!(provider_proof(Some(&p), &Lookup::Done(vec![])), Proof::Unverified);
        assert_eq!(provider_proof(Some(&p), &Lookup::Failed("auth", None)), Proof::Failed);
        p.model.clear();
        assert_eq!(provider_proof(Some(&p), &Lookup::Idle), Proof::Missing);
    }

    #[test]
    fn a_named_model_is_not_a_tested_one() {
        let ids = |v: &[&str]| Lookup::Done(listed(v.iter().map(|s| s.to_string()).collect()));
        assert_eq!(proof_of(" ", &ids(&["gpt"])), Proof::Missing);
        assert_eq!(proof_of("gpt", &Lookup::Idle), Proof::Unverified);
        assert_eq!(proof_of("gpt", &Lookup::Running), Proof::Unverified);
        assert_eq!(proof_of(" gpt ", &ids(&["gpt"])), Proof::Listed);
        assert_eq!(proof_of("gpt", &ids(&[])), Proof::Unverified);
        assert_eq!(proof_of("gpt", &ids(&["llama"])), Proof::Absent);
        assert_eq!(proof_of("gpt", &Lookup::Failed("auth", Some(401))), Proof::Failed);
        // Seul l'identifiant transmis compte, jamais le libellé affiché.
        let labeled = |id: &str, label: &str| Lookup::Done(vec![ModelInfo { id: id.into(), label: label.into() }]);
        assert_eq!(proof_of("claude-x-1", &labeled("claude-x-1", "Claude X 1.5")), Proof::Listed);
        assert_eq!(proof_of("Claude X 1.5", &labeled("claude-x-1", "Claude X 1.5")), Proof::Absent);
        assert_eq!(proof_of("sonnet", &labeled("sonnet", "sonnet")), Proof::Listed);
    }

    #[test]
    fn filter_ignores_case_and_matches_ids_and_labels() {
        let ids = listed(vec!["GPT-4o".into(), "llama-3".into(), "gpt-5".into()]);
        assert_eq!(ids[0], ModelInfo { id: "GPT-4o".into(), label: "GPT-4o".into() });
        assert_eq!(filter(&ids, " gpt"), [&ids[0], &ids[2]]);
        assert_eq!(filter(&ids, "").len(), 3);
        // Libellé fourni (avec sa version) et alias restent trouvables et intacts.
        let claude = vec![
            ModelInfo { id: "claude-x-1".into(), label: "Claude X 1.5".into() },
            ModelInfo { id: "opus".into(), label: "opus".into() },
        ];
        assert_eq!(filter(&claude, "x 1.5"), [&claude[0]]);
        assert_eq!(filter(&claude, "CLAUDE-X"), [&claude[0]]);
        assert_eq!(filter(&claude, "opus"), [&claude[1]]);
        assert_eq!(filter(&claude, "1.5")[0].label, "Claude X 1.5");
    }

    #[test]
    fn model_ids_are_sorted_and_skip_bad_entries() {
        let body = serde_json::json!({ "data": [{ "id": "b" }, { "object": "model" }, { "id": "a" }] });
        assert_eq!(model_ids(&body), ["a", "b"]);
        assert!(model_ids(&serde_json::json!({ "error": "x" })).is_empty());
    }
}
