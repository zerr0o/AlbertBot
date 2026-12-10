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
    /// AlbertBot a été quitté pendant que le sous-agent travaillait.
    Interrupted,
}

impl State {
    pub fn label(&self) -> &'static str {
        match self {
            State::Running => "en cours",
            State::Done => "terminé",
            State::Failed => "échec",
            State::Stopped => "arrêté",
            State::Interrupted => "interrompu",
        }
    }
}

struct Sub {
    id: String,
    task: String,
    /// Effort de raisonnement choisi au lancement, repris à chaque reprise.
    effort: String,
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

/// Démarre le gestionnaire et recharge les sous-agents des sessions passées.
pub fn init(lat: Arc<LatencyLog>, confirm: Arc<Confirm>) {
    let mut subs: Vec<Arc<Sub>> = std::fs::read_dir(dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| load(&text))
        .map(Arc::new)
        .collect();
    subs.sort_by_key(|s| number(&s.id));
    let next = subs.last().map_or(1, |s| number(&s.id) + 1);
    // Les plus anciens restent sur le disque mais ne sont plus listés.
    let recent = subs.split_off(subs.len().saturating_sub(MAX_LOADED));
    let _ = MANAGER.set(Manager { subs: Mutex::new(recent), next: AtomicU64::new(next), lat, confirm });
}

// ------------------------------------------------------------------ historique
//
// Un fichier JSONL par sous-agent dans `logs/subagents` : une ligne `meta`,
// puis les messages échangés avec le modèle, les notes et les changements
// d'état. Il sert à suivre le travail et à le reprendre après un arrêt.

const MAX_LOADED: usize = 30;

fn dir() -> std::path::PathBuf {
    crate::config::root().join("logs").join("subagents")
}

fn number(id: &str) -> u64 {
    id.trim_start_matches('s').parse().unwrap_or(0)
}

fn record(sub: &Sub, line: Value) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir().join(format!("{}.jsonl", sub.id))) {
        let _ = writeln!(f, "{line}");
    }
}

/// Reconstruit un sous-agent depuis son fichier. Sans état final écrit, il
/// travaillait quand AlbertBot a été quitté : il est « interrompu ».
fn load(text: &str) -> Option<Sub> {
    let lines: Vec<Value> = text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let meta = lines.iter().find(|l| l["kind"] == "meta")?;
    let state = match lines.iter().rev().find(|l| l["kind"] == "state").and_then(|l| l["state"].as_str()) {
        Some("terminé") => State::Done,
        Some("échec") => State::Failed,
        Some("arrêté") => State::Stopped,
        _ => State::Interrupted,
    };
    Some(Sub {
        id: meta["id"].as_str()?.to_string(),
        task: meta["task"].as_str()?.to_string(),
        effort: meta["effort"].as_str().unwrap_or_default().to_string(),
        started: Instant::now(),
        state: Mutex::new(state),
        notes: Mutex::new(lines.iter().filter(|l| l["kind"] == "note").filter_map(|l| l["text"].as_str().map(str::to_string)).collect()),
        inbox: Mutex::new(Vec::new()),
        cancel: Arc::new(AtomicBool::new(false)),
        abort: Mutex::new(None),
    })
}

/// Messages à renvoyer au modèle pour reprendre : ceux écrits depuis le
/// dernier compactage (ligne `reset`).
fn stored_messages(text: &str) -> Vec<Value> {
    let mut messages = Vec::new();
    for line in text.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
        match line["kind"].as_str() {
            Some("reset") => messages.clear(),
            Some("message") => messages.push(line["message"].clone()),
            _ => {}
        }
    }
    // Un appel d'outil resté sans résultat (arrêt en plein travail) serait refusé par le modèle.
    while messages.last().is_some_and(|m: &Value| !m["tool_calls"].is_null()) {
        messages.pop();
    }
    messages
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
    record(&sub, json!({ "kind": "state", "state": State::Stopped.label() }));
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
            "Envoie une consigne à un sous-agent. En cours : il la lit avant sa prochaine étape. Terminé, arrêté, en échec ou interrompu : il reprend son travail là où il en était, avec cette consigne (par exemple « continue » ou une demande de suite).",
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
            let message = args["message"].as_str().context("INVALID : message requis")?;
            if *sub.state.lock().expect("état") == State::Running {
                sub.inbox.lock().expect("messages").push(message.to_string());
                return Ok(format!("message remis à {}", sub.id));
            }
            resume(sub, message, registry.clone())
        }
        "agent_stop" => stop(id()?),
        other => bail!("outil inconnu : {other}"),
    }
}

