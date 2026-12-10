//! Cerveau : client d'une API OpenAI-compatible en streaming (SSE), plus la
//! gestion de l'historique. Le préfixe (system + outils) reste identique d'un
//! appel à l'autre : c'est ce qui garde le cache du fournisseur chaud.
use anyhow::{bail, Context, Result};
use futures::StreamExt;
use serde_json::{json, Value};

use crate::codex;
use crate::config::Config;

/// Appel d'outil demandé par le modèle.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Arguments JSON bruts, tels que le modèle les a écrits.
    pub arguments: String,
}

#[derive(Debug, Default)]
pub struct Reply {
    pub content: String,
    pub calls: Vec<ToolCall>,
    pub prompt_tokens: Option<u64>,
}

pub struct Client {
    http: reqwest::Client,
    url: String,
    model: String,
    effort: String,
    api_key: Option<String>,
    session_id: String,
    /// Abonnement ChatGPT par la connexion de Codex, et non une API à clé.
    codex: bool,
}

impl Client {
    /// Client de l'agent principal.
    pub fn new(cfg: &Config) -> Result<Self> {
        Self::for_provider(cfg, &cfg.brain.provider, &cfg.brain.effort)
    }

    /// Client pour un fournisseur et un effort de raisonnement donnés.
    pub fn for_provider(cfg: &Config, name: &str, effort: &str) -> Result<Self> {
        let Some(p) = cfg.providers.get(name) else {
            bail!("fournisseur « {name} » absent de la section [providers]");
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        Ok(Self {
            // Un flux muet pendant deux minutes est abandonné : sans cela un
            // fournisseur qui ne répond plus bloquerait le tour sans fin.
            http: reqwest::Client::builder().read_timeout(std::time::Duration::from_secs(120)).build()?,
            url: format!(
                "{}/{}",
                p.base_url.trim_end_matches('/'),
                if codex::is_codex(&p.base_url) { "responses" } else { "chat/completions" }
            ),
            codex: codex::is_codex(&p.base_url),
            model: p.model.clone(),
            effort: effort.to_string(),
            api_key: crate::secrets::api_key(name, &p.api_key_env),
            session_id: format!("albertbot-{nanos}"),
        })
    }

    /// Envoie `messages` et lit la réponse en flux. `on_text` reçoit chaque
    /// fragment de texte dès son arrivée.
    pub async fn stream(&self, messages: &[Value], tools: &[Value], mut on_text: impl FnMut(&str)) -> Result<Reply> {
        if self.codex {
            let body = codex::request_body(&self.model, &self.effort, &self.session_id, messages, tools);
            let send = |auth: codex::Auth| codex::headers(self.http.post(&self.url), &auth).json(&body).send();
            let mut resp = send(codex::auth()?).await.context("requête à ChatGPT")?;
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                // Jeton expiré : on le renouvelle une fois, comme le fait Codex.
                resp = send(codex::refresh(&self.http).await?).await.context("requête à ChatGPT")?;
            }
            let mut parser = codex::Parser::default();
            read_sse(resp, |line| parser.line(line, &mut on_text)).await?;
            return parser.finish();
        }
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
            "temperature": 0.0,
        });
        if !self.effort.is_empty() {
            body["reasoning_effort"] = json!(self.effort);
        }
        if !tools.is_empty() {
            body["tools"] = json!(tools);
            body["tool_choice"] = json!("auto");
        }
        // Les en-têtes x-session-* fixent la session de cache de basalt ; les
        // autres fournisseurs les ignorent.
        let mut req = self
            .http
            .post(&self.url)
            .header("x-session-id", &self.session_id)
            .header("x-session-conversations", "1")
            .json(&body);
        if let Some(key) = &self.api_key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.context("requête au fournisseur")?;
        let mut sse = SseParser::default();
        read_sse(resp, |line| sse.line(line, &mut on_text)).await?;
        Ok(sse.finish())
    }
}

/// Lit un flux SSE ligne par ligne jusqu'à ce que `on_line` renvoie `true`.
async fn read_sse(resp: reqwest::Response, mut on_line: impl FnMut(&str) -> bool) -> Result<()> {
    if !resp.status().is_success() {
        let status = resp.status();
        let text: String = resp.text().await.unwrap_or_default().chars().take(300).collect();
        bail!("fournisseur : HTTP {status} {text}");
    }
    let mut stream = resp.bytes_stream();
    // Octets en attente : un caractère UTF-8 peut être coupé entre deux paquets.
    let mut pending: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        pending.extend_from_slice(&chunk.context("flux du fournisseur")?);
        let Some(nl) = pending.iter().rposition(|&b| b == b'\n') else { continue };
        let lines: Vec<u8> = pending.drain(..=nl).collect();
        if String::from_utf8_lossy(&lines).lines().any(&mut on_line) {
            break;
        }
    }
    Ok(())
}

