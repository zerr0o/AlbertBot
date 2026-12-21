//! ChatGPT par abonnement, via la connexion de Codex. Utilise les jetons que
//! `codex login` a rangés dans `~/.codex/auth.json` et l'API « Responses » du
//! service Codex. Le format diffère de l'API Chat Completions : ce module
//! traduit dans les deux sens.
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::llm::{ProviderError, Reply, ToolCall};

pub const BASE_URL: &str = "https://chatgpt.com/backend-api/codex";
const TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
/// Identifiant public du client Codex (le même que l'outil en ligne de commande).
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// Vrai si ce fournisseur est l'abonnement ChatGPT et non une API à clé.
pub fn is_codex(base_url: &str) -> bool {
    base_url.trim_end_matches('/') == BASE_URL
}

fn auth_path() -> PathBuf {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".codex"));
    home.join("auth.json")
}

pub struct Auth {
    pub access_token: String,
    pub account_id: String,
}

/// Relit le fichier à chaque appel : Codex renouvelle lui-même ses jetons.
pub fn auth() -> Result<Auth> {
    parse_auth(std::fs::read_to_string(auth_path()))
}

/// Une session absente n'a pas expiré. N'afficher ni le chemin ni les données.
fn parse_auth(text: std::io::Result<String>) -> Result<Auth> {
    let missing = || ProviderError::new("not_configured", None, "");
    let invalid = || ProviderError::new("auth", None, "");
    let text = text.map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => missing(),
        _ => invalid(),
    })?;
    let v: Value = serde_json::from_str(&text).map_err(|_| invalid())?;
    let token = |k: &str| v["tokens"][k].as_str().map(str::to_string).filter(|s| !s.is_empty());
    match (token("access_token"), token("account_id")) {
        (Some(access_token), Some(account_id)) => Ok(Auth { access_token, account_id }),
        _ => Err(missing().into()),
    }
}

/// Renouvelle le jeton d'accès et l'écrit dans `auth.json`, comme le fait Codex.
/// Le jeton de renouvellement change à chaque usage : il faut l'enregistrer,
/// sinon Codex lui-même serait déconnecté.
pub async fn refresh(http: &reqwest::Client) -> Result<Auth> {
    let path = auth_path();
    let mut v: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| ProviderError::new("auth", None, "auth.json de Codex illisible : relancez `codex login`"))?;
    let refresh_token = v["tokens"]["refresh_token"]
        .as_str()
        .ok_or_else(|| ProviderError::new("auth", None, "pas de jeton de renouvellement : relancez `codex login`"))?
        .to_string();
    let resp = http
        .post(TOKEN_URL)
        .json(&json!({
            "client_id": CLIENT_ID,
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "scope": "openid profile email",
        }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        // Un 5xx du serveur d'identité reste une panne, pas une déconnexion.
        let code = if status >= 500 { "server_error" } else { "auth" };
        return Err(ProviderError::new(code, Some(status), "renouvellement du jeton ChatGPT refusé : relancez `codex login`").into());
    }
    let fresh: Value = resp.json().await?;
    for key in ["id_token", "access_token", "refresh_token"] {
        if let Some(t) = fresh[key].as_str() {
            v["tokens"][key] = json!(t);
        }
    }
    v["last_refresh"] = json!(chrono::Utc::now().to_rfc3339());
    std::fs::write(&path, serde_json::to_string_pretty(&v)?)?;
    auth()
}

pub fn headers(req: reqwest::RequestBuilder, auth: &Auth) -> reqwest::RequestBuilder {
    req.bearer_auth(&auth.access_token)
        .header("chatgpt-account-id", &auth.account_id)
        .header("OpenAI-Beta", "responses=experimental")
        .header("originator", "codex_cli_rs")
}

/// Modèles offerts par l'abonnement.
pub async fn models() -> Result<Vec<String>> {
    let session = auth()?;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(20))
        .build()?;
    let url = format!("{BASE_URL}/models?client_version=1.0.0");
    let body: Value = headers(http.get(url), &session).send().await?.error_for_status()?.json().await?;
    Ok(body["models"].as_array().into_iter().flatten().filter_map(|m| m["slug"].as_str().map(str::to_string)).collect())
}

