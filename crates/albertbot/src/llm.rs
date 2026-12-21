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
    /// Jetons déclarés par le fournisseur, jamais estimés : `None` s'il ne les envoie pas.
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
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

pub(crate) fn origin(endpoint: &str) -> Option<String> {
    let url = reqwest::Url::parse(endpoint).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host().is_some()
        && url.username().is_empty() && url.password().is_none()).then(|| url.origin().ascii_serialization())
}

impl Client {
    pub(crate) fn destination(&self) -> Option<String> {
        if crate::claude::is_claude(&self.url) { Some("Claude Code · Anthropic".into()) } else { origin(&self.url) }
    }

    /// Client de l'agent principal.
    pub fn new(cfg: &Config) -> Result<Self> {
        Self::for_provider(cfg, &cfg.brain.provider, &cfg.brain.effort)
    }

    /// Client pour un fournisseur et un effort de raisonnement donnés.
    pub fn for_provider(cfg: &Config, name: &str, effort: &str) -> Result<Self> {
        let Some(p) = cfg.providers.get(name) else {
            bail!(crate::tr_fmt!("Fournisseur « {name} » absent. Vérifiez la page Modèle.", "Provider “{name}” missing. Check the Model page."));
        };
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let codex = codex::is_codex(&p.base_url);
        let claude = crate::claude::is_claude(&p.base_url);
        // Ne pas transférer la session de l'abonnement lors d'une redirection.
        let http = reqwest::Client::builder().read_timeout(std::time::Duration::from_secs(120));
        let http = http.redirect(reqwest::redirect::Policy::none());
        let endpoint = if codex { "responses" } else { "chat/completions" };
        Ok(Self {
            http: http.build()?,
            url: if claude { crate::claude::BASE_URL.to_owned() } else { format!("{}/{endpoint}", p.base_url.trim_end_matches('/')) },
            codex,
            model: p.model.clone(),
            effort: effort.to_string(),
            api_key: if codex || claude { None } else { crate::secrets::api_key(name, &p.api_key_env) },
            session_id: format!("albertbot-{nanos}"),
        })
    }

    /// Une interruption du fournisseur n'implique pas de relancer les outils :
    /// seul l'appel modèle en cours est réessayé, avant toute exécution locale.
    pub async fn background(&self, messages: &[Value], tools: &[Value]) -> Result<Reply> {
        let result = self.stream(messages, tools, |_| {}).await;
        let retry = match &result {
            Ok(r) => r.calls.is_empty() && r.content.trim().is_empty(),
            Err(e) => transient(e),
        };
        if !retry { return result; }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        self.stream(messages, tools, |_| {}).await
    }

    /// Envoie `messages` et lit la réponse en flux. `on_text` reçoit chaque
    /// fragment de texte dès son arrivée.
    pub async fn stream(&self, messages: &[Value], tools: &[Value], on_text: impl FnMut(&str)) -> Result<Reply> {
        self.stream_with_progress(messages, tools, on_text, None).await
    }

    pub(crate) fn separate_progress(&self) -> bool { self.codex }

    pub(crate) async fn stream_with_progress(&self, messages: &[Value], tools: &[Value], mut on_text: impl FnMut(&str),
        mut progress: Option<&mut (dyn FnMut(&str) + Send)>) -> Result<Reply> {
        let classify = progress.is_some() && !tools.is_empty();
        if crate::claude::is_claude(&self.url) {
            let reply = crate::claude::ask(&self.model, messages, tools).await?;
            if !reply.content.is_empty() && (!classify || reply.calls.is_empty()) { on_text(&reply.content); }
            return Ok(reply);
        }
        if self.codex {
            let body = codex::request_body(&self.model, &self.effort, &self.session_id, messages, tools);
            let send = |auth: codex::Auth| codex::headers(self.http.post(&self.url), &auth).json(&body).send();
            let mut resp = send(codex::auth()?).await.context("requête à ChatGPT")?;
            if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
                // Jeton expiré : on le renouvelle une fois, comme le fait Codex.
                resp = send(codex::refresh(&self.http).await?).await.context("requête à ChatGPT")?;
            }
            let mut parser = codex::Parser::default();
            read_sse(resp, |line| parser.line_with_progress(line, &mut on_text, &mut |text| {
                if let Some(send) = &mut progress { send(text); }
            })).await?;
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
        let mut sse = SseParser { hide_tool_text: classify, ..Default::default() };
        read_sse(resp, |line| sse.line(line, &mut on_text)).await?;
        sse.finish()
    }
}