fn spawn(task: &str, effort: Option<&str>, registry: Arc<Registry>) -> Result<String> {
    let m = manager()?;
    let cfg = crate::config::get();
    let sub = Arc::new(Sub {
        id: format!("s{}", m.next.fetch_add(1, Ordering::Relaxed)),
        task: task.to_string(),
        effort: effort.filter(|e| !e.is_empty()).unwrap_or(&cfg.subagents.effort).to_string(),
        started: Instant::now(),
        state: Mutex::new(State::Stopped),
        notes: Mutex::new(Vec::new()),
        inbox: Mutex::new(Vec::new()),
        cancel: Arc::new(AtomicBool::new(false)),
        abort: Mutex::new(None),
    });
    let first = json!({ "role": "user", "content": task });
    start(&sub, vec![first.clone()], registry)?;
    record(&sub, json!({ "kind": "meta", "id": sub.id, "task": task, "effort": sub.effort }));
    record(&sub, json!({ "kind": "message", "message": first }));
    m.subs.lock().expect("sous-agents").push(sub.clone());
    Ok(format!("sous-agent {} lancé. Tu recevras un message à sa fin : réponds à l'utilisateur sans attendre.", sub.id))
}

/// Relance un sous-agent qui ne travaille plus, avec tout son historique et une nouvelle consigne.
fn resume(sub: Arc<Sub>, message: &str, registry: Arc<Registry>) -> Result<String> {
    let text = std::fs::read_to_string(dir().join(format!("{}.jsonl", sub.id))).context("historique du sous-agent introuvable")?;
    let mut messages = stored_messages(&text);
    let next = json!({ "role": "user", "content": format!("[Message de l'agent principal] {message}") });
    messages.push(next.clone());
    start(&sub, messages, registry)?;
    record(&sub, json!({ "kind": "message", "message": next }));
    Ok(format!("sous-agent {} repris. Tu recevras un message à sa fin.", sub.id))
}

/// Met un sous-agent au travail sur `messages` (sans le message système).
fn start(sub: &Arc<Sub>, messages: Vec<Value>, registry: Arc<Registry>) -> Result<()> {
    let m = manager()?;
    let cfg = crate::config::get();
    let limit = cfg.subagents.max_parallel as usize;
    if running() >= limit {
        bail!("déjà {limit} sous-agents en cours : attends la fin de l'un d'eux ou arrêtes-en un");
    }
    let provider = if cfg.subagents.provider.is_empty() { &cfg.brain.provider } else { &cfg.subagents.provider };
    let client = llm::Client::for_provider(&cfg, provider, &sub.effort)?;
    m.lat.event("subagent_start", json!({ "id": sub.id, "provider": provider, "effort": sub.effort, "task": sub.task }));
    sub.cancel.store(false, Ordering::Relaxed);
    *sub.state.lock().expect("état") = State::Running;
    record(sub, json!({ "kind": "state", "state": State::Running.label() }));
    let running_sub = sub.clone();
    let handle = tokio::spawn(async move {
        let outcome = work(&running_sub, client, registry, messages).await;
        finish(&running_sub, outcome);
    });
    *sub.abort.lock().expect("tâche") = Some(handle.abort_handle());
    Ok(())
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
    note(sub, &report);
    record(sub, json!({ "kind": "state", "state": state.label() }));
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
Avancement : appelle report à chaque étape importante, avec une phrase courte ; ces notes sont silencieuses. tell_user fait parler l'agent principal à l'utilisateur tout de suite : réserve-le à ce qu'il doit savoir maintenant. L'agent principal peut t'écrire en cours de route : suis ses messages.\n\
Fin : ta dernière réponse, sans appel d'outil, est ton compte rendu pour l'agent principal. Dis ce qui est fait, les fichiers créés ou modifiés, ce qui a été vérifié et comment, et ce qui reste ou n'a pas pu être vérifié. Sois court et exact : ne déclare jamais un succès non vérifié.{skills}",
        id = sub.id,
        work = crate::access::work_dir(&cfg.files.allowed_dirs).display(),
        dirs = crate::access::allowed(&cfg.files.allowed_dirs).join(", "),
        skills = crate::skills::prompt(&crate::skills::list(&crate::config::skills_dir()), &crate::config::skills_dir()),
    )
}

