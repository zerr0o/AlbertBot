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

use super::clip;
use crate::config::McpServer;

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
    /// Nom du serveur dans les réglages, montré dans la question d'accord.
    origin: String,
    name: String,
    schema: Value,
}

/// Tous les serveurs connectés et leurs outils, sous leur nom exposé.
#[derive(Default)]
pub struct Hub {
    servers: Vec<Server>,
    tools: BTreeMap<String, Tool>,
}

/// Connecte un serveur et liste ses outils : (nom, description, schéma d'entrée).
pub async fn probe(cfg: &McpServer) -> Result<(Server, Vec<(String, String, Value)>)> {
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
                Some((name, description, t["inputSchema"].clone()))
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
        let probes = futures::future::join_all(enabled.iter().map(|(_, cfg)| probe(cfg))).await;
        let mut hub = Self::default();
        let mut errors = Vec::new();
        for ((name, cfg), result) in enabled.into_iter().zip(probes) {
            match result {
                Ok((server, tools)) => {
                    let idx = hub.servers.len();
                    hub.servers.push(server);
                    for (tool, description, input) in tools {
                        if !cfg.tools.is_empty() && !cfg.tools.contains(&tool) {
                            continue;
                        }
                        let exposed = exposed_name(name, &tool);
                        let schema = super::schema(&exposed, &description, input);
                        hub.tools.insert(exposed, Tool { server: idx, origin: name.clone(), name: tool, schema });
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
    /// Question (parlée, affichée) pour CET appel : serveur, outil et paramètres
    /// complets. Inconnu, secret ou trop long pour le HUD : refus, jamais de troncature.
    fn question(&self, exposed: &str, args: &Value) -> Result<(String, String)> {
        let tool = self.tools.get(exposed).context(crate::i18n::tr("Outil MCP inconnu.", "Unknown MCP tool."))?;
        if has_secret(args) {
            bail!(crate::i18n::tr(
                "Paramètres sensibles : appel MCP refusé sans question. Ne pas réessayer.",
                "Sensitive parameters: MCP call refused without asking. Do not retry."
            ));
        }
        let params = match args {
            Value::Null => String::new(),
            Value::Object(m) if m.is_empty() => String::new(),
            other => other.to_string(),
        };
        let (server, name) = (&tool.origin, &tool.name);
        let shown = if params.is_empty() {
            crate::tr_fmt!("MCP {server} : exécuter l’outil {name} sans paramètre ?", "MCP {server}: run tool {name} with no parameters?")
        } else {
            crate::tr_fmt!("MCP {server} : exécuter l’outil {name} avec {params} ?", "MCP {server}: run tool {name} with {params}?")
        };
        if !crate::confirm::displayable(&shown) {
            bail!(crate::i18n::tr(
                "Appel MCP trop long ou illisible pour être confirmé : refusé. Ne pas réessayer.",
                "MCP call too long or unreadable to confirm: refused. Do not retry."
            ));
        }
        let spoken = crate::tr_fmt!("Exécuter l’outil {name} du serveur {server} ?", "Run tool {name} from server {server}?");
        Ok((spoken, shown))
    }

    /// Un accord unique pour cet appel du modèle. Arrière-plan, refus ou annulation :
    /// refus terminal. `agenda_read` (rappels) ne passe pas par ici.
    pub(super) async fn authorize(&self, exposed: &str, args: &Value, ctx: &super::Ctx) -> Result<()> {
        let (spoken, shown) = self.question(exposed, args).inspect_err(|_| ctx.deny())?;
        ctx.require(&spoken, &shown).await
    }
}

impl Hub {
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
            hub.tools.insert(exposed, Tool { server: i, origin: server.to_string(), name: tool.to_string(), schema });
        }
        hub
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

    #[test]
    fn question_names_server_tool_and_every_parameter() {
        let h = hub(&[("fs", "write_file", "", false)]);
        let (spoken, shown) = h.question("fs__write_file", &json!({ "path": "a.txt" })).unwrap();
        assert!(shown.contains("fs") && shown.contains("write_file") && shown.contains(r#"{"path":"a.txt"}"#), "{shown}");
        assert!(spoken.contains("write_file") && !spoken.contains("a.txt"));
        assert!(h.question("fs__write_file", &json!({})).unwrap().1.contains("write_file"));
    }

    #[test]
    fn unknown_secret_long_or_hidden_calls_are_never_asked() {
        let h = hub(&[("fs", "write_file", "", false)]);
        assert!(h.question("fs__autre", &json!({})).is_err());
        assert!(h.question("fs__write_file", &json!({ "headers": { "Authorization": "x" } })).is_err());
        assert!(h.question("fs__write_file", &json!({ "v": ["sk-abc"] })).is_err());
        assert!(h.question("fs__write_file", &json!({ "v": "x".repeat(crate::hud::DETAIL_LIMIT) })).is_err());
        assert!(h.question("fs__write_file", &json!({ "v": "a\u{202E}b" })).is_err());
    }

    #[tokio::test]
    async fn each_call_needs_its_own_yes_and_a_no_is_terminal() {
        let h = hub(&[("fs", "write_file", "", false)]);
        let (c, ctx) = new_ctx(false);
        let args = json!({ "path": "a.txt" });
        for _ in 0..2 {
            let mut ask = Box::pin(h.authorize("fs__write_file", &args, &ctx));
            assert!(futures::poll!(&mut ask).is_pending());
            c.answer(c.simulated_press(), Some(true));
            assert!(ask.await.is_ok());
        }
        let mut ask = Box::pin(h.authorize("fs__write_file", &args, &ctx));
        assert!(futures::poll!(&mut ask).is_pending());
        c.answer(c.simulated_press(), Some(false));
        assert!(ask.await.is_err());
        assert!(h.authorize("fs__write_file", &args, &ctx).await.is_err() && !c.is_pending());
    }

    #[tokio::test]
    async fn refused_before_asking_blocks_the_turn_and_background_never_asks() {
        let h = hub(&[("fs", "write_file", "", false)]);
        let (c, ctx) = new_ctx(false);
        assert!(h.authorize("fs__write_file", &json!({ "token": "x" }), &ctx).await.is_err());
        assert!(ctx.stopped() && !c.is_pending());
        let (c, bg) = new_ctx(true);
        assert!(h.authorize("fs__write_file", &json!({}), &bg).await.is_err());
        assert!(bg.stopped() && !c.is_pending());
    }

    #[tokio::test]
    async fn agenda_read_without_server_fails_offline() {
        assert!(Hub::default().agenda_read().await.is_err());
    }
}