fn transient(e: &anyhow::Error) -> bool {
    failure(e).retry
}

// ------------------------------------------------------------------ erreurs

/// Erreur du fournisseur, déjà catégorisée. `code` est l'une des clés de
/// [`failure`] ; `detail` (code, type et début du message du fournisseur)
/// ne sert qu'aux journaux : il n'est jamais prononcé.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderError {
    pub code: &'static str,
    pub status: Option<u16>,
    pub detail: String,
}

impl ProviderError {
    pub fn new(code: &'static str, status: Option<u16>, detail: impl Into<String>) -> Self {
        Self { code, status, detail: clean(&detail.into()) }
    }

    /// Corps d'une réponse HTTP en échec (JSON OpenAI, `{"detail":…}` ou texte).
    pub fn from_body(status: Option<u16>, body: &str) -> Self {
        match serde_json::from_str::<Value>(body.trim()) {
            Ok(v) if v.is_object() => Self::from_value(status, &v),
            _ => Self::from_parts(status, "", body),
        }
    }

    /// Objet d'erreur OpenAI, sous toutes ses formes rencontrées :
    /// `{"error":{…}}`, `{"response":{"error":{…}}}`, événement SSE à plat
    /// (`{"type":"error","code":…,"message":…}`), `{"error":"texte"}`,
    /// `{"detail":…}`, et un JSON d'erreur glissé dans le message (proxys).
    pub fn from_value(status: Option<u16>, v: &Value) -> Self {
        Self::from_value_depth(status, v, 0)
    }

    fn from_value_depth(status: Option<u16>, v: &Value, depth: u8) -> Self {
        let obj = [&v["error"], &v["response"]["error"]].into_iter().find(|e| e.is_object()).unwrap_or(v);
        let status = status.or_else(|| obj["status"].as_u64().and_then(|s| u16::try_from(s).ok()).filter(|s| *s >= 400));
        let text = |x: &Value| match x {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        };
        let mut ids = Vec::new();
        for k in ["code", "type", "status"] {
            let s = text(&obj[k]);
            if !s.is_empty() && s != "error" && !s.starts_with("response.") {
                ids.push(format!("{k}={s}"));
            }
        }
        // `param` n'entre pas dans la catégorie (ex. param=max_output_tokens
        // sur une requête invalide) : il va seulement dans le détail.
        let param = text(&obj["param"]);
        let message = [&obj["message"], &v["error"], &v["detail"], &obj["detail"]["message"], &v["message"]]
            .into_iter()
            .map(text)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        // Erreur imbriquée dans le texte du message : on lit la plus profonde.
        if depth < 3 {
            if let Some(inner) = message.find('{').and_then(|i| serde_json::from_str::<Value>(&message[i..]).ok()) {
                if inner.is_object() && (inner.get("error").is_some() || inner.get("code").is_some()) {
                    let deep = Self::from_value_depth(status, &inner, depth + 1);
                    if deep.code != "provider_error" {
                        return deep;
                    }
                }
            }
        }
        let code = classify(status, &ids.join(" ").to_lowercase(), &message.to_lowercase());
        if !param.is_empty() {
            ids.push(format!("param={param}"));
        }
        Self::new(code, status, join_detail(&ids.join(" "), &message))
    }