/// Outils propres aux sous-agents.
fn own_schemas() -> [Value; 2] {
    let message = json!({ "type": "object", "properties": { "message": { "type": "string" } }, "required": ["message"] });
    [
        schema(
            "report",
            "Note d'avancement, silencieuse : une phrase courte sur ce qui vient d'être fait ou sur un obstacle. L'agent principal la lit s'il la demande.",
            message.clone(),
        ),
        schema(
            "tell_user",
            "Fait dire quelque chose à l'utilisateur, à voix haute, par l'agent principal, sans attendre la fin de la tâche. Seulement pour ce qu'il doit savoir maintenant : une décision qui le concerne, un blocage qu'il peut lever, une action attendue de sa part. Une ou deux phrases.",
            message,
        ),
    ]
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
        .chain(own_schemas())
        .collect()
}

/// Ajoute une note d'avancement (mémoire et fichier).
fn note(sub: &Sub, text: &str) {
    sub.notes.lock().expect("notes").push(text.to_string());
    record(sub, json!({ "kind": "note", "text": text }));
}

const COMPACT_REQUEST: &str = "[Compactage] Ton historique devient trop long et va être remplacé par ton résumé. Écris, sans appeler d'outil, tout ce dont tu as besoin pour continuer : l'objectif et ses contraintes, ce qui est fait (fichiers créés ou modifiés, avec leurs chemins), les décisions prises et pourquoi, les résultats des vérifications, les erreurs déjà rencontrées, puis les étapes qui restent dans l'ordre.";

/// Remplace l'historique par un résumé écrit par le modèle : la tâche, puis ce
/// résumé. Le fichier garde tout ; une ligne `reset` marque le nouveau départ.
async fn compact(sub: &Sub, client: &llm::Client, messages: &mut Vec<Value>) -> Result<()> {
    messages.push(json!({ "role": "user", "content": COMPACT_REQUEST }));
    let summary = client.stream(messages, &[], |_| {}).await?.content;
    let kept = [
        json!({ "role": "user", "content": sub.task }),
        json!({ "role": "user", "content": format!("[Résumé de ton travail jusqu'ici, écrit par toi. Continue à partir de là.]\n{summary}") }),
    ];
    messages.truncate(1); // le message système
    record(sub, json!({ "kind": "reset" }));
    for message in kept {
        record(sub, json!({ "kind": "message", "message": message }));
        messages.push(message);
    }
    Ok(())
}

