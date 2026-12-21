//! Synthèse Realtime contre un service WebSocket simulé en boucle locale.
//! Aucun réseau réel, aucune vraie clé.

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::{http, Message};
use tokio_tungstenite::WebSocketStream;

const KEY: &str = "test-realtime-key";
const WAIT: Duration = Duration::from_secs(3);
const CLAUSE: &str = "Le colis 42 arrive à 18 h 05.";
const RID: &str = "resp_test";

struct Mock {
    url: String,
    accepts: Arc<AtomicUsize>,
    conns: mpsc::UnboundedReceiver<Conn>,
}

struct Conn {
    ws: WebSocketStream<TcpStream>,
    uri: String,
    auth: Option<String>,
}

/// `reject` refuse la poignée de main WebSocket avec un 401.
async fn mock(reject: bool) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let accepts = Arc::new(AtomicUsize::new(0));
    let (tx, conns) = mpsc::unbounded_channel();
    let count = accepts.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            count.fetch_add(1, Ordering::SeqCst);
            let tx = tx.clone();
            tokio::spawn(async move {
                let (mut uri, mut auth) = (String::new(), None);
                let ws = tokio_tungstenite::accept_hdr_async(socket, |req: &Request, resp: Response| {
                    uri = req.uri().to_string();
                    auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).map(str::to_owned);
                    if reject {
                        Err(http::Response::builder().status(401).body(Some("refusé".into())).unwrap())
                    } else {
                        Ok(resp)
                    }
                })
                .await;
                if let Ok(ws) = ws {
                    let _ = tx.send(Conn { ws, uri, auth });
                }
            });
        }
    });
    Mock { url, accepts, conns }
}

impl Mock {
    async fn conn(&mut self) -> Conn {
        timeout(WAIT, self.conns.recv()).await.expect("aucune connexion").unwrap()
    }

    /// Test négatif : seul délai fixe, court et volontaire.
    async fn no_connection(&mut self, expected: usize) {
        assert!(timeout(Duration::from_millis(200), self.conns.recv()).await.is_err(), "connexion inattendue");
        assert_eq!(self.accepts.load(Ordering::SeqCst), expected);
    }
}

impl Conn {
    async fn send(&mut self, v: Value) {
        let _ = self.ws.send(Message::text(v.to_string())).await;
    }

    /// Prochain événement du client ; `None` quand il ferme.
    async fn next(&mut self) -> Option<Value> {
        loop {
            match timeout(WAIT, self.ws.next()).await.expect("client muet") {
                Some(Ok(Message::Text(t))) => {
                    assert!(!t.as_str().contains(KEY), "clé dans un message");
                    return Some(serde_json::from_str(t.as_str()).unwrap());
                }
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return None,
                Some(Ok(other)) => panic!("trame inattendue : {other:?}"),
            }
        }
    }

    async fn expect(&mut self, kind: &str) -> Value {
        let m = self.next().await.unwrap_or_else(|| panic!("fermé avant {kind}"));
        assert_eq!(m["type"], kind, "{m}");
        m
    }

    /// En-têtes, session puis demande de réponse pour exactement `clause`.
    async fn open(&mut self, clause: &str) {
        assert_eq!(crate::config::REALTIME_MINI, "gpt-realtime-2.1-mini");
        assert_eq!(self.uri, format!("/v1/realtime?model={}", crate::config::REALTIME_MINI));
        assert_eq!(self.auth.as_deref(), Some(format!("Bearer {KEY}").as_str()));
        self.send(json!({ "type": "session.created", "session": {} })).await;
        let update = self.expect("session.update").await;
        let audio = &update["session"]["audio"];
        assert_eq!(audio["input"].get("turn_detection"), Some(&Value::Null), "{update}");
        assert_eq!(audio["output"]["format"]["type"], "audio/pcm", "{update}");
        assert_eq!(audio["output"]["format"]["rate"], 24000, "{update}");
        assert_eq!(audio["output"]["voice"], "cedar", "{update}");
        assert!(!update.to_string().contains(clause), "texte envoyé avec la session");
        self.send(json!({ "type": "session.updated", "session": update["session"] })).await;
        let create = self.expect("response.create").await;
        let r = &create["response"];
        assert_eq!(r["conversation"], "none", "{create}");
        assert_eq!(r["output_modalities"], json!(["audio"]), "{create}");
        let rules = r["instructions"].as_str().expect("instructions");
        assert!(rules.contains("français") && rules.contains("mot pour mot") && rules.contains("Ne réponds jamais"));
        assert!(!rules.contains(clause));
        assert_eq!(update["session"]["tools"], json!([]));
        assert_eq!(update["session"]["tool_choice"], "none");
        let input = r["input"].as_array().expect("input");
        assert_eq!(input.len(), 1, "historique ou entrée en trop : {create}");
        assert!(matches!(input[0]["type"].as_str(), None | Some("message")), "{create}");
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[0]["content"], json!([{ "type": "input_text", "text": clause }]), "{create}");
    }

    async fn created(&mut self) {
        self.send(json!({ "type": "response.created", "response": { "id": RID, "status": "in_progress" } })).await;
    }

    async fn delta(&mut self, pcm: &[u8]) {
        let delta = base64::engine::general_purpose::STANDARD.encode(pcm);
        self.send(json!({ "type": "response.output_audio.delta", "response_id": RID, "delta": delta })).await;
    }

    async fn done(&mut self, status: &str) {
        self.send(json!({ "type": "response.output_audio.done", "response_id": RID })).await;
        self.send(json!({ "type": "response.done", "response": { "id": RID, "status": status } })).await;
    }

    async fn closed(&mut self) {
        assert!(self.next().await.is_none(), "aucun autre envoi autorisé après la fin");
    }
}