    fn from_parts(status: Option<u16>, ids: &str, message: &str) -> Self {
        Self::new(classify(status, &ids.to_lowercase(), &message.to_lowercase()), status, join_detail(ids, message))
    }
}

impl std::fmt::Display for ProviderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "fournisseur : {}", self.code)?;
        if let Some(s) = self.status {
            write!(f, " (HTTP {s})")?;
        }
        if !self.detail.is_empty() {
            write!(f, " — {}", self.detail)?;
        }
        Ok(())
    }
}

impl std::error::Error for ProviderError {}

fn join_detail(ids: &str, message: &str) -> String {
    match (ids.is_empty(), message.trim().is_empty()) {
        (true, _) => message.to_string(),
        (false, true) => ids.to_string(),
        (false, false) => format!("{ids} : {message}"),
    }
}

/// Texte d'erreur sur une ligne, borné pour les journaux.
fn clean(s: &str) -> String {
    let one_line: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = one_line.chars().filter(|c| !c.is_control()).take(240).collect();
    if one_line.chars().count() > 240 {
        out.push('…');
    }
    out
}

/// Catégorie normalisée à partir du statut HTTP, des identifiants du
/// fournisseur (`code=… type=…`) et, pour le contexte seulement, du message.
fn classify(status: Option<u16>, ids: &str, msg: &str) -> &'static str {
    let has = |keys: &[&str]| keys.iter().any(|k| ids.contains(k));
    if has(&["context_length", "context_window", "too_many_tokens", "max_tokens_exceeded"])
        || ["maximum context length", "context window", "context_length_exceeded", "prompt is too long", "input is too long"]
            .iter()
            .any(|k| msg.contains(k))
        || status == Some(413)
    {
        "context_length_exceeded"
    } else if has(&["max_output_tokens"]) {
        "max_output_tokens"
    } else if has(&["content_filter", "content_policy", "safety", "moderation"]) {
        "content_filter"
    } else if has(&["insufficient_quota", "usage_limit", "usage_not_included", "billing", "quota"]) {
        "quota"
    } else if has(&["rate_limit", "too_many_requests"]) || status == Some(429) {
        "rate_limit"
    } else if has(&["invalid_api_key", "unauthorized", "authentication", "permission", "forbidden", "token_expired"])
        || matches!(status, Some(401 | 403))
    {
        "auth"
    } else if has(&["timeout", "timed_out"]) || matches!(status, Some(408 | 504)) {
        "timeout"
    } else if has(&["server_error", "overloaded", "internal", "unavailable", "server_is_overloaded", "slow_down"])
        || status.is_some_and(|s| s >= 500)
    {
        "server_error"
    } else if has(&["model_not_found", "unsupported_model"]) || status == Some(404) {
        "model_not_found"
    } else if has(&["invalid_request", "invalid_prompt", "invalid_value", "invalid_type", "bad_request"])
        || status.is_some_and(|s| (400..500).contains(&s))
    {
        "invalid_request"
    } else {
        "provider_error"
    }
}

/// Échec d'un appel modèle, réduit à une catégorie stable. Ne contient aucun
/// texte venu du fournisseur ni de la conversation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    /// Clé normalisée, en anglais : voir [`failure`].
    pub code: &'static str,
    /// Statut HTTP, s'il y en a un.
    pub status: Option<u16>,
    /// Vrai si refaire le même appel a des chances d'aboutir.
    pub retry: bool,
    /// Courte phrase dans la langue active.
    pub spoken: &'static str,
}