/// Boucle modèle ↔ outils d'un sous-agent. `history` = ses messages sans le
/// message système. Renvoie son compte rendu final.
async fn work(sub: &Sub, client: llm::Client, registry: Arc<Registry>, history: Vec<Value>) -> Result<String> {
    let m = manager()?;
    let cfg = crate::config::get();
    let tools = tools_for_sub(&registry);
    let ctx = Ctx { cancel: sub.cancel.clone(), confirm: m.confirm.clone() };
    let mut messages = vec![json!({ "role": "system", "content": system_prompt(sub) })];
    messages.extend(history);
    // Chaque message est écrit dans le fichier dès qu'il existe.
    let push = |messages: &mut Vec<Value>, message: Value| {
        record(sub, json!({ "kind": "message", "message": message }));
        messages.push(message);
    };
    let mut guard = RepeatGuard::default();
    // Taille du dernier envoi, mesurée par le fournisseur quand il la donne.
    let mut prompt_tokens = 0u64;
    let (mut floor, mut settling) = (0u64, false);
    for _ in 0..cfg.subagents.max_tool_iters {
        for message in std::mem::take(&mut *sub.inbox.lock().expect("messages")) {
            push(&mut messages, json!({ "role": "user", "content": format!("[Message de l'agent principal] {message}") }));
        }
        let size = prompt_tokens.max(llm::estimate(&messages));
        if std::mem::take(&mut settling) {
            // Première mesure après un compactage : c'est la taille de base.
            floor = size;
        } else if size > cfg.subagents.compact_tokens && size > 2 * floor {
            // « 2 × la base » : si la base seule dépasse le seuil (seuil trop
            // bas), on ne recompacte pas à chaque étape.
            m.lat.event("subagent_compact", json!({ "id": sub.id, "tokens": size }));
            compact(sub, &client, &mut messages).await?;
            settling = true;
        }
        let reply = client.stream(&messages, &tools, |_| {}).await?;
        prompt_tokens = reply.prompt_tokens.unwrap_or(0);
        if reply.calls.is_empty() {
            push(&mut messages, json!({ "role": "assistant", "content": reply.content }));
            return Ok(reply.content);
        }
        push(&mut messages, llm::assistant_calls(&reply));
        for call in &reply.calls {
            if guard.is_same_call(call) {
                push(&mut messages, llm::tool_result(call, crate::agent::REPEAT_WARNING));
                continue;
            }
            m.lat.event("subagent_tool", json!({ "id": sub.id, "name": call.name, "args": call.arguments.chars().take(300).collect::<String>() }));
            let args: Value = serde_json::from_str(&call.arguments).unwrap_or(Value::Null);
            let message = args["message"].as_str().unwrap_or_default();
            let mut text = match call.name.as_str() {
                "report" => {
                    note(sub, message);
                    "noté".to_string()
                }
                "tell_user" => {
                    note(sub, &format!("dit à l'utilisateur : {message}"));
                    crate::orchestrator::notify(format!(
                        "[Message du sous-agent {}, pas de l'utilisateur. Il travaille encore et demande de dire ceci à l'utilisateur : transmets-le à voix haute, fidèlement et brièvement.]\n{message}",
                        sub.id
                    ));
                    "transmis à l'utilisateur par l'agent principal ; continue ton travail".to_string()
                }
                name if !allowed_for_sub(name) => "erreur : outil réservé à l'agent principal".into(),
                name => match registry.execute(name, args.clone(), &ctx).await {
                    Ok(Output::Text(t)) | Ok(Output::Image(t, _)) => t,
                    Err(e) => format!("erreur : {e:#}"),
                },
            };
            guard.check_result(&call.name, &mut text, true);
            push(&mut messages, llm::tool_result(call, &text));
        }
        if guard.stuck() {
            bail!("arrêté : le sous-agent répétait les mêmes appels sans avancer");
        }
    }
    bail!("limite de {} étapes atteinte sans compte rendu", cfg.subagents.max_tool_iters)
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

    #[test]
    fn history_file_gives_back_state_notes_and_resumable_messages() {
        let file = [
            json!({ "kind": "meta", "id": "s7", "task": "t", "effort": "high" }),
            json!({ "kind": "message", "message": { "role": "user", "content": "t" } }),
            json!({ "kind": "message", "message": { "role": "assistant", "content": null, "tool_calls": [{ "id": "1" }] } }),
            json!({ "kind": "message", "message": { "role": "tool", "tool_call_id": "1", "content": "vieux" } }),
            json!({ "kind": "note", "text": "étape 1" }),
            json!({ "kind": "reset" }),
            json!({ "kind": "message", "message": { "role": "user", "content": "résumé" } }),
            json!({ "kind": "message", "message": { "role": "assistant", "content": null, "tool_calls": [{ "id": "2" }] } }),
        ]
        .map(|l| l.to_string())
        .join("\n");
        let sub = load(&file).unwrap();
        assert_eq!((sub.id.as_str(), sub.effort.as_str(), number(&sub.id)), ("s7", "high", 7));
        // Aucun état final écrit : AlbertBot a été quitté en plein travail.
        assert_eq!(*sub.state.lock().unwrap(), State::Interrupted);
        assert_eq!(*sub.notes.lock().unwrap(), ["étape 1"]);
        // Reprise : après le compactage, sans l'appel d'outil resté sans résultat.
        let messages = stored_messages(&file);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["content"], "résumé");
        let done = format!("{file}\n{}", json!({ "kind": "state", "state": "terminé" }));
        assert_eq!(*load(&done).unwrap().state.lock().unwrap(), State::Done);
    }

    /// Sous-agent réel, avec l'abonnement ChatGPT de la machine : travail,
    /// compactage, historique sur disque, reprise.
    /// `cargo test --lib subagent_live -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "appel réseau avec le compte ChatGPT de la machine"]
    async fn subagent_live() {
        let dir = std::env::temp_dir().join(format!("albertbot-sub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        unsafe { std::env::set_var("ALBERTBOT_ROOT", &dir) };
        // Seuil de compactage très bas : il doit se déclencher pendant la tâche.
        let cfg = crate::config::Config::parse(&format!(
            "[brain]\nprovider = \"chatgpt\"\n[providers.chatgpt]\nbase_url = \"{}\"\nmodel = \"gpt-6-luna\"\n[subagents]\nprovider = \"chatgpt\"\neffort = \"low\"\ncompact_tokens = 1200\n[files]\nallowed_dirs = ['{}']\n",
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
        let wait = || async {
            for _ in 0..240 {
                if running() == 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        };

        let task = "Dans le dossier de travail : crée a.txt avec le texte A, puis b.txt avec le texte B, puis c.txt avec le texte C, un fichier par appel d'outil. Ensuite relis les trois fichiers, puis crée resultat.txt avec exactement le texte OK. Appelle report après chaque fichier.";
        assert!(execute("agent_spawn", &json!({ "task": task }), &registry).unwrap().contains("s1"));
        wait().await;
        println!("{}", execute("agent_read", &json!({ "id": "s1" }), &registry).unwrap());
        assert_eq!(snapshot()[0].state, State::Done);
        assert_eq!(std::fs::read_to_string(dir.join("resultat.txt")).unwrap().trim(), "OK");
        let history = std::fs::read_to_string(dir.join("logs/subagents/s1.jsonl")).unwrap();
        println!("compactages : {}", history.matches("\"kind\":\"reset\"").count());
        assert!(history.contains("\"kind\":\"reset\""), "le compactage ne s'est pas déclenché");

        // Reprise d'un sous-agent terminé, depuis son historique sur disque.
        let resumed = execute("agent_send", &json!({ "id": "s1", "message": "Ajoute une deuxième ligne FIN à resultat.txt." }), &registry).unwrap();
        assert!(resumed.contains("repris"));
        wait().await;
        assert_eq!(snapshot()[0].state, State::Done);
        assert!(std::fs::read_to_string(dir.join("resultat.txt")).unwrap().contains("FIN"));
        // Rechargé comme au démarrage suivant d'AlbertBot.
        let reloaded = load(&std::fs::read_to_string(dir.join("logs/subagents/s1.jsonl")).unwrap()).unwrap();
        assert_eq!(*reloaded.state.lock().unwrap(), State::Done);
        std::fs::remove_dir_all(dir).ok();
    }
}
