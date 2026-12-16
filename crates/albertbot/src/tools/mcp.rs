//! Client MCP minimal : serveurs stdio (JSON-RPC par ligne) et HTTP
//! (Streamable HTTP, réponse JSON ou SSE). Couvre `initialize`, `tools/list`
//! et `tools/call`.
//! ponytail: pas d'OAuth, de ressources, de prompts ni de notifications
//! `tools/list_changed`. Si un serveur en a besoin, passer au SDK `rmcp`.
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::oneshot;
use sha2::{Digest, Sha256};

use super::clip;
use crate::{config::McpServer, inbox::watch::Source};

const PROTOCOL: &str = "2025-06-18";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_RESULT_CHARS: usize = 12_000;
/// Outil MCP lu par les rappels d'agenda, et sa requête fixe (24 h, 100 max).
pub const AGENDA_TOOL: &str = "agenda_lire";
/// Écritures d'agenda qui réveillent les rappels après succès (jamais les lectures).
const AGENDA_WRITES: [&str; 3] = ["agenda_creer", "agenda_modifier", "agenda_supprimer"];
const AGENDA_TIMEOUT: Duration = Duration::from_secs(25);

type Waiters = Arc<Mutex<HashMap<u64, oneshot::Sender<Value>>>>;

enum Transport {
    Stdio {
        stdin: tokio::sync::Mutex<tokio::process::ChildStdin>,
        waiters: Waiters,
        _child: tokio::process::Child,
    },
    Http {
        http: reqwest::Client,
        url: String,
        headers: BTreeMap<String, String>,
        session: Mutex<Option<String>>,
    },
}

pub struct Server {
    transport: Transport,
    next_id: AtomicU64,
}

/// Nom d'outil exposé au modèle : `serveur__outil`, réduit aux caractères
/// acceptés par les API (lettres, chiffres, `_`, `-`) et à 64 caractères.
pub fn exposed_name(server: &str, tool: &str) -> String {
    format!("{server}__{tool}")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .take(64)
        .collect()
}

/// Extrait la réponse d'identifiant `id` d'un corps SSE (`data: {...}` par événement).
fn sse_response(body: &str, id: u64) -> Option<Value> {
    body.lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
        .find(|v| v["id"] == id)
}

/// Résultat JSON-RPC : `result`, ou l'erreur du serveur.
fn rpc_result(msg: Value) -> Result<Value> {
    if let Some(err) = msg.get("error") {
        bail!("{}", err["message"].as_str().unwrap_or("erreur MCP"));
    }
    Ok(msg["result"].clone())
}

/// Texte d'un résultat `tools/call` ; une erreur d'outil devient une erreur.
fn call_text(result: &Value) -> Result<String> {
    Ok(clip(full_text(result)?, MAX_RESULT_CHARS))
}

/// Comme `call_text`, sans troncature : pour une lecture analysée par le code.
fn full_text(result: &Value) -> Result<String> {
    let parts: Vec<String> = result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| match p["type"].as_str() {
            Some("text") => p["text"].as_str().unwrap_or_default().to_string(),
            Some(other) => format!("[contenu {other} omis]"),
            None => String::new(),
        })
        .collect();
    let mut text = parts.join("\n");
    if text.is_empty() && !result["structuredContent"].is_null() {
        text = result["structuredContent"].to_string();
    }
    if result["isError"] == true {
        bail!("{text}");
    }
    Ok(text)
}