/// Catégorise une erreur d'appel modèle. Clés : `context_length_exceeded`,
/// `max_output_tokens`, `content_filter`, `quota`, `rate_limit`, `auth`, `not_configured`,
/// `timeout`, `network`, `server_error`, `stream_interrupted`, `incomplete`,
/// `model_not_found`, `invalid_request`, `provider_error`, `unknown`.
pub fn failure(e: &anyhow::Error) -> Failure {
    let (code, status) = if let Some(p) =
        e.downcast_ref::<ProviderError>().or_else(|| e.chain().find_map(|c| c.downcast_ref::<ProviderError>()))
    {
        (p.code, p.status)
    } else if let Some(r) = e.chain().find_map(|c| c.downcast_ref::<reqwest::Error>()) {
        let status = r.status().map(|s| s.as_u16());
        let code = if r.is_timeout() {
            "timeout"
        } else if r.is_connect() {
            "network"
        } else if r.is_body() || r.is_decode() {
            "stream_interrupted"
        } else if status.is_some() {
            classify(status, "", "")
        } else {
            "network"
        };
        (code, status)
    } else if let Some(io) = e.chain().find_map(|c| c.downcast_ref::<std::io::Error>()) {
        use std::io::ErrorKind as K;
        match io.kind() {
            K::TimedOut => ("timeout", None),
            K::ConnectionReset | K::ConnectionAborted | K::BrokenPipe | K::UnexpectedEof => ("stream_interrupted", None),
            K::ConnectionRefused | K::NotConnected | K::AddrNotAvailable => ("network", None),
            _ => ("unknown", None),
        }
    } else {
        ("unknown", None)
    };
    let (retry, spoken) = failure_message(code);
    Failure { code, status, retry, spoken }
}

/// Les réglages conservent uniquement le code et le réaffichent dans la langue active.
pub(crate) fn failure_message(code: &str) -> (bool, &'static str) {
    match code {
        "context_length_exceeded" => (false, crate::i18n::tr("La conversation est trop longue pour le modèle.", "The conversation is too long for the model.")),
        "max_output_tokens" => (false, crate::i18n::tr("La réponse du modèle a été coupée, elle était trop longue.", "The model’s answer was too long and was cut off.")),
        "content_filter" => (false, crate::i18n::tr("Le modèle a refusé de répondre à cette demande.", "The model declined to answer this request.")),
        "quota" => (false, crate::i18n::tr("Le quota du service est épuisé.", "The service quota has been used up.")),
        "rate_limit" => (true, crate::i18n::tr("Le service est saturé de demandes, réessaie dans un instant.", "The service is busy. Please try again in a moment.")),
        "claude_missing" => (false, crate::i18n::tr("Commande Claude Code introuvable. Claude Desktop seul ne suffit pas. Vérifie le chemin de claude.exe.", "Claude Code command not found. Claude Desktop alone is not enough. Check the path to claude.exe.")),
        "claude_status" => (false, crate::i18n::tr("Claude Code est détecté, mais sa connexion est invérifiable. Vérifie claude auth status.", "Claude Code was found, but sign-in could not be verified. Check claude auth status.")),
        "claude_login" => (false, crate::i18n::tr("Claude Code n’est pas connecté à ton abonnement. Utilise claude auth login.", "Claude Code is not signed in to your subscription. Use claude auth login.")),
        "claude_catalog" => (false, crate::i18n::tr("Claude Code est connecté, mais la liste des modèles est indisponible. Vérifie sa version ou saisis l’identifiant.", "Claude Code is signed in, but the model list is unavailable. Check its version or enter the model ID.")),
        "claude_cli" => (false, crate::i18n::tr("Claude Code n’a pas pu répondre. Vérifie sa version, le modèle et ton quota.", "Claude Code could not answer. Check its version, the model and your quota.")),
        "not_configured" => (false, crate::i18n::tr("ChatGPT n’est pas connecté. Choisis un fournisseur dans Réglages, page Modèle.", "ChatGPT is not connected. Choose a provider in Settings, on the Model page.")),
        "auth" => (false, crate::i18n::tr("Accès au service impossible. Vérifie la connexion ou la clé dans Réglages, page Modèle.", "Cannot access the service. Check the connection or key in Settings, on the Model page.")),
        "timeout" => (true, crate::i18n::tr("Le service a mis trop de temps à répondre.", "The service took too long to respond.")),
        "network" => (true, crate::i18n::tr("Je n'arrive pas à joindre le service.", "I can’t reach the service.")),
        "server_error" => (true, crate::i18n::tr("Le service a un problème de son côté.", "The service is having trouble.")),
        "stream_interrupted" => (true, crate::i18n::tr("La réponse du service a été interrompue.", "The response was interrupted.")),
        "incomplete" => (true, crate::i18n::tr("La réponse du modèle est incomplète.", "The model’s response is incomplete.")),
        "model_not_found" => (false, crate::i18n::tr("Le modèle demandé n'est pas disponible.", "The requested model is unavailable.")),
        "invalid_request" => (false, crate::i18n::tr("Le service a refusé la requête.", "The service rejected the request.")),
        "provider_error" => (false, crate::i18n::tr("Le service a renvoyé une erreur.", "The service returned an error.")),
        _ => (false, crate::i18n::tr("Une erreur inattendue est survenue.", "An unexpected error occurred.")),
    }
}

