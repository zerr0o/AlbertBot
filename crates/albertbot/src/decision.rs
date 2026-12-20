//! API Decisions d'OpenRouter. Ni conversation, ni outils, ni seuil métier ici.
use crate::config::{Config, OPENROUTER};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};

pub(crate) type Questions = BTreeMap<String, String>;
pub(crate) type Answers = BTreeMap<String, f64>;

fn http() -> Option<reqwest::Client> {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().ok()
}

async fn read(request: reqwest::RequestBuilder, limit: usize) -> Option<Value> {
    let mut response = request.send().await.ok()?;
    if !response.status().is_success() { return None; }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > limit - data.len() { return None; }
        data.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&data).ok()
}

pub(crate) fn key(cfg: &Config, name: &str) -> Option<String> {
    if name.is_empty() { return None; }
    let provider = cfg.providers.get(name).filter(|p| p.openrouter())?;
    crate::secrets::api_key(name, &provider.api_key_env).filter(|k| !k.trim().is_empty())
}

#[derive(Clone)]
pub(crate) struct Client {
    http: reqwest::Client,
    url: String,
    #[cfg(test)]
    mock: bool,
}

impl Client {
    pub(crate) fn new(cfg: &Config) -> Option<Self> {
        if cfg.decision.provider.is_empty() || !cfg.decision.enabled() { return None; }
        Some(Self { http: http()?, url: format!("{OPENROUTER}/decisions"), #[cfg(test)] mock: false })
    }

    #[cfg(test)]
    pub(crate) fn simulated(mock: &crate::llm::MockProvider) -> Self {
        Self { http: reqwest::Client::builder().no_proxy().build().unwrap(), url: mock.decision_url(), mock: true }
    }

    /// Probabilité de « oui » à une question binaire. Aucune valeur par défaut en cas de refus.
    pub(crate) async fn probability(&self, cfg: &Config, state: impl serde::Serialize, question: &str, budget: Duration) -> Option<f64> {
        self.probabilities(cfg, state, &Questions::from([("check".into(), question.into())]), budget).await?.get("check").copied()
    }

    /// Un seul aller-retour ; une réponse absente, invalide ou refusée n'annule pas les autres.
    pub(crate) async fn probabilities(&self, cfg: &Config, state: impl serde::Serialize, questions: &Questions,
        budget: Duration) -> Option<Answers> {
        if questions.is_empty() { return None; }
        let choice = &cfg.decision;
        if !valid_id(&choice.model) { return None; }
        // Relire la clé : son effacement dans le coffre est immédiat, même avant Appliquer.
        #[cfg(test)]
        let token: String = if self.mock { "mock-token".into() } else { return None };
        #[cfg(not(test))]
        let token = key(cfg, &choice.provider)?;
        let items: serde_json::Map<_, _> = questions.iter().map(|(name, instruction)|
            (name.clone(), json!({"type":"noul", "instructions":instruction}))).collect();
        let request = self.http.post(&self.url).bearer_auth(token).timeout(budget).json(&json!({
            "model": choice.model, "state": state, "questions": items
        }));
        let body = read(request, 32 * 1024).await?;
        if !body["error"].is_null() { return None; }
        let answers = body["answers"].as_object()?;
        Some(questions.keys().filter_map(|name| {
            let answer = answers.get(name)?;
            if answer["type"] != "noul" { return None; }
            let p = answer["noul"].as_f64().filter(|p| (0.0..=1.0).contains(p))?;
            Some((name.clone(), p))
        }).collect())
    }
}

fn valid_id(id: &str) -> bool {
    id.len() <= 160 && id.split_once('/').is_some_and(|(a,b)| !a.is_empty() && !b.is_empty())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_:~./".contains(&b))
}

pub(crate) struct Model {
    pub id: String,
    pub pricing: Value,
}

/// Catalogue public à la demande : aucune clé et aucun contenu utilisateur.
pub(crate) async fn catalog() -> Option<Vec<Model>> {
    let request = http()?.get(format!("{OPENROUTER}/models?output_modalities=decisions"))
        .timeout(Duration::from_secs(12));
    models(&read(request, 4 * 1024 * 1024).await?)
}

fn models(body: &Value) -> Option<Vec<Model>> {
    let mut list: Vec<_> = body["data"].as_array()?.iter().filter_map(|m| {
        let id = m["id"].as_str()?;
        let a = &m["architecture"];
        let has = |v: &Value, s: &str| v.as_array().is_some_and(|xs| xs.iter().any(|x| x == s));
        if !valid_id(id) || !has(&a["output_modalities"], "decisions")
            || !has(&a["input_modalities"], "text") || !has(&a["input_modalities"], "image")
            || !has(&m["endpoints"], "/api/v1/decisions") { return None; }
        Some(Model { id: id.into(), pricing: m["pricing"].clone() })
    }).collect();
    list.sort_by(|a, b| a.id.cmp(&b.id));
    list.dedup_by(|a,b| a.id == b.id);
    Some(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_list_image_capable_decisions_with_a_judgment_route() {
        let entry = |id: &str, inputs: &[&str], out: &str, route: &str| json!({
            "id":id,"architecture":{"input_modalities":inputs,"output_modalities":[out]},
            "endpoints":[route],"pricing":{"prompt":"0.000000021","completion":"0"}
        });
        let both = &["image", "text"];
        let route = "/api/v1/decisions";
        let good = entry("provider/valid", both, "decisions", route);
        let data = json!({"data":[good.clone(), entry("provider/chat", both, "text", route),
            entry("provider/text", &["text"], "decisions", route), entry("provider/image", &["image"], "decisions", route),
            entry("provider/extract", both, "decisions", "/api/alpha/extractions"),
            entry("provider/invalid\n", both, "decisions", route), null, good]});
        let list = models(&data).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "provider/valid");
        assert_eq!(list[0].pricing["prompt"], "0.000000021");
        assert!(models(&json!({"error":"no"})).is_none());
    }

    #[tokio::test]
    async fn probability_is_typed_bounded_and_independent_of_voice() {
        let (mock, _) = crate::llm::MockProvider::new().await;
        let client = Client::simulated(&mock);
        let mut cfg = Config::default();
        assert!(Client::new(&cfg).is_none());
        cfg.decision.model = "example/model".into();
        for (status, answer, expected) in [(200, json!({"type":"noul","noul":0.7}), Some(0.7)),
            (200, json!({"type":"noul","noul":-0.1}), None), (200, json!({"type":"noul","noul":1.1}), None),
            (200, json!({"type":"noul","noul":"0"}), None), (200, json!({"type":"refusal","noul":0}), None),
            (429, json!({"type":"noul","noul":0}), None)] {
            let response = json!({"answers":{"check":answer}}).to_string();
            let (p, body) = tokio::join!(client.probability(&cfg, "sample", "Ready?", Duration::from_secs(2)),
                mock.decision(status, &response));
            assert_eq!(p, expected);
            assert_eq!(body, json!({"model":"example/model","state":"sample",
                "questions":{"check":{"type":"noul","instructions":"Ready?"}}}));
        }
        assert_eq!(client.probability(&cfg, "sample", "Ready?", Duration::from_millis(25)).await, None);
    }
}