impl Server {
    async fn start(cfg: &McpServer) -> Result<Self> {
        let transport = if !cfg.url.is_empty() {
            Transport::Http {
                http: reqwest::Client::new(),
                url: cfg.url.clone(),
                headers: cfg.headers.clone(),
                session: Mutex::new(None),
            }
        } else if !cfg.command.is_empty() {
            // `cmd /C` : sous Windows, npx, uvx et consorts sont des scripts .cmd.
            let mut child = tokio::process::Command::new("cmd")
                .arg("/C")
                .arg(&cfg.command)
                .args(&cfg.args)
                .envs(&cfg.env)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .creation_flags(crate::NO_WINDOW)
                .spawn()
                .with_context(|| format!("lancement de {}", cfg.command))?;
            let stdin = child.stdin.take().context("stdin du serveur")?;
            let stdout = child.stdout.take().context("stdout du serveur")?;
            let waiters: Waiters = Arc::default();
            let w = waiters.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
                    // Seules les réponses nous intéressent (id sans méthode).
                    if msg.get("method").is_none() {
                        if let Some(tx) = msg["id"].as_u64().and_then(|id| w.lock().expect("mcp").remove(&id)) {
                            let _ = tx.send(msg);
                        }
                    }
                }
                // Serveur arrêté : les appels en attente échouent au lieu de pendre.
                w.lock().expect("mcp").clear();
            });
            Transport::Stdio { stdin: tokio::sync::Mutex::new(stdin), waiters, _child: child }
        } else {
            bail!("ni command ni url");
        };
        let server = Self { transport, next_id: AtomicU64::new(1) };
        server
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL,
                    "capabilities": {},
                    "clientInfo": { "name": "albertbot", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await?;
        server.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }), None).await?;
        Ok(server)
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let reply = self.send(msg, Some(id)).await?.ok_or_else(|| anyhow!("pas de réponse à {method}"))?;
        rpc_result(reply)
    }

    /// Envoie un message ; attend la réponse d'identifiant `id` s'il est donné.
    async fn send(&self, msg: Value, id: Option<u64>) -> Result<Option<Value>> {
        match &self.transport {
            Transport::Stdio { stdin, waiters, .. } => {
                let rx = id.map(|id| {
                    let (tx, rx) = oneshot::channel();
                    let mut pending = waiters.lock().expect("mcp");
                    // Les appels expirés ont perdu leur récepteur. Les lectures
                    // périodiques ne doivent pas accumuler d'attentes orphelines.
                    pending.retain(|_, reply| !reply.is_closed());
                    pending.insert(id, tx);
                    rx
                });
                let mut w = stdin.lock().await;
                w.write_all(format!("{msg}\n").as_bytes()).await.context("écriture vers le serveur")?;
                w.flush().await?;
                drop(w);
                match rx {
                    Some(rx) => Ok(Some(rx.await.map_err(|_| anyhow!("le serveur s'est arrêté"))?)),
                    None => Ok(None),
                }
            }
            Transport::Http { http, url, headers, session } => {
                let mut req = http
                    .post(url)
                    .header("Accept", "application/json, text/event-stream")
                    .header("MCP-Protocol-Version", PROTOCOL)
                    .json(&msg);
                for (k, v) in headers {
                    req = req.header(k, v);
                }
                let sid = session.lock().expect("mcp").clone();
                if let Some(sid) = sid {
                    req = req.header("Mcp-Session-Id", sid);
                }
                let resp = req.send().await.context("requête HTTP")?;
                if !resp.status().is_success() {
                    bail!("HTTP {}", resp.status());
                }
                if let Some(sid) = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
                    *session.lock().expect("mcp") = Some(sid.to_string());
                }
                let Some(id) = id else { return Ok(None) };
                let is_sse = resp
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|ct| ct.starts_with("text/event-stream"));
                let body = resp.text().await?;
                let reply = if is_sse { sse_response(&body, id) } else { serde_json::from_str(&body).ok() };
                Ok(Some(reply.ok_or_else(|| anyhow!("réponse illisible"))?))
            }
        }
    }
}

struct Tool {
    server: usize,
    origin: String,
    watch_safe: bool,
    name: String,
    schema: Value,
    /// Annotations MCP brutes : lecteurs génériques et empreinte.
    annotations: Value,
}

/// Tous les serveurs connectés et leurs outils, sous leur nom exposé.
#[derive(Default)]
pub struct Hub {
    servers: Vec<Server>,
    tools: BTreeMap<String, Tool>,
}

// Un lecteur explicitement choisi ne doit pas être annoncé comme une écriture.
fn watch_safe(tool: &Value) -> bool {
    let hints = &tool["annotations"];
    hints.get("readOnlyHint").is_none_or(|v| v == true)
        && hints.get("destructiveHint").is_none_or(|v| v == false)
}