/// Lit un flux SSE ligne par ligne jusqu'à ce que `on_line` renvoie `true`.
/// Un statut HTTP en échec devient une [`ProviderError`] lue dans le corps.
async fn read_sse(resp: reqwest::Response, mut on_line: impl FnMut(&str) -> bool) -> Result<()> {
    if !resp.status().is_success() {
        let status = resp.status().as_u16();
        let text: String = resp.text().await.unwrap_or_default().chars().take(16_000).collect();
        return Err(ProviderError::from_body(Some(status), &text).into());
    }
    let mut stream = resp.bytes_stream();
    // Octets en attente : un caractère UTF-8 peut être coupé entre deux paquets.
    let mut pending: Vec<u8> = Vec::new();
    while let Some(chunk) = stream.next().await {
        pending.extend_from_slice(&chunk.context("flux du fournisseur")?);
        let Some(nl) = pending.iter().rposition(|&b| b == b'\n') else { continue };
        let lines: Vec<u8> = pending.drain(..=nl).collect();
        if String::from_utf8_lossy(&lines).lines().any(&mut on_line) {
            return Ok(());
        }
    }
    // Dernière ligne sans saut de ligne final (ex. `data: [DONE]`).
    if !pending.is_empty() {
        let _ = String::from_utf8_lossy(&pending).lines().any(&mut on_line);
    }
    Ok(())
}

/// Assemble les événements SSE d'une réponse : texte, appels d'outils (les
/// fragments arrivent par index), usage.
#[derive(Default)]
struct SseParser {
    hide_tool_text: bool,
    content: String,
    calls: Vec<ToolCall>,
    prompt_tokens: Option<u64>,
    completion_tokens: Option<u64>,
    /// `[DONE]` reçu.
    done: bool,
    finish_reason: Option<String>,
    error: Option<ProviderError>,
}