/// Traduit une conversation au format Chat Completions en requête « Responses ».
pub fn request_body(model: &str, effort: &str, session_id: &str, messages: &[Value], tools: &[Value]) -> Value {
    let mut instructions = String::new();
    let mut input: Vec<Value> = Vec::new();
    for m in messages {
        match m["role"].as_str() {
            Some("system") => instructions = m["content"].as_str().unwrap_or_default().to_string(),
            Some("user") => {
                let parts: Vec<Value> = match &m["content"] {
                    Value::Array(parts) => parts
                        .iter()
                        .map(|p| match p["image_url"]["url"].as_str() {
                            Some(url) => json!({ "type": "input_image", "image_url": url }),
                            None => json!({ "type": "input_text", "text": p["text"] }),
                        })
                        .collect(),
                    other => vec![json!({ "type": "input_text", "text": other })],
                };
                input.push(json!({ "type": "message", "role": "user", "content": parts }));
            }
            Some("assistant") => {
                if let Some(text) = m["content"].as_str().filter(|t| !t.is_empty()) {
                    input.push(json!({ "type": "message", "role": "assistant", "content": [{ "type": "output_text", "text": text }] }));
                }
                for call in m["tool_calls"].as_array().into_iter().flatten() {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call["id"],
                        "name": call["function"]["name"],
                        "arguments": call["function"]["arguments"],
                    }));
                }
            }
            Some("tool") => input.push(json!({ "type": "function_call_output", "call_id": m["tool_call_id"], "output": m["content"] })),
            _ => {}
        }
    }
    let tools: Vec<Value> = tools
        .iter()
        .map(|t| {
            let f = &t["function"];
            json!({ "type": "function", "name": f["name"], "description": f["description"], "parameters": f["parameters"], "strict": false })
        })
        .collect();
    let mut body = json!({
        "model": model,
        "instructions": instructions,
        "input": input,
        "tools": tools,
        "tool_choice": "auto",
        "parallel_tool_calls": true,
        "stream": true,
        "store": false,
        // Même clé d'un appel à l'autre : le service réutilise son cache de préfixe.
        "prompt_cache_key": session_id,
    });
    if !effort.is_empty() {
        body["reasoning"] = json!({ "effort": effort });
    }
    body
}

/// Assemble les événements SSE d'une réponse « Responses ».
#[derive(Default)]
pub struct Parser {
    reply: Reply,
    completed: bool,
    error: Option<ProviderError>,
    /// Messages publics `phase = commentary` en cours, distincts du texte final.
    commentary: HashMap<String, String>,
    /// Messages déjà signalés comme progrès (protège d'un `output_item.done` répété).
    reported: HashSet<String>,
    /// Messages dont des deltas ont déjà été transmis comme texte ordinaire.
    streamed: HashSet<String>,
    /// Dernier `sequence_number` vu : un événement répété est ignoré.
    last_seq: Option<u64>,
}

/// Texte public d'un message terminé (`output_text` seulement).
fn message_text(item: &Value) -> String {
    item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"] == "output_text")
        .filter_map(|p| p["text"].as_str())
        .collect()
}

fn is_commentary(item: &Value) -> bool {
    item["type"] == "message" && item["role"] == "assistant" && item["phase"] == "commentary"
}

impl Parser {
    /// Traite une ligne ; renvoie `true` quand la réponse est terminée.
    #[cfg(test)]
    pub fn line(&mut self, line: &str, on_text: &mut impl FnMut(&str)) -> bool {
        self.line_with_progress(line, on_text, &mut |_| {})
    }