/// Assemble les événements SSE d'une réponse : texte, appels d'outils (les
/// fragments arrivent par index), usage.
#[derive(Default)]
struct SseParser {
    content: String,
    calls: Vec<ToolCall>,
    prompt_tokens: Option<u64>,
}

impl SseParser {
    /// Traite une ligne ; renvoie `true` sur `[DONE]`.
    fn line(&mut self, line: &str, on_text: &mut impl FnMut(&str)) -> bool {
        let Some(data) = line.trim().strip_prefix("data:") else { return false };
        let data = data.trim();
        if data == "[DONE]" {
            return true;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return false };
        if let Some(pt) = v["usage"]["prompt_tokens"].as_u64() {
            self.prompt_tokens = Some(pt);
        }
        let delta = &v["choices"][0]["delta"];
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            self.content.push_str(text);
            on_text(text);
        }
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            let idx = tc["index"].as_u64().unwrap_or(0) as usize;
            if self.calls.len() <= idx {
                self.calls.resize(
                    idx + 1,
                    ToolCall { id: String::new(), name: String::new(), arguments: String::new() },
                );
            }
            let call = &mut self.calls[idx];
            if let Some(id) = tc["id"].as_str() {
                call.id.push_str(id);
            }
            if let Some(name) = tc["function"]["name"].as_str() {
                call.name.push_str(name);
            }
            if let Some(args) = tc["function"]["arguments"].as_str() {
                call.arguments.push_str(args);
            }
        }
        false
    }

    fn finish(mut self) -> Reply {
        self.calls.retain(|c| !c.name.is_empty());
        Reply { content: self.content, calls: self.calls, prompt_tokens: self.prompt_tokens }
    }
}

// ---------------------------------------------------------------- historique

/// Budget de l'historique. ponytail: estimation à 3 caractères par token ;
/// passer à `usage.prompt_tokens` si la coupe devient trop imprécise.
const CONTEXT_BUDGET_TOKENS: u64 = 64_000;
/// Coût d'une capture 1280 px (mesuré sur basalt).
const IMAGE_TOKENS: u64 = 930;

fn is_user(m: &Value) -> bool {
    m["role"] == "user"
}

fn has_image(m: &Value) -> bool {
    m["content"].as_array().is_some_and(|parts| parts.iter().any(|p| p["type"] == "image_url"))
}

fn estimate_tokens(m: &Value) -> u64 {
    let content = match &m["content"] {
        Value::String(s) => s.chars().count() as u64 / 3,
        Value::Array(parts) => parts
            .iter()
            .map(|p| p["text"].as_str().map_or(IMAGE_TOKENS, |t| t.chars().count() as u64 / 3))
            .sum(),
        _ => 0,
    };
    let calls = m["tool_calls"].to_string().len() as u64 / 3;
    content + calls + 4
}

/// Taille estimée d'une conversation, en tokens.
pub fn estimate(messages: &[Value]) -> u64 {
    messages.iter().map(estimate_tokens).sum()
}

/// Fenêtre glissante : garde le message système, retire les échanges les plus
/// anciens (un message utilisateur et tout ce qui le suit jusqu'au suivant)
/// tant que l'estimation dépasse le budget. Le dernier échange reste toujours.
pub fn trim_history(h: &mut Vec<Value>) {
    trim_to(h, CONTEXT_BUDGET_TOKENS);
}

fn trim_to(h: &mut Vec<Value>, budget: u64) {
    while h.iter().map(estimate_tokens).sum::<u64>() > budget {
        // Début d'un tour = message utilisateur textuel (les captures sont aussi
        // des messages utilisateur, mais appartiennent au tour en cours).
        let turns: Vec<usize> = (1..h.len()).filter(|&i| is_user(&h[i]) && !has_image(&h[i])).collect();
        let [first, second, ..] = turns[..] else { return };
        h.drain(first..second);
    }
}

/// Allège les tours terminés : seuls la demande et la réponse finale restent ;
/// les appels d'outils, leurs résultats et les captures sont retirés. Le
/// dernier tour reste entier, pour les demandes de suite (« et maintenant… »).
/// Sans cela l'historique grossit vite (50 000 tokens observés), chaque appel
/// ralentit, et le modèle se met à imiter ses propres séries d'appels d'outils.
pub fn compact_past_turns(h: &mut Vec<Value>) {
    let Some(last_turn) = (1..h.len()).rev().find(|&i| is_user(&h[i]) && !has_image(&h[i])) else { return };
    let mut i = 0;
    h.retain(|m| {
        let past = i < last_turn;
        i += 1;
        let working = m["role"] == "tool" || !m["tool_calls"].is_null() || has_image(m);
        !(past && working)
    });
}