fn cfg(url: &str) -> crate::config::VoiceCfg {
    crate::config::VoiceCfg {
        provider: "api".into(),
        api_base_url: url.into(),
        api_model: crate::config::REALTIME_MINI.into(),
        api_voice: "cedar".into(),
        api_key_env: String::new(),
        ..Default::default()
    }
}

fn start(m: &Mock) -> (super::Api, crate::audio::PlaybackQueue) {
    let queue = crate::audio::PlaybackQueue::default();
    let api = super::Api::start(&cfg(&m.url), Some(KEY.into()), queue.clone(), 24000, &tokio::runtime::Handle::current()).unwrap();
    (api, queue)
}

/// Attente bornée sans délai fixe : on laisse tourner les autres tâches.
async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    timeout(WAIT, async { while !ok() { tokio::task::yield_now().await } }).await.unwrap_or_else(|_| panic!("{what}"));
}

async fn settled(api: &super::Api) {
    until("la voix distante reste bloquée", || api.pending.load(Ordering::Acquire) == 0).await;
}

fn failed(api: &super::Api) -> bool {
    api.failed.load(Ordering::Acquire)
}

#[test]
fn realtime_key_is_bound_to_the_official_destination() {
    let mut voice = cfg("https://api.openai.com/v1");
    assert!(super::check_api(&voice).is_ok());
    voice.api_sample_rate = 44100;
    assert!(super::check_api(&voice).is_err());
    for url in ["https://example.invalid/v1", "https://api.openai.com/v1?x=1", "http://api.openai.com/v1", "https://api.openai.com@example.invalid/v1"] {
        assert!(super::check_api(&cfg(url)).is_err());
    }
}

#[tokio::test]
async fn missing_key_fails_before_connecting() {
    let mut m = mock(false).await;
    let api = super::Api::start(&cfg(&m.url), None, Default::default(), 24000, &tokio::runtime::Handle::current()).unwrap();
    api.say(CLAUSE);
    settled(&api).await;
    assert!(failed(&api));
    m.no_connection(0).await;
}

#[tokio::test]
async fn idle_voice_never_connects() {
    let mut m = mock(false).await;
    let (api, _queue) = start(&m);
    api.say("   ");
    api.cancel();
    assert_eq!(api.pending.load(Ordering::Acquire), 0);
    m.no_connection(0).await;
}

#[tokio::test]
async fn a_clause_streams_audio_before_the_end_then_closes() {
    let mut m = mock(false).await;
    let (api, queue) = start(&m);
    api.say(CLAUSE);
    let mut c = m.conn().await;
    c.open(CLAUSE).await;
    c.created().await;
    c.delta(&[0x00]).await; // PCM coupé au milieu du premier échantillon
    c.delta(&[0x10, 0x00, 0x10]).await;
    until("son reçu avant la fin", || !queue.lock().unwrap().chunks.is_empty()).await;
    assert!(api.pending.load(Ordering::Acquire) > 0 && !failed(&api));
    c.done("completed").await;
    c.closed().await;
    settled(&api).await;
    assert!(!failed(&api));
    {
        let q = queue.lock().unwrap();
        assert!(q.chunks.iter().all(|(id, _)| *id == 0));
        assert!(q.chunks.iter().flat_map(|(_, pcm)| pcm.iter()).any(|s| (s - 0.125).abs() < 1e-3));
    }
    m.no_connection(1).await;
}