    /// Comme `line`, mais transmet à `on_progress` chaque message public de
    /// progression (`phase = commentary`) une seule fois, dès qu'il est complet.
    /// Ce texte ne passe jamais par `on_text` ni par `Reply.content`.
    /// Le raisonnement caché et ses résumés sont ignorés.
    pub fn line_with_progress(&mut self, line: &str, on_text: &mut impl FnMut(&str), on_progress: &mut impl FnMut(&str)) -> bool {
        let Some(data) = line.trim().strip_prefix("data:") else { return false };
        let Ok(v) = serde_json::from_str::<Value>(data.trim()) else { return false };
        if let Some(seq) = v["sequence_number"].as_u64() {
            if self.last_seq.is_some_and(|last| seq <= last) {
                return false;
            }
            self.last_seq = Some(seq);
        }
        let item_id = |v: &Value| v["item_id"].as_str().or(v["item"]["id"].as_str()).map(str::to_string);
        match v["type"].as_str() {
            Some("response.output_item.added") if is_commentary(&v["item"]) => {
                if let Some(id) = item_id(&v) {
                    self.commentary.entry(id).or_default();
                }
            }
            Some("response.output_text.delta") => {
                if let Some(text) = v["delta"].as_str() {
                    match item_id(&v).and_then(|id| self.commentary.get_mut(&id)) {
                        Some(buffer) => buffer.push_str(text),
                        None => {
                            if let Some(id) = item_id(&v) {
                                self.streamed.insert(id);
                            }
                            self.reply.content.push_str(text);
                            on_text(text);
                        }
                    }
                }
            }
            Some("response.output_item.done") if is_commentary(&v["item"]) => {
                // Sans identifiant, impossible de savoir si le texte a déjà été lu.
                let Some(id) = item_id(&v) else { return false };
                let buffered = self.commentary.remove(&id);
                // Sans `added`, des deltas éventuels ont déjà été lus : ne pas les répéter.
                if self.streamed.contains(&id) || !self.reported.insert(id) {
                    return false;
                }
                let text = message_text(&v["item"]);
                let text = if text.trim().is_empty() { buffered.unwrap_or_default() } else { text };
                if !text.trim().is_empty() {
                    on_progress(&text);
                }
            }
            Some("response.output_item.done") if v["item"]["type"] == "function_call" => {
                let item = &v["item"];
                let field = |k: &str| item[k].as_str().unwrap_or_default().to_string();
                self.reply.calls.push(ToolCall { id: field("call_id"), name: field("name"), arguments: field("arguments") });
            }
            Some("response.completed") => {
                self.completed = true;
                self.reply.prompt_tokens = v["response"]["usage"]["input_tokens"].as_u64();
                self.reply.completion_tokens = v["response"]["usage"]["output_tokens"].as_u64();
                return true;
            }
            Some("response.incomplete") => {
                // Réponse tronquée : ses appels d'outils ne doivent pas être exécutés.
                let reason = v["response"]["incomplete_details"]["reason"].as_str().unwrap_or_default();
                let reason: String = reason.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect();
                let code = match reason.as_str() {
                    "max_output_tokens" => "max_output_tokens",
                    "content_filter" => "content_filter",
                    _ => "incomplete",
                };
                let detail = if reason.is_empty() { "response.incomplete".to_string() } else { format!("response.incomplete reason={reason}") };
                self.error = Some(ProviderError::new(code, None, detail));
                return true;
            }
            Some("response.failed") | Some("error") => {
                let has_error = v["response"]["error"].is_object() || !v["error"].is_null() || !v["code"].is_null() || !v["message"].is_null();
                self.error = Some(if has_error {
                    ProviderError::from_value(None, &v)
                } else {
                    ProviderError::new("provider_error", None, format!("{} sans détail", v["type"].as_str().unwrap_or_default()))
                });
                return true;
            }
            _ => {}
        }
        false
    }

