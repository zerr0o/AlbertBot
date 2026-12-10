//! Sous-agents : tâches de fond lancées par l'agent principal, surtout pour le
//! développement. Un sous-agent a son propre modèle et son effort de
//! raisonnement, travaille avec les fichiers, le shell et les serveurs MCP
//! (jamais l'écran), note son avancement et prévient l'agent principal quand
//! il a fini. L'agent principal les lance, les suit, leur écrit et les arrête.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use crate::agent::RepeatGuard;
use crate::confirm::Confirm;
use crate::latency::LatencyLog;
use crate::llm;
use crate::tools::{schema, Ctx, Output, Registry};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Running,
    Done,
    Failed,
    Stopped,
}

impl State {
    pub fn label(&self) -> &'static str {
        match self {
            State::Running => "en cours",
            State::Done => "terminé",
            State::Failed => "échec",
            State::Stopped => "arrêté",
        }
    }
}

struct Sub {
    id: String,
    task: String,
    started: Instant,
    state: Mutex<State>,
    /// Notes d'avancement, puis le compte rendu final en dernier.
    notes: Mutex<Vec<String>>,
    /// Messages de l'agent principal, lus au prochain appel au modèle.
    inbox: Mutex<Vec<String>>,
    cancel: Arc<AtomicBool>,
    abort: Mutex<Option<tokio::task::AbortHandle>>,
}

/// Vue d'un sous-agent pour la fenêtre de réglages.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub id: String,
    pub task: String,
    pub state: State,
    pub minutes: u64,
    pub last_note: String,
}

struct Manager {
    subs: Mutex<Vec<Arc<Sub>>>,
    next: AtomicU64,
    lat: Arc<LatencyLog>,
    confirm: Arc<Confirm>,
}

static MANAGER: OnceLock<Manager> = OnceLock::new();

pub fn init(lat: Arc<LatencyLog>, confirm: Arc<Confirm>) {
    let _ = MANAGER.set(Manager { subs: Mutex::new(Vec::new()), next: AtomicU64::new(1), lat, confirm });
}

fn manager() -> Result<&'static Manager> {
    MANAGER.get().context("sous-agents non initialisés")
}

fn find(id: &str) -> Result<Arc<Sub>> {
    let subs = manager()?.subs.lock().expect("sous-agents");
    subs.iter().find(|s| s.id.eq_ignore_ascii_case(id.trim())).cloned().with_context(|| format!("sous-agent {id} inconnu"))
}

pub fn snapshot() -> Vec<Info> {
    let Ok(m) = manager() else { return Vec::new() };
    m.subs
        .lock()
        .expect("sous-agents")
        .iter()
        .map(|s| Info {
            id: s.id.clone(),
            task: s.task.clone(),
            state: s.state.lock().expect("état").clone(),
            minutes: s.started.elapsed().as_secs() / 60,
            last_note: s.notes.lock().expect("notes").last().cloned().unwrap_or_default(),
        })
        .collect()
}

pub fn running() -> usize {
    snapshot().iter().filter(|i| i.state == State::Running).count()
}

/// Arrête un sous-agent en cours : son appel au modèle et sa commande shell sont abandonnés.
pub fn stop(id: &str) -> Result<String> {
    let sub = find(id)?;
    let mut state = sub.state.lock().expect("état");
    if *state != State::Running {
        return Ok(format!("{} était déjà {}", sub.id, state.label()));
    }
    *state = State::Stopped;
    sub.cancel.store(true, Ordering::Relaxed);
    if let Some(handle) = sub.abort.lock().expect("tâche").take() {
        handle.abort();
    }
    Ok(format!("{} arrêté", sub.id))
}

// ------------------------------------------------- outils de l'agent principal