#[tokio::test]
async fn interruption_does_not_wait_for_the_websocket_handshake() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let api = super::Api::start(&cfg(&url), Some(KEY.into()), Default::default(), 24000, &tokio::runtime::Handle::current()).unwrap();
    api.say(CLAUSE);
    let (_socket, _) = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    // Pas de réponse 101 : l'annulation doit libérer le moteur avant le délai de connexion.
    api.cancel();
    timeout(Duration::from_secs(1), settled(&api)).await.unwrap();
    assert!(!failed(&api));
}

#[tokio::test]
async fn silence_cancels_the_out_of_band_response_without_waiting_for_done() {
    let mut m = mock(false).await;
    let (api, queue) = start(&m);
    let voice = super::Voice::new(queue.clone(), 24000, tokio::runtime::Handle::current());
    *voice.engine.write().unwrap() = super::Engine::Api(api);
    let question = "Que faut-il faire ? Réponds uniquement par oui.";
    voice.say(question);
    let mut c = m.conn().await;
    c.open(question).await;
    c.created().await;
    c.delta(&[0, 16, 0, 16]).await;
    until("premier son", || !queue.lock().unwrap().chunks.is_empty()).await;
    voice.silence();
    assert!(queue.lock().unwrap().chunks.is_empty());
    timeout(Duration::from_secs(1), async {
        let stop = c.expect("response.cancel").await;
        assert_eq!(stop["response_id"], RID);
        assert!(matches!(c.ws.next().await, Some(Ok(Message::Close(_)))));
        until("arrêt", || !voice.synthesizing()).await;
    }).await.unwrap();
    m.no_connection(1).await;
}

#[tokio::test]
async fn interruption_drops_late_audio_and_stale_clauses() {
    for cancel in [true, false] {
        let mut m = mock(false).await;
        let (api, queue) = start(&m);
        for clause in [CLAUSE, "Deux.", "Trois."] { api.say(clause); }
        let mut c = m.conn().await;
        c.open(CLAUSE).await;
        c.created().await;
        if cancel { api.cancel() } else { api.drop_answer() }
        c.delta(&[0x00, 0x10, 0x00, 0x10]).await;
        c.done("cancelled").await;
        // Une annulation simultanée à response.created peut précéder la réception de l'id.
        if let Some(event) = c.next().await {
            assert_eq!(event, json!({"type":"response.cancel", "response_id":RID}));
            c.closed().await;
        }
        settled(&api).await;
        assert!(!failed(&api) && queue.lock().unwrap().chunks.is_empty(), "cancel={cancel}");
        m.no_connection(1).await;
    }
}

#[tokio::test]
async fn a_rejected_connection_fails_without_retry() {
    let mut m = mock(true).await;
    let (api, queue) = start(&m);
    api.say(CLAUSE);
    settled(&api).await;
    assert!(failed(&api) && queue.lock().unwrap().chunks.is_empty());
    m.no_connection(1).await;
}

#[tokio::test]
async fn missing_truncated_or_failed_output_is_a_failure() {
    for case in ["missing", "odd", "cut", "failed", "error", "wrong_id", "bad_data"] {
        let mut m = mock(false).await;
        let (api, _queue) = start(&m);
        api.say(CLAUSE);
        let mut c = m.conn().await;
        c.open(CLAUSE).await;
        c.created().await;
        match case {
            "missing" => c.done("completed").await,
            "wrong_id" => c.send(json!({"type":"response.output_audio.delta","response_id":"other","delta":"ABAAEA=="})).await,
            "bad_data" => c.send(json!({"type":"response.output_audio.delta","response_id":RID,"delta":"!!"})).await,
            "odd" => {
                c.delta(&[0x00, 0x10, 0x00]).await;
                c.done("completed").await;
            }
            "cut" => c.delta(&[0x00, 0x10, 0x00, 0x10]).await,
            "failed" => {
                c.delta(&[0x00, 0x10, 0x00, 0x10]).await;
                c.done("failed").await;
            }
            _ => c.send(json!({ "type": "error", "error": { "type": "server_error", "message": "échec simulé" } })).await,
        }
        if case == "cut" { drop(c) } else { c.closed().await }
        settled(&api).await;
        assert!(failed(&api), "{case}");
        m.no_connection(1).await;
    }
}