impl SseParser {
    /// Traite une ligne ; renvoie `true` sur `[DONE]`.
    fn line(&mut self, line: &str, on_text: &mut impl FnMut(&str)) -> bool {
        let Some(data) = line.trim().strip_prefix("data:") else { return false };
        let data = data.trim();
        if data == "[DONE]" {
            self.done = true;
            return true;
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return false };
        // Erreur envoyée dans le flux, après un statut 200.
        if !v["error"].is_null() {
            self.error = Some(ProviderError::from_value(None, &v));
            return true;
        }
        if let Some(reason) = v["choices"][0]["finish_reason"].as_str() {
            self.finish_reason = Some(reason.to_string());
        }
        if let Some(pt) = v["usage"]["prompt_tokens"].as_u64() {
            self.prompt_tokens = Some(pt);
        }
        if let Some(ct) = v["usage"]["completion_tokens"].as_u64() {
            self.completion_tokens = Some(ct);
        }
        let delta = &v["choices"][0]["delta"];
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            self.content.push_str(text);
            if !self.hide_tool_text || (self.calls.is_empty() && delta["tool_calls"].as_array().is_none_or(Vec::is_empty)) {
                on_text(text);
            }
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

    /// Refuse une réponse en erreur, tronquée (`length`, filtre) ou dont le
    /// flux s'est arrêté sans `[DONE]` ni `finish_reason` : ses appels
    /// d'outils pourraient être incomplets.
    fn finish(mut self) -> Result<Reply> {
        if let Some(e) = self.error {
            return Err(e.into());
        }
        let reason = self.finish_reason.as_deref();
        match reason {
            None if !self.done => {
                return Err(ProviderError::new("stream_interrupted", None, "flux interrompu avant la fin").into())
            }
            Some("length") => return Err(ProviderError::new("max_output_tokens", None, "finish_reason=length").into()),
            Some("content_filter") => {
                return Err(ProviderError::new("content_filter", None, "finish_reason=content_filter").into())
            }
            _ => {}
        }
        self.calls.retain(|c| !c.name.is_empty());
        Ok(Reply { content: self.content, calls: self.calls, prompt_tokens: self.prompt_tokens, completion_tokens: self.completion_tokens })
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
            { "type": "text", "text": crate::i18n::tr("[capture d’écran]", "[screenshot]") },
            { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{jpeg_base64}") } }
        ]
    })
}

/// Faux fournisseur local pour les tests : une requête acceptée par `reply`.
#[cfg(test)]
pub(crate) struct MockProvider(tokio::net::TcpListener);

#[cfg(test)]
impl MockProvider {
    pub(crate) async fn new() -> (Self, Client) {
        use crate::i18n::tr;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect(tr("écoute locale", "local listen"));
        let addr = listener.local_addr().expect(tr("adresse locale", "local address"));
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .expect(tr("client HTTP", "HTTP client"));
        let client = Client {
            http,
            url: format!("http://{addr}/v1/chat/completions"),
            model: "mock".into(),
            effort: String::new(),
            api_key: None,
            session_id: "albertbot-mock".into(),
            codex: false,
        };
        (Self(listener), client)
    }

    /// Accepte une requête, vérifie l'absence d'`Authorization`, répond
    /// `status` + `body` bruts (SSE si 200, sinon JSON) et renvoie le JSON reçu.
    pub(crate) async fn reply(&self, status: u16, body: &str) -> Value {
        self.respond(status, body, false).await
    }

    pub(crate) fn decision_url(&self) -> String {
        format!("http://{}/api/v1/decisions", self.0.local_addr().unwrap())
    }

    pub(crate) async fn decision(&self, status: u16, body: &str) -> Value {
        self.respond(status, body, true).await
    }