pub fn schemas() -> Vec<Value> {
    let id = json!({ "type": "string", "description": "Identifiant du sous-agent, par exemple s1." });
    vec![
        schema(
            "agent_spawn",
            "Lance un sous-agent en tâche de fond et renvoie son identifiant tout de suite. À utiliser pour le développement et toute tâche longue. Le sous-agent ne voit pas la conversation : task doit tout dire (objectif, dossier, contraintes, ce qui marque la fin). Il a les fichiers, le shell et les serveurs MCP, pas l'écran. effort = profondeur de raisonnement (low, medium, high) ; vide = le réglage par défaut.",
            json!({ "type": "object", "properties": {
                "task": { "type": "string" },
                "effort": { "type": "string", "enum": ["low", "medium", "high"] }
            }, "required": ["task"] }),
        ),
        schema("agent_list", "Liste les sous-agents : état, durée, dernière note d'avancement.", json!({ "type": "object", "properties": {} })),
        schema(
            "agent_read",
            "Donne la tâche, toutes les notes d'avancement et le compte rendu final d'un sous-agent.",
            json!({ "type": "object", "properties": { "id": id }, "required": ["id"] }),
        ),
        schema(
            "agent_send",
            "Envoie une consigne ou une correction à un sous-agent en cours. Il la lit avant sa prochaine étape.",
            json!({ "type": "object", "properties": { "id": id, "message": { "type": "string" } }, "required": ["id", "message"] }),
        ),
        schema("agent_stop", "Arrête un sous-agent en cours.", json!({ "type": "object", "properties": { "id": id }, "required": ["id"] })),
    ]
}

pub fn handles(name: &str) -> bool {
    name.starts_with("agent_")
}