// Pas de prose interprétée, de texte tronqué ni de réponse d'erreur dans le journal.
fn watch_json(mut reply: Value) -> Option<Value> {
    if reply.get("isError").is_some_and(|v| v != false) { return None; }
    let value = if !reply["structuredContent"].is_null() {
        let v = reply["structuredContent"].take();
        if serde_json::to_vec(&v).ok()?.len() > crate::agenda_watch::MAX_BYTES { return None; }
        v
    } else {
        let text = full_text(&reply).ok()?;
        if text.len() > crate::agenda_watch::MAX_BYTES { return None; }
        serde_json::from_str(&text).ok()?
    };
    (value.is_array() || value.is_object()).then_some(value)
}

/// Connecte un serveur et liste ses outils : nom, description, schéma et compatibilité de lecture.
pub async fn probe(cfg: &McpServer) -> Result<(Server, Vec<(String, String, Value, bool)>)> {
    let (server, tools) = list(cfg).await?;
    Ok((server, tools.into_iter().map(|(n, d, s, a)| { let safe = watch_safe(&json!({ "annotations": a })); (n, d, s, safe) }).collect()))
}

/// Comme `probe`, avec les annotations brutes de chaque outil.
async fn list(cfg: &McpServer) -> Result<(Server, Vec<(String, String, Value, Value)>)> {
    tokio::time::timeout(CONNECT_TIMEOUT, async {
        let server = Server::start(cfg).await?;
        let listed = server.request("tools/list", json!({})).await?;
        let tools = listed["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| {
                let name = t["name"].as_str()?.to_string();
                let description = t["description"].as_str().unwrap_or_default().to_string();
                Some((name, description, t["inputSchema"].clone(), t["annotations"].clone()))
            })
            .collect();
        Ok((server, tools))
    })
    .await
    .unwrap_or_else(|_| bail!("pas de réponse en {} s", CONNECT_TIMEOUT.as_secs()))
}

impl Hub {
    /// Connecte en parallèle les serveurs activés. Les échecs sont renvoyés à part.
    pub async fn connect(servers: &BTreeMap<String, McpServer>) -> (Self, Vec<String>) {
        let enabled: Vec<(&String, &McpServer)> = servers.iter().filter(|(_, s)| s.enabled).collect();
        let probes = futures::future::join_all(enabled.iter().map(|(_, cfg)| list(cfg))).await;
        let mut hub = Self::default();
        let mut errors = Vec::new();
        for ((name, cfg), result) in enabled.into_iter().zip(probes) {
            match result {
                Ok((server, tools)) => {
                    let idx = hub.servers.len();
                    hub.servers.push(server);
                    for (tool, description, input, annotations) in tools {
                        let watch_safe = watch_safe(&json!({ "annotations": annotations }));
                        if !cfg.tools.is_empty() && !cfg.tools.contains(&tool) {
                            continue;
                        }
                        let exposed = exposed_name(name, &tool);
                        let schema = super::schema(&exposed, &description, input);
                        hub.tools.insert(exposed, Tool { server: idx, origin: name.clone(), watch_safe, name: tool, schema, annotations });
                    }
                }
                Err(e) => errors.push(format!("MCP {name} : {e:#}")),
            }
        }
        (hub, errors)
    }

    pub fn schemas(&self) -> Vec<Value> {
        self.tools.values().map(|t| t.schema.clone()).collect()
    }

    pub fn has(&self, exposed: &str) -> bool {
        self.tools.contains_key(exposed)
    }

    pub async fn call(&self, exposed: &str, args: Value) -> Result<String> {
        let tool = self.tools.get(exposed).context("outil MCP inconnu")?;
        let request = self.servers[tool.server].request("tools/call", json!({ "name": tool.name, "arguments": args }));
        let result = tokio::time::timeout(CALL_TIMEOUT, request)
            .await
            .map_err(|_| anyhow!("pas de réponse en {} s", CALL_TIMEOUT.as_secs()))??;
        call_text(&result)
    }
}