    async fn respond(&self, status: u16, body: &str, decision: bool) -> Value {
        use crate::i18n::tr;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let exchange = async {
            let (mut sock, _) = self.0.accept().await.expect(tr("connexion du client", "client connection"));
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let head_end = loop {
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4; }
                assert!(buf.len() < 64 * 1024, "{}", tr("en-têtes trop longs", "headers too long"));
                let n = sock.read(&mut chunk).await.expect(tr("lecture de la requête", "request read"));
                assert!(n > 0, "{}", tr("requête tronquée", "truncated request"));
                buf.extend_from_slice(&chunk[..n]);
            };
            let head = String::from_utf8_lossy(&buf[..head_end]).to_ascii_lowercase();
            if decision {
                assert!(head.starts_with("post /api/v1/decisions "));
                assert!(head.lines().any(|l| l == "authorization: bearer mock-token"));
            } else {
                assert!(head.starts_with("post ") && head.lines().next().unwrap_or("").contains("/chat/completions"),
                    "{}", tr("requête inattendue", "unexpected request"));
                assert!(!head.lines().any(|l| l.starts_with("authorization:")), "{}", tr("en-tête Authorization présent", "Authorization header present"));
            }
            let len: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse().ok())
                .expect(tr("Content-Length absent", "Content-Length missing"));
            assert!(len <= 4 * 1024 * 1024, "{}", tr("corps trop long", "body too long"));
            while buf.len() < head_end + len {
                let n = sock.read(&mut chunk).await.expect(tr("lecture du corps", "body read"));
                assert!(n > 0, "{}", tr("corps tronqué", "truncated body"));
                buf.extend_from_slice(&chunk[..n]);
            }
            let request: Value = serde_json::from_slice(&buf[head_end..head_end + len]).expect(tr("JSON de la requête", "request JSON"));
            let kind = if !decision && status == 200 { "text/event-stream" } else { "application/json" };
            let response = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(response.as_bytes()).await.expect(tr("écriture de la réponse", "response write"));
            let _ = sock.shutdown().await;
            request
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), exchange)
            .await
            .expect(tr("délai du faux fournisseur dépassé", "mock provider timed out"))
    }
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
    fn sse_without_usage_never_invents_tokens() {
        let mut p = SseParser::default();
        let mut on = |_: &str| {};
        assert!(!p.line(r#"data: {"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#, &mut on));
        assert!(!p.line(r#"data: {"choices":[],"usage":{"prompt_tokens":"12","completion_tokens":null}}"#, &mut on));
        let r = p.finish().unwrap();
        assert_eq!((r.prompt_tokens, r.completion_tokens), (None, None));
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
            r#"data: {"choices":[],"usage":{"prompt_tokens":42,"completion_tokens":7}}"#,
            ": commentaire",
        ] {
            assert!(!p.line(line, &mut on));
        }
        assert!(p.line("data: [DONE]", &mut on));
        let r = p.finish().unwrap();
        assert_eq!(heard, "Bonjour");
        assert_eq!(r.content, "Bonjour");
        assert_eq!((r.prompt_tokens, r.completion_tokens), (Some(42), Some(7)));
        assert_eq!(
            r.calls,
            vec![ToolCall { id: "c1".into(), name: "file_read".into(), arguments: r#"{"path":"a"}"#.into() }]
        );
    }

    fn http(status: u16, body: &str) -> Failure {
        failure(&anyhow::Error::from(ProviderError::from_body(Some(status), body)))
    }

    #[test]
    fn http_errors_are_categorised_with_their_status() {
        let ctx = http(400, r#"{"error":{"message":"This model's maximum context length is 128000 tokens.","type":"invalid_request_error","param":"messages","code":"context_length_exceeded"}}"#);
        assert_eq!((ctx.code, ctx.status, ctx.retry), ("context_length_exceeded", Some(400), false));
        assert_eq!(http(400, r#"{"error":{"message":"Your input exceeds the context window of this model."}}"#).code, "context_length_exceeded");
        assert_eq!(http(429, r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached"}}"#).code, "quota");
        let rl = http(429, r#"{"error":{"message":"Rate limit reached","type":"requests","code":"rate_limit_exceeded"}}"#);
        assert_eq!((rl.code, rl.retry), ("rate_limit", true));
        assert_eq!(http(401, r#"{"detail":"Unauthorized"}"#).code, "auth");
        assert_eq!(http(404, r#"{"error":{"code":"model_not_found","message":"no"}}"#).code, "model_not_found");
        assert_eq!(http(400, r#"{"error":{"message":"bad","type":"invalid_request_error"}}"#).code, "invalid_request");
        let s = http(502, "<html>Bad Gateway</html>");
        assert_eq!((s.code, s.status, s.retry), ("server_error", Some(502), true));
        assert_eq!(http(504, "").code, "timeout");
        assert_eq!(http(413, "too large").code, "context_length_exceeded");
        // `param` va au journal, pas dans la catégorie.
        let p = ProviderError::from_body(Some(400), r#"{"error":{"message":"Unsupported value","type":"invalid_request_error","param":"max_output_tokens"}}"#);
        assert_eq!(p.code, "invalid_request");
        assert!(p.detail.contains("param=max_output_tokens"), "{}", p.detail);
    }

    #[test]
    fn nested_error_in_message_is_read() {
        let body = r#"{"error":{"message":"upstream: {\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"too long\"}}","type":"proxy_error"}}"#;
        assert_eq!(http(400, body).code, "context_length_exceeded");
        // Statut porté par l'objet d'erreur lui-même.
        let e = ProviderError::from_value(None, &json!({ "error": { "status": 503, "message": "x" } }));
        assert_eq!((e.code, e.status), ("server_error", Some(503)));
    }

    #[test]
    fn failure_never_speaks_provider_text_and_survives_context() {
        let e = anyhow::Error::from(ProviderError::from_body(Some(400), r#"{"error":{"message":"SECRET prompt text","code":"weird"}}"#))
            .context("tour vocal");
        let f = failure(&e);
        assert_eq!((f.code, f.status), ("invalid_request", Some(400)));
        assert!(!f.spoken.contains("SECRET") && !f.code.contains("weird"));
        // Le journal, lui, garde le détail et le statut.
        let log = format!("{e:#}");
        assert!(log.contains("HTTP 400") && log.contains("code=weird"), "{log}");

        let io = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::TimedOut)).context("flux du fournisseur");
        assert_eq!((failure(&io).code, failure(&io).retry), ("timeout", true));
        let other = failure(&anyhow::anyhow!("fournisseur « x » absent"));
        assert_eq!((other.code, other.retry, other.status), ("unknown", false, None));
        for code in ["context_length_exceeded", "max_output_tokens", "rate_limit", "stream_interrupted", "incomplete"] {
            let f = failure(&ProviderError::new(code, None, "").into());
            assert_eq!(f.code, code);
            assert_ne!(f.spoken, failure(&anyhow::anyhow!("x")).spoken);
        }
        assert!(transient(&ProviderError::new("stream_interrupted", None, "").into()));
        assert!(!transient(&ProviderError::new("context_length_exceeded", Some(400), "").into()));
    }

    #[test]
    fn detail_is_one_bounded_line() {
        let e = ProviderError::from_body(Some(500), &format!("ligne\nsuivante {}", "y".repeat(1000)));
        assert!(!e.detail.contains('\n') && e.detail.chars().count() <= 241);
    }

    fn chat(lines: &[&str]) -> Result<Reply> {
        let mut p = SseParser::default();
        for l in lines {
            if p.line(l, &mut |_| {}) {
                break;
            }
        }
        p.finish()
    }

    #[test]
    fn chat_stream_rejects_errors_and_truncation() {
        let call = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c","function":{"name":"file_write","arguments":"{\"pa"}}]}}]}"#;
        let cut = chat(&[call, r#"data: {"choices":[{"delta":{},"finish_reason":"length"}]}"#, "data: [DONE]"]);
        assert_eq!(failure(&cut.unwrap_err()).code, "max_output_tokens");
        assert_eq!(failure(&chat(&[call]).unwrap_err()).code, "stream_interrupted");
        let err = chat(&[r#"data: {"error":{"message":"overloaded","type":"server_error"}}"#]).unwrap_err();
        assert_eq!((failure(&err).code, failure(&err).retry), ("server_error", true));
        assert_eq!(
            failure(&chat(&[r#"data: {"choices":[{"delta":{},"finish_reason":"content_filter"}]}"#]).unwrap_err()).code,
            "content_filter"
        );
        // `finish_reason` sans `[DONE]` suffit ; `"error": null` n'est pas une erreur.
        let ok = chat(&[r#"data: {"error":null,"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#]).unwrap();
        assert_eq!(ok.content, "ok");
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