/// Ne garde que les `keep` dernières captures d'écran. Une capture périmée ne
/// sert à rien (toute action invalide les frames) et coûte ~930 tokens.
pub fn prune_images(messages: &mut Vec<Value>, keep: usize) {
    let with_image = messages.iter().filter(|m| has_image(m)).count();
    let mut to_drop = with_image.saturating_sub(keep);
    messages.retain(|m| {
        let drop = to_drop > 0 && has_image(m);
        if drop {
            to_drop -= 1;
        }
        !drop
    });
}

/// Message `assistant` qui porte les appels d'outils d'une réponse.
pub fn assistant_calls(reply: &Reply) -> Value {
    json!({
        "role": "assistant",
        "content": if reply.content.is_empty() { Value::Null } else { json!(reply.content) },
        "tool_calls": reply.calls.iter().map(|c| json!({
            "id": c.id, "type": "function",
            "function": { "name": c.name, "arguments": c.arguments }
        })).collect::<Vec<_>>(),
    })
}

pub fn tool_result(call: &ToolCall, text: &str) -> Value {
    json!({ "role": "tool", "tool_call_id": call.id, "content": text })
}

/// Message utilisateur qui porte une capture d'écran. Les messages `tool` ne
/// peuvent pas contenir d'image dans le format OpenAI.
pub fn image_message(jpeg_base64: &str) -> Value {
    json!({
        "role": "user",
        "content": [
            { "type": "text", "text": "[capture d'écran]" },
            { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{jpeg_base64}") } }
        ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(t: &str) -> Value {
        json!({ "role": "user", "content": t })
    }
    fn assistant(t: &str) -> Value {
        json!({ "role": "assistant", "content": t })
    }

    #[test]
    fn sse_assembles_text_and_fragmented_tool_calls() {
        let mut p = SseParser::default();
        let mut heard = String::new();
        let mut on = |t: &str| heard.push_str(t);
        for line in [
            r#"data: {"choices":[{"delta":{"content":"Bon"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":"jour"}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"file_read","arguments":"{\"pa"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a\"}"}}]}}]}"#,
            r#"data: {"choices":[],"usage":{"prompt_tokens":42}}"#,
            ": commentaire",
        ] {
            assert!(!p.line(line, &mut on));
        }
        assert!(p.line("data: [DONE]", &mut on));
        let r = p.finish();
        assert_eq!(heard, "Bonjour");
        assert_eq!(r.content, "Bonjour");
        assert_eq!(r.prompt_tokens, Some(42));
        assert_eq!(
            r.calls,
            vec![ToolCall { id: "c1".into(), name: "file_read".into(), arguments: r#"{"path":"a"}"#.into() }]
        );
    }

    #[test]
    fn trim_drops_oldest_turn_and_keeps_system_and_last() {
        let big = "x".repeat(300);
        let mut h = vec![
            json!({ "role": "system", "content": "s" }),
            user(&big),
            assistant(&big),
            user("dernier"),
            image_message("AAAA"),
        ];
        trim_to(&mut h, 1000);
        assert_eq!(h[0]["role"], "system");
        assert_eq!(h[1]["content"], "dernier");
        assert_eq!(h.len(), 3);
        // Un seul tour, même trop gros : rien n'est retiré.
        trim_to(&mut h, 1);
        assert_eq!(h.len(), 3);
    }

    #[test]
    fn past_turns_keep_only_question_and_answer() {
        let call = json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "1" }] });
        let result = json!({ "role": "tool", "tool_call_id": "1", "content": "r" });
        let mut h = vec![
            json!({ "role": "system", "content": "s" }),
            user("q1"), call.clone(), result.clone(), image_message("1"), assistant("a1"),
            user("q2"), call.clone(), result.clone(), assistant("a2"),
        ];
        compact_past_turns(&mut h);
        let roles: Vec<&str> = h.iter().map(|m| m["role"].as_str().unwrap()).collect();
        assert_eq!(roles, ["system", "user", "assistant", "user", "assistant", "tool", "assistant"]);
        assert_eq!(h[2]["content"], "a1");
    }

    #[test]
    fn prune_keeps_only_the_latest_images() {
        let mut m = vec![user("a"), image_message("1"), assistant("b"), image_message("2"), image_message("3")];
        prune_images(&mut m, 1);
        assert_eq!(m.len(), 3);
        assert!(m[2]["content"][1]["image_url"]["url"].as_str().unwrap().ends_with(",3"));
        prune_images(&mut m, 1);
        assert_eq!(m.len(), 3);
    }
}