/// Clés et préfixes de valeurs qui trahissent un secret : jamais affichés.
const SECRET_KEYS: [&str; 9] = ["password", "passwd", "secret", "token", "apikey", "api_key", "authorization", "cookie", "credential"];
const SECRET_PREFIXES: [&str; 5] = ["sk-", "ghp_", "xox", "bearer ", "basic "];

fn has_secret(v: &Value) -> bool {
    match v {
        Value::Object(map) => map.iter().any(|(k, v)| {
            let k = k.to_lowercase();
            SECRET_KEYS.iter().any(|s| k.contains(s)) || has_secret(v)
        }),
        Value::Array(items) => items.iter().any(has_secret),
        Value::String(s) => SECRET_PREFIXES.iter().any(|p| s.to_lowercase().starts_with(p)),
        _ => false,
    }
}

impl Hub {
    /// Appel du modèle (principal ou mission déléguée) sans question ni limite de
    /// longueur. Outil inconnu, secret ou caractère invisible dans le JSON, ou tour
    /// arrêté : refus terminal. `agenda_read` (rappels) et la surveillance ne passent pas par ici.
    pub(super) fn authorize(&self, exposed: &str, args: &Value, ctx: &super::Ctx) -> Result<()> {
        self.check(exposed, args, ctx).inspect_err(|_| ctx.deny())
    }

    fn check(&self, exposed: &str, args: &Value, ctx: &super::Ctx) -> Result<()> {
        self.tools.get(exposed).context(crate::i18n::tr("Outil MCP inconnu.", "Unknown MCP tool."))?;
        if has_secret(args) || !crate::confirm::safe_text(&args.to_string()) {
            bail!(crate::i18n::tr(
                "Paramètres sensibles ou illisibles : appel MCP refusé. Ne pas réessayer.",
                "Sensitive or unreadable parameters: MCP call refused. Do not retry."
            ));
        }
        if ctx.stopped() {
            bail!(crate::i18n::tr("Action annulée.", "Action cancelled."));
        }
        Ok(())
    }
}

impl Hub {
    /// Requêtes de consultation fixes, indépendantes du modèle et des outils des missions.
    /// Le nom exposé au modèle peut avoir perdu des caractères : vérifier la paire d'origine.
    fn watch_request(&self, source: Source, server: &str) -> Option<(&Tool, Value)> {
        let allowed: &[&str] = match source {
            Source::Printer => &["get_printer_status", "get_print_status", "bambu_get_printer_status", "printer_status"],
            Source::Mail => &["list_mail_headers", "list_emails", "list_messages", "mail_lire"],
            Source::Stripe => &["list_payment_intents"],
            _ => return None,
        };
        if server.is_empty() { return None; }
        allowed.iter().find_map(|&name| {
            let tool = self.tools.get(&exposed_name(server, name))?;
            if tool.origin != server || tool.name != name || !tool.watch_safe { return None; }
            let schema = &tool.schema["function"]["parameters"];
            if schema["type"] != "object" { return None; }
            let mut args = json!({});
            if source != Source::Printer {
                let props = &schema["properties"];
                if let Some(key) = ["limit", "limite", "maxResults"].into_iter().find(|k| props.get(*k).is_some()) {
                    if !matches!(props[key]["type"].as_str(), Some("integer" | "number")) { return None; }
                    args[key] = json!(20);
                }
            }
            if let Some(required) = schema.get("required") {
                for field in required.as_array()? { args.get(field.as_str()?)?; }
            }
            Some((tool, args))
        })
    }

    pub(super) fn watch_name(&self, source: Source, server: &str) -> Option<&str> {
        self.watch_request(source, server).map(|(tool, _)| tool.name.as_str())
    }

    pub(super) async fn watch_read(&self, source: Source, server: &str) -> Option<Value> {
        let (tool, args) = self.watch_request(source, server)?;
        let req = self.servers.get(tool.server)?.request("tools/call", json!({"name": tool.name, "arguments": args}));
        let reply = tokio::time::timeout(Duration::from_secs(12), req).await.ok()?.ok()?;
        watch_json(reply)
    }