    pub fn finish(self) -> Result<Reply> {
        match self.error {
            Some(e) => Err(e.into()),
            None if !self.completed => {
                Err(ProviderError::new("stream_interrupted", None, "flux ChatGPT interrompu avant la fin").into())
            }
            // Une annonce seule ne constitue jamais une réponse. Utiliser la
            // reprise bornée du client, sans inventer de résultat ni d’appel.
            None if (!self.reported.is_empty() || !self.commentary.is_empty())
                && self.reply.content.trim().is_empty() && self.reply.calls.is_empty() => {
                Err(ProviderError::new("incomplete", None, "commentary without a final answer").into())
            }
            None => Ok(self.reply),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_response_cannot_execute_an_incomplete_tool_batch() {
        let mut p = Parser::default();
        p.line(r#"data: {"type":"response.output_item.done","item":{"type":"function_call","name":"file_write"}}"#, &mut |_| {});
        assert!(p.finish().is_err());
    }

    #[test]
    fn conversation_is_translated_to_responses_items() {
        let messages = vec![
            json!({ "role": "system", "content": "consigne" }),
            json!({ "role": "user", "content": "heure ?" }),
            json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "get_time", "arguments": "{}" } }] }),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "21:42" }),
            crate::llm::image_message("AAAA"),
            json!({ "role": "assistant", "content": "Il est 21 h 42." }),
        ];
        let tools = vec![json!({ "type": "function", "function": { "name": "get_time", "description": "d", "parameters": { "type": "object" } } })];
        let body = request_body("m", "low", "s", &messages, &tools);
        assert_eq!(body["instructions"], "consigne");
        assert_eq!(body["reasoning"]["effort"], "low");
        assert_eq!(body["tools"][0]["name"], "get_time");
        let kinds: Vec<&str> = body["input"].as_array().unwrap().iter().map(|i| i["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["message", "function_call", "function_call_output", "message", "message"]);
        assert_eq!(body["input"][1]["call_id"], "c1");
        assert_eq!(body["input"][3]["content"][1]["type"], "input_image");
        assert_eq!(body["input"][4]["content"][0]["type"], "output_text");
        assert!(request_body("m", "", "s", &messages, &[]).get("reasoning").is_none());
    }

    #[test]
    fn events_give_text_calls_usage_and_errors() {
        let mut p = Parser::default();
        let mut heard = String::new();
        let mut on = |t: &str| heard.push_str(t);
        assert!(!p.line(r#"data: {"type":"response.output_text.delta","delta":"Bon"}"#, &mut on));
        assert!(!p.line(r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"c1","name":"get_time","arguments":"{}"}}"#, &mut on));
        assert!(p.line(r#"data: {"type":"response.completed","response":{"usage":{"input_tokens":63}}}"#, &mut on));
        let r = p.finish().unwrap();
        assert_eq!((heard.as_str(), r.content.as_str(), r.prompt_tokens), ("Bon", "Bon", Some(63)));
        assert_eq!(r.completion_tokens, None, "output tokens are never estimated");
        let mut full = Parser::default();
        assert!(full.line(r#"data: {"type":"response.completed","response":{"usage":{"input_tokens":5,"output_tokens":9}}}"#, &mut |_: &str| {}));
        let both = full.finish().unwrap();
        assert_eq!((both.prompt_tokens, both.completion_tokens), (Some(5), Some(9)));
        assert_eq!(r.calls, vec![ToolCall { id: "c1".into(), name: "get_time".into(), arguments: "{}".into() }]);

        let mut failed = Parser::default();
        assert!(failed.line(r#"data: {"type":"response.failed","response":{"error":{"message":"quota"}}}"#, &mut |_: &str| {}));
        assert!(failed.finish().unwrap_err().to_string().contains("quota"));
    }

    fn progress_run(lines: &[&str]) -> (String, Vec<String>, Reply) {
        let mut p = Parser::default();
        let (mut heard, mut progress) = (String::new(), Vec::new());
        for l in lines {
            p.line_with_progress(l, &mut |t| heard.push_str(t), &mut |t| progress.push(t.to_string()));
        }
        (heard, progress, p.finish().unwrap())
    }

    #[test]
    fn commentary_is_progress_not_reply_and_reasoning_stays_hidden() {
        let (heard, progress, r) = progress_run(&[
            r#"data: {"type":"response.output_item.added","item":{"type":"reasoning","id":"rs"}}"#,
            r#"data: {"type":"response.reasoning_summary_text.delta","item_id":"rs","delta":"secret"}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"reasoning","id":"rs","summary":[{"type":"summary_text","text":"secret"}]}}"#,
            r#"data: {"type":"response.output_item.added","item":{"type":"message","id":"m1","role":"assistant","phase":"commentary"}}"#,
            r#"data: {"type":"response.output_text.delta","item_id":"m1","delta":"Je cherche "}"#,
            r#"data: {"type":"response.output_text.delta","item_id":"m1","delta":"l'heure."}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"message","id":"m1","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Je cherche l'heure."}]}}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"message","id":"m1","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Je cherche l'heure."}]}}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"c1","name":"get_time","arguments":"{}"}}"#,
            r#"data: {"type":"response.output_item.added","item":{"type":"message","id":"m2","role":"assistant","phase":"final_answer"}}"#,
            r#"data: {"type":"response.output_text.delta","item_id":"m2","delta":"Il est "}"#,
            r#"data: {"type":"response.output_text.delta","item_id":"m2","delta":"21 h."}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"message","id":"m2","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Il est 21 h."}]}}"#,
            r#"data: {"type":"response.completed","response":{}}"#,
        ]);
        assert_eq!(progress, ["Je cherche l'heure."]);
        assert_eq!((heard.as_str(), r.content.as_str()), ("Il est 21 h.", "Il est 21 h."));
        assert!(!heard.contains("secret") && !heard.contains("cherche"));
        assert_eq!(r.calls.len(), 1);
    }

    #[test]
    fn progress_survives_duplicates_and_missing_added() {
        let (heard, progress, r) = progress_run(&[
            // Delta répété (même numéro de séquence) : ignoré.
            r#"data: {"type":"response.output_item.added","sequence_number":1,"item":{"type":"message","id":"m1","role":"assistant","phase":"commentary"}}"#,
            r#"data: {"type":"response.output_text.delta","sequence_number":2,"item_id":"m1","delta":"Un"}"#,
            r#"data: {"type":"response.output_text.delta","sequence_number":2,"item_id":"m1","delta":"Un"}"#,
            r#"data: {"type":"response.output_item.done","sequence_number":3,"item":{"type":"message","id":"m1","role":"assistant","phase":"commentary","content":[]}}"#,
            // `added` absent, texte seulement dans `done` : signalé une fois.
            r#"data: {"type":"response.output_item.done","item":{"type":"message","id":"m2","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Deux"}]}}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"message","id":"m2","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Deux"}]}}"#,
            // `added` absent mais deltas déjà lus : jamais répétés comme progrès.
            r#"data: {"type":"response.output_text.delta","item_id":"m3","delta":"Trois"}"#,
            r#"data: {"type":"response.output_item.done","item":{"type":"message","id":"m3","role":"assistant","phase":"commentary","content":[{"type":"output_text","text":"Trois"}]}}"#,
            // Sortie sans phase : comportement d'origine.
            r#"data: {"type":"response.output_text.delta","delta":" fin"}"#,
            r#"data: {"type":"response.completed","response":{}}"#,
        ]);
        assert_eq!(progress, ["Un", "Deux"]);
        assert_eq!((heard.as_str(), r.content.as_str()), ("Trois fin", "Trois fin"));
    }

    #[test]
    fn plain_line_never_leaks_commentary() {
        let mut p = Parser::default();
        let mut heard = String::new();
        p.line(r#"data: {"type":"response.output_item.added","item":{"type":"message","id":"m1","role":"assistant","phase":"commentary"}}"#, &mut |t| heard.push_str(t));
        p.line(r#"data: {"type":"response.output_text.delta","item_id":"m1","delta":"privé"}"#, &mut |t| heard.push_str(t));
        p.line(r#"data: {"type":"response.completed","response":{}}"#, &mut |t| heard.push_str(t));
        assert!(heard.is_empty());
        let error = p.finish().err().expect("une annonce ne vaut pas réponse");
        assert_eq!(crate::llm::failure(&error).code, "incomplete");
    }

    fn ends_with(line: &str) -> crate::llm::Failure {
        let mut p = Parser::default();
        p.line(r#"data: {"type":"response.output_item.done","item":{"type":"function_call","call_id":"c","name":"file_write","arguments":"{}"}}"#, &mut |_| {});
        assert!(p.line(line, &mut |_| {}), "{line}");
        crate::llm::failure(&p.finish().unwrap_err())
    }

    #[test]
    fn stream_errors_are_categorised_and_reject_the_calls() {
        let f = ends_with(r#"data: {"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#);
        assert_eq!((f.code, f.retry), ("max_output_tokens", false));
        assert_eq!(ends_with(r#"data: {"type":"response.incomplete","response":{"incomplete_details":{"reason":"content_filter"}}}"#).code, "content_filter");
        let f = ends_with(r#"data: {"type":"response.incomplete","response":{}}"#);
        assert_eq!((f.code, f.retry), ("incomplete", true));
        assert_eq!(
            ends_with(r#"data: {"type":"response.failed","response":{"status":"failed","error":{"code":"context_length_exceeded","message":"Your input exceeds the context window of this model."}}}"#).code,
            "context_length_exceeded"
        );
        assert_eq!(ends_with(r#"data: {"type":"response.failed","response":{"error":{"code":"server_error","message":"x"}}}"#).code, "server_error");
        assert_eq!(ends_with(r#"data: {"type":"error","code":"rate_limit_exceeded","message":"slow down"}"#).code, "rate_limit");
        assert_eq!(ends_with(r#"data: {"type":"error","error":{"type":"usage_limit_reached","message":"limit"}}"#).code, "quota");
        // Ni message ni code : catégorie générique, sans texte inventé.
        assert_eq!(ends_with(r#"data: {"type":"response.failed","response":{"status":"failed"}}"#).code, "provider_error");
        assert_eq!(ends_with(r#"data: {"type":"error"}"#).code, "provider_error");

        let mut cut = Parser::default();
        cut.line(r#"data: {"type":"response.output_text.delta","delta":"Bon"}"#, &mut |_| {});
        let f = crate::llm::failure(&cut.finish().unwrap_err());
        assert_eq!((f.code, f.retry), ("stream_interrupted", true));
    }

    #[test]
    fn only_the_subscription_url_is_codex() {
        assert!(is_codex(BASE_URL));
        assert!(is_codex(&format!("{BASE_URL}/")));
        assert!(!is_codex("https://api.openai.com/v1"));
        assert!(!is_codex(&format!("{BASE_URL}/models")));
        assert!(!is_codex("https://example.test/chatgpt.com/backend-api/codex"));
        assert!(!is_codex("http://chatgpt.com/backend-api/codex"));
    }

    #[test]
    fn missing_session_guides_both_languages_without_profile_access() {
        use crate::config::{Config, TEST_CONFIG};
        use crate::i18n::Language;
        use std::io::{Error, ErrorKind};
        for (language, page) in [(Language::Fr, "Modèle"), (Language::En, "Model")] {
            let cfg = Config { language, ..Default::default() };
            TEST_CONFIG.sync_scope(cfg.into(), || {
                for (input, code) in [
                    (Err(Error::new(ErrorKind::NotFound, "private-marker")), "not_configured"),
                    (Ok("{}".into()), "not_configured"),
                    (Err(Error::new(ErrorKind::PermissionDenied, "private-marker")), "auth"),
                    (Ok("private-marker".into()), "auth"),
                ] {
                    let err = parse_auth(input).err().unwrap();
                    assert!(!format!("{err:#}").contains("private-marker"));
                    let failure = crate::llm::failure(&err);
                    assert_eq!((failure.code, failure.retry), (code, false));
                    assert!(failure.spoken.contains(page));
                    assert!(!failure.spoken.contains("private-marker"));
                }
            });
        }
    }

    /// Appel réel à l'abonnement : `cargo test --lib codex_live -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "appel réseau avec le compte ChatGPT de la machine"]
    async fn codex_live() {
        let cfg = crate::config::Config::parse(&format!(
            "[brain]\nprovider = \"chatgpt\"\neffort = \"low\"\n[providers.chatgpt]\nbase_url = \"{BASE_URL}\"\nmodel = \"gpt-6-luna\"\n"
        ))
        .unwrap();
        let client = crate::llm::Client::new(&cfg).unwrap();
        let tools = vec![json!({ "type": "function", "function": { "name": "get_time", "description": "Heure locale", "parameters": { "type": "object", "properties": {} } } })];
        let mut messages = vec![
            json!({ "role": "system", "content": "Tu es un assistant vocal. Réponds en une phrase." }),
            json!({ "role": "user", "content": "Quelle heure est-il ? Utilise l'outil." }),
        ];
        let first = client.stream(&messages, &tools, |_| {}).await.unwrap();
        assert_eq!(first.calls[0].name, "get_time");
        messages.push(json!({ "role": "assistant", "content": null, "tool_calls": [{ "id": first.calls[0].id, "type": "function", "function": { "name": "get_time", "arguments": "{}" } }] }));
        messages.push(json!({ "role": "tool", "tool_call_id": first.calls[0].id, "content": "21:42" }));
        let mut heard = String::new();
        let second = client.stream(&messages, &tools, |t| heard.push_str(t)).await.unwrap();
        println!("réponse : {heard} · tokens d'entrée : {:?}", second.prompt_tokens);
        assert!(heard.contains("21"));
        assert!(!models().await.unwrap().is_empty());
    }
}