pub fn execute(name: &str, args: &Value, registry: &Arc<Registry>) -> Result<String> {
    let id = || args["id"].as_str().context("INVALID : id requis");
    match name {
        "agent_spawn" => spawn(args["task"].as_str().context("INVALID : task requis")?, args["effort"].as_str(), registry.clone()),
        "agent_list" => {
            let all = snapshot();
            if all.is_empty() {
                return Ok("aucun sous-agent".into());
            }
            Ok(all
                .iter()
                .map(|i| format!("{} · {} · {} min · {}", i.id, i.state.label(), i.minutes, crate::tools::clip(i.last_note.clone(), 200)))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "agent_read" => {
            let sub = find(id()?)?;
            let notes = sub.notes.lock().expect("notes").join("\n- ");
            Ok(crate::tools::clip(
                format!("{} · {}\nTâche : {}\nNotes (la dernière est la plus récente) :\n- {notes}", sub.id, sub.state.lock().expect("état").label(), sub.task),
                12_000,
            ))
        }
        "agent_send" => {
            let sub = find(id()?)?;
            if *sub.state.lock().expect("état") != State::Running {
                bail!("{} n'est plus en cours", sub.id);
            }
            sub.inbox.lock().expect("messages").push(args["message"].as_str().context("INVALID : message requis")?.to_string());
            Ok(format!("message remis à {}", sub.id))
        }
        "agent_stop" => stop(id()?),
        other => bail!("outil inconnu : {other}"),
    }
}

fn spawn(task: &str, effort: Option<&str>, registry: Arc<Registry>) -> Result<String> {
    let m = manager()?;
    let cfg = crate::config::get();
    let limit = cfg.subagents.max_parallel as usize;
    if running() >= limit {
        bail!("déjà {limit} sous-agents en cours : attends la fin de l'un d'eux ou arrêtes-en un");
    }
    let provider = if cfg.subagents.provider.is_empty() { &cfg.brain.provider } else { &cfg.subagents.provider };
    let effort = effort.filter(|e| !e.is_empty()).unwrap_or(&cfg.subagents.effort);
    let client = llm::Client::for_provider(&cfg, provider, effort)?;
    let sub = Arc::new(Sub {
        id: format!("s{}", m.next.fetch_add(1, Ordering::Relaxed)),
        task: task.to_string(),
        started: Instant::now(),
        state: Mutex::new(State::Running),
        notes: Mutex::new(Vec::new()),
        inbox: Mutex::new(Vec::new()),
        cancel: Arc::new(AtomicBool::new(false)),
        abort: Mutex::new(None),
    });
    m.lat.event("subagent_start", json!({ "id": sub.id, "provider": provider, "effort": effort, "task": task }));
    let max_iters = cfg.subagents.max_tool_iters;
    let running_sub = sub.clone();
    let handle = tokio::spawn(async move {
        let outcome = work(&running_sub, client, registry, max_iters).await;
        finish(&running_sub, outcome);
    });
    *sub.abort.lock().expect("tâche") = Some(handle.abort_handle());
    m.subs.lock().expect("sous-agents").push(sub.clone());
    Ok(format!("sous-agent {} lancé. Tu recevras un message à sa fin : réponds à l'utilisateur sans attendre.", sub.id))
}

/// Enregistre la fin d'un sous-agent et prévient l'agent principal.
fn finish(sub: &Sub, outcome: Result<String>) {
    let (state, report) = match outcome {
        Ok(report) => (State::Done, report),
        Err(e) => (State::Failed, format!("échec : {e:#}")),
    };
    {
        let mut current = sub.state.lock().expect("état");
        // Arrêté entre-temps par l'agent principal : rien à annoncer.
        if *current != State::Running {
            return;
        }
        *current = state.clone();
    }
    sub.notes.lock().expect("notes").push(report.clone());
    if let Ok(m) = manager() {
        m.lat.event("subagent_end", json!({ "id": sub.id, "state": state.label(), "minutes": sub.started.elapsed().as_secs() / 60 }));
    }
    crate::orchestrator::notify(format!(
        "[Message du sous-agent {}, pas de l'utilisateur. État : {}. Résume-le à l'utilisateur en une ou deux phrases orales.]\n{}",
        sub.id,
        state.label(),
        crate::tools::clip(report, 4000)
    ));
}

// ---------------------------------------------------------- boucle de travail

fn system_prompt(sub: &Sub) -> String {
    let cfg = crate::config::get();
    format!(
        "Tu es {id}, un sous-agent d'AlbertBot sur un PC Windows. Tu travailles en tâche de fond, sans voix et sans écran, pour l'agent principal qui parle avec l'utilisateur.\n\
Travaille en autonomie jusqu'au bout de la tâche : ne pose pas de question, fais le choix le plus raisonnable et note-le. Vérifie ton travail (compile, lance les tests, relis le fichier écrit) avant de conclure.\n\
Outils : file_read, file_list, file_write, file_edit, file_move, file_delete (corbeille), shell (PowerShell, non interactif : ne lance jamais un programme qui ne se termine pas seul), log_read, et les outils des serveurs MCP. Dossier de travail : {work}. Dossiers autorisés : {dirs}.\n\
Avancement : appelle report à chaque étape importante, avec une phrase courte. L'agent principal peut t'écrire en cours de route : suis ses messages.\n\
Fin : ta dernière réponse, sans appel d'outil, est ton compte rendu pour l'agent principal. Dis ce qui est fait, les fichiers créés ou modifiés, ce qui a été vérifié et comment, et ce qui reste ou n'a pas pu être vérifié. Sois court et exact : ne déclare jamais un succès non vérifié.{skills}",
        id = sub.id,
        work = crate::access::work_dir(&cfg.files.allowed_dirs).display(),
        dirs = cfg.files.allowed_dirs.join(", "),
        skills = crate::skills::prompt(&crate::skills::list(&crate::config::skills_dir()), &crate::config::skills_dir()),
    )
}

fn report_schema() -> Value {
    schema(
        "report",
        "Note d'avancement pour l'agent principal : une phrase courte sur ce qui vient d'être fait ou sur un obstacle.",
        json!({ "type": "object", "properties": { "message": { "type": "string" } }, "required": ["message"] }),
    )
}

/// Un sous-agent n'a ni l'écran ni les réglages d'AlbertBot.
fn allowed_for_sub(name: &str) -> bool {
    !name.starts_with("computer_") && name != "settings_reload"
}

/// Outils d'un sous-agent : ceux du registre qui lui sont permis, plus `report`.
fn tools_for_sub(registry: &Registry) -> Vec<Value> {
    registry
        .schemas()
        .iter()
        .filter(|s| allowed_for_sub(s["function"]["name"].as_str().unwrap_or_default()))
        .cloned()
        .chain([report_schema()])
        .collect()
}

async fn work(sub: &Sub, client: llm::Client, registry: Arc<Registry>, max_iters: u32) -> Result<String> {
    let m = manager()?;
    let tools = tools_for_sub(&registry);
    let ctx = Ctx { cancel: sub.cancel.clone(), confirm: m.confirm.clone() };
    let mut messages =
        vec![json!({ "role": "system", "content": system_prompt(sub) }), json!({ "role": "user", "content": sub.task })];
    let mut guard = RepeatGuard::default();
    // ponytail: l'historique d'un sous-agent n'est pas compacté ; une tâche
    // très longue finit par remplir le contexte du modèle. Résumer les
    // anciennes étapes si cela arrive.
    for _ in 0..max_iters {
        for message in std::mem::take(&mut *sub.inbox.lock().expect("messages")) {
            messages.push(json!({ "role": "user", "content": format!("[Message de l'agent principal] {message}") }));
        }
        let reply = client.stream(&messages, &tools, |_| {}).await?;
        if reply.calls.is_empty() {
            return Ok(reply.content);
        }
        messages.push(llm::assistant_calls(&reply));
        for call in &reply.calls {
            if guard.is_same_call(call) {
                messages.push(llm::tool_result(call, crate::agent::REPEAT_WARNING));
                continue;
            }
            m.lat.event("subagent_tool", json!({ "id": sub.id, "name": call.name, "args": call.arguments.chars().take(300).collect::<String>() }));
            let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
            let mut text = match call.name.as_str() {
                "report" => {
                    let note = args["message"].as_str().unwrap_or_default().to_string();
                    m.lat.event("subagent_note", json!({ "id": sub.id, "text": note }));
                    sub.notes.lock().expect("notes").push(note);
                    "noté".to_string()
                }
                name if !allowed_for_sub(name) => "erreur : outil réservé à l'agent principal".into(),
                name => match registry.execute(name, args, &ctx).await {
                    Ok(Output::Text(t)) | Ok(Output::Image(t, _)) => t,
                    Err(e) => format!("erreur : {e:#}"),
                },
            };
            guard.check_result(&call.name, &mut text, true);
            messages.push(llm::tool_result(call, &text));
        }
        if guard.stuck() {
            bail!("arrêté : le sous-agent répétait les mêmes appels sans avancer");
        }
    }
    bail!("limite de {max_iters} étapes atteinte sans compte rendu")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sub_agents_get_no_screen_and_no_settings_tools() {
        let kept: Vec<&str> =
            ["file_read", "computer_act", "settings_reload", "memoire__mem_add"].into_iter().filter(|n| allowed_for_sub(n)).collect();
        assert_eq!(kept, ["file_read", "memoire__mem_add"]);
        assert!(handles("agent_spawn") && !handles("file_read"));
        assert_eq!(schemas().len(), 5);
    }

    /// Sous-agent réel, avec l'abonnement ChatGPT de la machine :
    /// `cargo test --lib subagent_live -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "appel réseau avec le compte ChatGPT de la machine"]
    async fn subagent_live() {
        let dir = std::env::temp_dir().join(format!("albertbot-sub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = crate::config::Config::parse(&format!(
            "[brain]\nprovider = \"chatgpt\"\n[providers.chatgpt]\nbase_url = \"{}\"\nmodel = \"gpt-6-luna\"\n[subagents]\neffort = \"low\"\n[files]\nallowed_dirs = ['{}']\n",
            crate::codex::BASE_URL,
            dir.display()
        ))
        .unwrap();
        crate::config::set(cfg.clone());
        let lat = Arc::new(LatencyLog::new(dir.join("journal.jsonl")).unwrap());
        let (tx, _rx) = std::sync::mpsc::channel();
        let hud = crate::hud::Handle::new(tx);
        let queue: crate::audio::PlaybackQueue = Default::default();
        let voice = Arc::new(crate::voice::Voice::new(queue, 48000, tokio::runtime::Handle::current()));
        init(lat.clone(), Arc::new(Confirm::new(voice, hud)));
        let (registry, _) = Registry::new(&cfg, crate::desktop::Desktop::new(), lat.path()).await;
        let registry = Arc::new(registry);

        let task = "Crée le fichier resultat.txt dans le dossier de travail avec exactement le texte OK. Appelle report une fois avant de finir.";
        let started = execute("agent_spawn", &json!({ "task": task }), &registry).unwrap();
        assert!(started.contains("s1"));
        for _ in 0..120 {
            if running() == 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        let read = execute("agent_read", &json!({ "id": "s1" }), &registry).unwrap();
        println!("{read}");
        assert_eq!(snapshot()[0].state, State::Done);
        assert_eq!(std::fs::read_to_string(dir.join("resultat.txt")).unwrap().trim(), "OK");
        assert!(snapshot()[0].last_note.len() > 5);
        assert!(execute("agent_stop", &json!({ "id": "s1" }), &registry).unwrap().contains("déjà"));
        std::fs::remove_dir_all(dir).ok();
    }
}