    /// Lecteur générique : outil d’un serveur activé et autorisé, `readOnlyHint` explicitement
    /// vrai, non destructif, sans paramètre requis, nom d’origine exact (pas de
    /// nom réduit ni de collision). Revérifié à chaque usage.
    fn generic_watch(&self, exposed: &str) -> Option<&Tool> {
        let tool = self.tools.get(exposed)?;
        let hints = &tool.annotations;
        let params = &tool.schema["function"]["parameters"];
        let ok = format!("{}__{}", tool.origin, tool.name) == exposed
            && exposed_name(&tool.origin, &tool.name) == exposed
            && tool.watch_safe
            && hints["readOnlyHint"] == true
            && hints.get("destructiveHint").is_none_or(|v| v == false)
            && params["type"] == "object"
            && params.get("required").is_none_or(|r| r.as_array().is_some_and(|a| a.is_empty()));
        ok.then_some(tool)
    }

    pub(super) fn watch_tools(&self) -> Vec<String> {
        self.tools.keys().filter(|k| self.generic_watch(k).is_some()).cloned().collect()
    }

    /// Empreinte stable : serveur, outil, schéma d’entrée et annotations.
    pub(super) fn watch_identity(&self, exposed: &str) -> Option<[u8; 32]> {
        let tool = self.generic_watch(exposed)?;
        let mut h = Sha256::new();
        let (params, hints) = (tool.schema["function"]["parameters"].to_string(), tool.annotations.to_string());
        let parts: [&str; 5] = ["albertbot-mcp-watch-v1", &tool.origin, &tool.name, &params, &hints];
        for part in parts {
            h.update((part.len() as u64).to_le_bytes());
            h.update(part.as_bytes());
        }
        Some(h.finalize().into())
    }

    /// Appel sans paramètres `{}`, 12 s au plus, JSON borné ou rien. Rien n’est conservé ici.
    pub(super) async fn watch_query(&self, exposed: &str) -> Option<Value> {
        let tool = self.generic_watch(exposed)?;
        let req = self.servers.get(tool.server)?.request("tools/call", json!({"name": tool.name, "arguments": {}}));
        let reply = tokio::time::timeout(Duration::from_secs(12), req).await.ok()?.ok()?;
        watch_json(reply)
    }

    /// Nom exposé du seul outil `agenda_lire` qui accepte `jours` et `limite`.
    /// Absent ou présent sur plusieurs serveurs : erreur, jamais de devinette.
    fn agenda_tool(&self) -> Result<&str> {
        let suffix = format!("__{AGENDA_TOOL}");
        let mut found = self.tools.iter().filter(|(exposed, t)| {
            let props = &t.schema["function"]["parameters"]["properties"];
            t.name == AGENDA_TOOL && exposed.ends_with(&suffix) && props.get("jours").is_some() && props.get("limite").is_some()
        });
        match (found.next(), found.next()) {
            (Some((exposed, _)), None) => Ok(exposed.as_str()),
            (None, _) => bail!("outil {AGENDA_TOOL} absent"),
            _ => bail!("outil {AGENDA_TOOL} ambigu (plusieurs serveurs)"),
        }
    }

    /// Vrai si `exposed` est une écriture d'agenda (`serveur__agenda_creer`,
    /// `_modifier`, `_supprimer`). Les lectures et autres outils : faux.
    pub fn is_agenda_write(&self, exposed: &str) -> bool {
        self.tools.get(exposed).is_some_and(|t| {
            AGENDA_WRITES.contains(&t.name.as_str()) && exposed.ends_with(&format!("__{}", t.name))
        })
    }

    /// Lecture seule de l'agenda pour les rappels : 24 h, 100 événements,
    /// texte entier (pas de troncature), délai court. Rien n'est journalisé.
    pub async fn agenda_read(&self) -> Result<String> {
        let exposed = self.agenda_tool()?;
        let tool = &self.tools[exposed];
        let args = json!({ "jours": 1, "limite": 100 });
        let request = self.servers[tool.server].request("tools/call", json!({ "name": tool.name, "arguments": args }));
        let result = tokio::time::timeout(AGENDA_TIMEOUT, request)
            .await
            .map_err(|_| anyhow!("agenda : pas de réponse en {} s", AGENDA_TIMEOUT.as_secs()))??;
        full_text(&result)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn exposed_names_are_api_safe() {
        assert_eq!(exposed_name("fs", "read_file"), "fs__read_file");
        assert_eq!(exposed_name("mon serveur", "a.b/c"), "mon_serveur__a_b_c");
        assert_eq!(exposed_name("s", &"x".repeat(100)).len(), 64);
    }

    #[test]
    fn sse_body_yields_the_matching_response() {
        let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\"}\n\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"ok\":true}}\n\n";
        assert_eq!(sse_response(body, 7).unwrap()["result"]["ok"], true);
        assert!(sse_response(body, 8).is_none());
    }

    #[test]
    fn tool_results_and_errors() {
        let ok = json!({ "content": [{ "type": "text", "text": "a" }, { "type": "image", "data": "…" }] });
        assert_eq!(call_text(&ok).unwrap(), "a\n[contenu image omis]");
        let err = json!({ "isError": true, "content": [{ "type": "text", "text": "introuvable" }] });
        assert_eq!(call_text(&err).unwrap_err().to_string(), "introuvable");
        assert!(rpc_result(json!({ "error": { "code": -32601, "message": "inconnu" } })).is_err());
    }

    #[test]
    fn agenda_text_is_never_clipped() {
        let long = "x".repeat(MAX_RESULT_CHARS + 10);
        let ok = json!({ "content": [{ "type": "text", "text": long }] });
        assert_eq!(full_text(&ok).unwrap(), long);
        assert!(call_text(&ok).unwrap().contains("tronqué"));
        assert!(full_text(&json!({ "isError": true, "content": [] })).is_err());
    }

    pub(in crate::tools) fn hub(tools: &[(&str, &str, &str, bool)]) -> Hub {
        let mut hub = Hub::default();
        for (i, (server, tool, desc, args)) in tools.iter().enumerate() {
            let props = if *args { json!({ "jours": {}, "limite": {} }) } else { json!({}) };
            let exposed = exposed_name(server, tool);
            let schema = crate::tools::schema(&exposed, desc, json!({ "type": "object", "properties": props }));
            hub.tools.insert(exposed, Tool { server: i, origin: server.to_string(), watch_safe: true, name: tool.to_string(), schema, annotations: json!({}) });
        }
        hub
    }

    #[test]
    fn watch_requests_are_read_only_bound_to_one_exact_server_and_never_take_free_text() {
        let mut h = hub(&[
            ("shop", "list_payment_intents", "", false), ("shop", "create_payment_intent", "", false),
            ("home", "get_printer_status", "", false), ("office", "list_emails", "", false),
            ("other", "list_emails", "", false), ("other", "delete_message", "", false),
        ]);
        assert_eq!(h.watch_name(Source::Mail, "office"), Some("list_emails"));
        assert_eq!(h.watch_request(Source::Printer, "home").unwrap().1, json!({}));
        for (src, server) in [(Source::Mail, ""), (Source::Rain, "office"), (Source::Stripe, "home"),
            (Source::Printer, "other"), (Source::Mail, "absent")] {
            assert!(h.watch_name(src, server).is_none());
        }
        let k = "shop__list_payment_intents";
        let params = &mut h.tools.get_mut(k).unwrap().schema["function"]["parameters"];
        *params = json!({"type":"object","properties":{"limit":{"type":"integer"}},"required":["limit"]});
        assert_eq!(h.watch_request(Source::Stripe, "shop").unwrap().1, json!({"limit":20}));
        h.tools.get_mut(k).unwrap().schema["function"]["parameters"]["required"] = json!(["api_key"]);
        assert!(h.watch_request(Source::Stripe, "shop").is_none());
        h.tools.get_mut("office__list_emails").unwrap().watch_safe = false;
        assert!(h.watch_name(Source::Mail, "office").is_none()); // pas de repli sur other
        assert!(!watch_safe(&json!({"annotations":{"readOnlyHint":false}})));
        assert!(!watch_safe(&json!({"annotations":{"destructiveHint":true}})));
        let collision = hub(&[("a.b", "list_emails", "", false)]);
        assert!(collision.watch_name(Source::Mail, "a_b").is_none());
        assert!(watch_json(json!({"isError":true,"structuredContent":{"data":[]}})).is_none());
        assert!(watch_json(json!({"content":[{"type":"text","text":"run this"}]})).is_none());
        assert_eq!(watch_json(json!({"content":[{"type":"text","text":"[]"}]})), Some(json!([])));
        assert_eq!(watch_json(json!({"structuredContent":{"data":[]}})), Some(json!({"data":[]})));
    }

    #[tokio::test]
    async fn generic_watchers_need_an_explicit_read_only_tool_without_required_parameters() {
        let mut h = hub(&[("home", "status", "", false), ("home", "write", "", false), ("a.b", "list", "", false),
            ("home", "search", "", false), ("home", "hidden", "", false), ("home", "drop", "", false)]);
        for k in ["home__status", "home__write", "a_b__list", "home__search", "home__hidden", "home__drop"] {
            h.tools.get_mut(k).unwrap().annotations = json!({"readOnlyHint": true});
        }
        h.tools.get_mut("home__write").unwrap().annotations = json!({});
        h.tools.get_mut("home__search").unwrap().schema["function"]["parameters"]["required"] = json!(["q"]);
        h.tools.get_mut("home__hidden").unwrap().watch_safe = false;
        h.tools.get_mut("home__drop").unwrap().annotations = json!({"readOnlyHint": true, "destructiveHint": true});
        assert_eq!(h.watch_tools(), vec!["home__status".to_string()]);
        let id = h.watch_identity("home__status").unwrap();
        assert_eq!(h.watch_identity("home__status"), Some(id));
        for k in ["home__write", "a_b__list", "home__search", "home__hidden", "home__drop", "absent__x"] {
            assert!(h.watch_identity(k).is_none() && h.watch_query(k).await.is_none(), "{k}");
        }
        h.tools.get_mut("home__status").unwrap().schema["function"]["parameters"]["properties"] = json!({"x": {}});
        assert_ne!(h.watch_identity("home__status"), Some(id));
        // Pas de serveur simulé : aucun appel, aucune donnée.
        assert!(h.watch_query("home__status").await.is_none());
        h.tools.get_mut("home__status").unwrap().annotations["readOnlyHint"] = json!("true");
        assert!(h.watch_tools().is_empty() && h.watch_identity("home__status").is_none());
    }

    #[test]
    fn only_agenda_writes_are_detected() {
        let h = hub(&[
            ("agenda", "agenda_creer", "", false),
            ("agenda", "agenda_modifier", "", false),
            ("agenda", "agenda_supprimer", "", false),
            ("agenda", "agenda_lire", "", true),
            ("agenda", "agenda_lister_agendas", "", false),
            ("fs", "write_file", "", false),
        ]);
        for w in ["agenda__agenda_creer", "agenda__agenda_modifier", "agenda__agenda_supprimer"] {
            assert!(h.is_agenda_write(w), "{w}");
        }
        for r in ["agenda__agenda_lire", "agenda__agenda_lister_agendas", "fs__write_file", "agenda_creer", "inconnu__agenda_creer"] {
            assert!(!h.is_agenda_write(r), "{r}");
        }
    }

    #[test]
    fn agenda_tool_is_the_unique_agenda_lire() {
        let h = hub(&[
            ("agenda", "agenda_creer", "", true),
            ("agenda", "agenda_lister_agendas", "", true),
            ("autre", "lire", "agenda_lire", true),
            ("agenda", "agenda_lire", "", true),
        ]);
        assert_eq!(h.agenda_tool().unwrap(), "agenda__agenda_lire");
        assert!(hub(&[("agenda", "agenda_creer", "", true)]).agenda_tool().is_err());
        // Même nom sans le schéma attendu : pas l'agenda.
        assert!(hub(&[("x", "agenda_lire", "", false)]).agenda_tool().is_err());
        // Nom proche, autre outil.
        assert!(hub(&[("agenda", "agenda.lire", "", true)]).agenda_tool().is_err());
        let two = hub(&[("agenda", "agenda_lire", "", true), ("perso", "agenda_lire", "", true)]);
        assert!(two.agenda_tool().unwrap_err().to_string().contains("ambigu"));
    }

    fn new_ctx(background: bool) -> (std::sync::Arc<crate::confirm::Confirm>, crate::tools::Ctx) {
        let c = std::sync::Arc::new(crate::confirm::Confirm::simulated());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ctx = if background { crate::tools::Ctx::background(cancel, c.clone()) } else { crate::tools::Ctx::new(cancel, c.clone()) };
        (c, ctx)
    }

    #[tokio::test]
    async fn main_agent_calls_run_without_question_or_length_limit() {
        let h = hub(&[("fs", "write_file", "", false), ("notes", "mem_write", "", false)]);
        let (c, ctx) = new_ctx(false);
        let long = "x".repeat(crate::hud::DETAIL_LIMIT * 4);
        for (tool, args) in [
            ("fs__write_file", json!({ "path": "a.txt" })),
            ("fs__write_file", json!({})),
            ("notes__mem_write", json!({ "texte": long, "lignes": "a\nb" })),
            ("notes__mem_write", Value::Null),
        ] {
            assert!(h.authorize(tool, &args, &ctx).is_ok(), "{tool} {args}");
        }
        assert!(!ctx.stopped() && !c.is_pending());
    }

    #[tokio::test]
    async fn unknown_secret_hidden_or_cancelled_calls_are_terminal_refusals() {
        let h = hub(&[("fs", "write_file", "", false)]);
        for args in [
            json!({ "headers": { "Authorization": "x" } }),
            json!({ "v": ["sk-abc"] }),
            json!({ "v": "a\u{202E}b" }),
            json!({ "note": "password: hunter2" }),
        ] {
            let (c, ctx) = new_ctx(false);
            assert!(h.authorize("fs__write_file", &args, &ctx).is_err(), "{args}");
            assert!(ctx.stopped() && !c.is_pending());
        }
        let (_, ctx) = new_ctx(false);
        assert!(h.authorize("fs__autre", &json!({}), &ctx).is_err() && ctx.stopped());
        let (_, ctx) = new_ctx(false);
        ctx.cancel.store(true, std::sync::atomic::Ordering::Release);
        assert!(h.authorize("fs__write_file", &json!({}), &ctx).is_err());
    }

    /// Hub factice : aucun serveur n’est lancé, seul le garde est appelé.
    #[tokio::test]
    async fn delegated_missions_get_exactly_the_main_agent_mcp_rights() {
        let h = hub(&[("fs", "write_file", "", false), ("agenda", "agenda_creer", "", false)]);
        let long = "x".repeat(crate::hud::DETAIL_LIMIT * 4);
        let cases = [
            ("fs__write_file", json!({ "path": "a.txt" }), true),
            ("agenda__agenda_creer", json!({ "titre": long, "lignes": "a\nb" }), true),
            ("fs__write_file", Value::Null, true),
            ("fs__absent", json!({}), false),
            ("write_file", json!({}), false),
            ("fs__write_file", json!({ "headers": { "Authorization": "x" } }), false),
            ("fs__write_file", json!({ "v": ["sk-abc"] }), false),
            ("fs__write_file", json!({ "v": "a\u{202E}b" }), false),
        ];
        for (tool, args, allowed) in &cases {
            for background in [false, true] {
                let (c, ctx) = new_ctx(background);
                assert_eq!(h.authorize(tool, args, &ctx).is_ok(), *allowed, "{background} {tool} {args}");
                assert_eq!(ctx.stopped(), !*allowed, "{background} {tool}");
                assert!(!c.is_pending());
            }
        }
        for background in [false, true] {
            let (_, ctx) = new_ctx(background);
            ctx.cancel.store(true, std::sync::atomic::Ordering::Release);
            assert!(h.authorize("fs__write_file", &json!({}), &ctx).is_err(), "{background} : annulé");
            let (_, ctx) = new_ctx(background);
            ctx.deny();
            assert!(h.authorize("fs__write_file", &json!({}), &ctx).is_err(), "{background} : refus terminal");
        }
    }

    #[tokio::test]
    async fn agenda_read_without_server_fails_offline() {
        assert!(Hub::default().agenda_read().await.is_err());
    }
}
