//! Agent : un tour = la demande de l'utilisateur, une boucle modèle ↔ outils,
//! puis une réponse orale. Le texte part vers la voix clause par clause, pendant
//! que le modèle écrit encore.
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::config::Config;
use crate::confirm::Confirm;
use crate::hud;
use crate::latency::LatencyLog;
use crate::llm::{self, Reply};
use crate::speech::{clean_for_tts, Chunker};
use crate::tools::{Ctx, Output, Registry};
use crate::voice::Voice;

pub const REPEAT_WARNING: &str = "RÉPÉTITION : même appel que le précédent, sans effet visible. Change de cible ou de méthode, ou termine en disant ce qui bloque.";
const SAME_RESULT_WARNING: &str = "\n[RÉPÉTITION : cet outil vient de donner le même résultat plusieurs fois de suite. Le rappeler ne changera rien : passe à la suite de la demande ou réponds.]";
/// Après ce nombre d'avertissements de répétition dans un tour, la boucle
/// d'outils est arrêtée et le modèle doit répondre.
const MAX_REPEATS: u32 = 3;
const FORCE_REPLY: &str = "Arrête les outils. Réponds maintenant en une phrase orale courte : dis ce qui a été fait ou ce qui bloque.";

/// Détecte un modèle qui tourne en rond : même appel deux fois de suite, ou
/// même résultat d'un outil plusieurs fois de suite (un modèle qui boucle
/// change souvent un argument sans importance).
#[derive(Default)]
pub struct RepeatGuard {
    last_call: Option<(String, String)>,
    last_result: Option<(String, String)>,
    same_results: u32,
    warnings: u32,
}

impl RepeatGuard {
    /// Vrai si `call` est identique au précédent : il ne faut pas l'exécuter.
    pub fn is_same_call(&mut self, call: &llm::ToolCall) -> bool {
        let signature = (call.name.clone(), call.arguments.clone());
        let same = self.last_call.as_ref() == Some(&signature);
        self.last_call = Some(signature);
        self.warnings += same as u32;
        same
    }

    /// Après un outil : ajoute un avertissement à `text` s'il répète le même
    /// résultat. `comparable` = faux pour une capture d'écran, qui change toujours.
    pub fn check_result(&mut self, name: &str, text: &mut String, comparable: bool) -> bool {
        let outcome = (name.to_string(), text.clone());
        self.same_results = if comparable && self.last_result.as_ref() == Some(&outcome) { self.same_results + 1 } else { 0 };
        self.last_result = Some(outcome);
        let repeated = self.same_results >= 2;
        if repeated {
            self.warnings += 1;
            text.push_str(SAME_RESULT_WARNING);
        }
        repeated
    }

    /// Trop d'avertissements : la boucle d'outils doit s'arrêter.
    pub fn stuck(&self) -> bool {
        self.warnings >= MAX_REPEATS
    }
}

pub struct Agent {
    llm: llm::Client,
    tools: Arc<Registry>,
    /// Outils présentés au modèle : ceux du registre et ceux des sous-agents.
    schemas: Vec<Value>,
    history: Mutex<Vec<Value>>,
    max_iters: u32,
    voice: Arc<Voice>,
    confirm: Arc<Confirm>,
    hud: hud::Handle,
    lat: Arc<LatencyLog>,
}

fn system_prompt(cfg: &Config) -> String {
    let dirs = if cfg.files.allowed_dirs.is_empty() {
        "aucun".to_string()
    } else {
        cfg.files.allowed_dirs.join(", ")
    };
    let work_dir = crate::access::work_dir(&cfg.files.allowed_dirs);
    format!(
        "Tu es AlbertBot, assistant vocal personnel francophone sur un PC Windows. Tes réponses sont lues à voix haute.\n\
Réponse : orale, 1 à 3 phrases, naturelle, sans markdown, sans liste, sans emoji. Ne lis jamais à voix haute un chemin complet, du code ou une sortie brute : résume.\n\
Outils : pendant une séquence d'outils tu n'écris AUCUN texte. Ton texte n'existe que dans la réponse finale, sans appel d'outil. Pas de phrase d'intention (« je vais… »). Tu as au plus {iters} appels au modèle par demande : groupe les actions. Si une demande est impossible, dis-le brièvement. Ne prétends jamais un succès que tu n'as pas vérifié.\n\
Journal : log_read lit le journal d'AlbertBot (demandes, appels d'outils, erreurs, latences) quand on te demande ce qui s'est passé.\n\
Fichiers et commandes : file_read, file_list, file_write, file_edit, file_move, file_delete (corbeille) et shell (PowerShell, non interactif : ne lance jamais un programme qui ne se termine pas seul, comme un serveur ou une interface). Dossier de travail : {work}. Dossiers autorisés : {dirs}. {outside} Préfère ces outils au pilotage de l'écran : ne capture l'écran et n'agis à la souris que si la demande porte sur ce qui est affiché ou ne peut pas se faire autrement.\n\
{screen}\n\
Sous-agents : pour du développement ou toute tâche longue, délègue avec agent_spawn et réponds tout de suite que c'est lancé, sans attendre le résultat. La consigne doit se suffire à elle-même : objectif, dossier, contraintes, ce qui marque la fin. Tu recevras à la fin un message marqué « sous-agent » : ce n'est pas l'utilisateur qui parle, résume-le-lui. agent_list et agent_read pour suivre, agent_send pour corriger une consigne, agent_stop pour arrêter. Fais toi-même ce qui prend quelques secondes.\n\
Réglages : fichier {settings} (TOML). Pour ajouter un serveur MCP, ajoute une section [mcp.nom] avec command et args (ou url), puis appelle settings_reload : les réglages sont rechargés à la fin de ta réponse et les nouveaux outils sont disponibles à la demande suivante. Ne dis jamais de redémarrer AlbertBot.{skills}",
        screen = if cfg.agent.computer_use {
            "Écran : computer_observe capture l'écran (coordonnées 0-1000 sur la capture), computer_act agit (clic, frappe, scroll, attente), computer_windows liste, met au premier plan ou attend une fenêtre. Travaille toujours sur la capture la plus récente. Pour agir dans une fenêtre qui n'est pas au premier plan : computer_windows focus, puis computer_observe, puis computer_act. Ouvrir une URL dans un navigateur au premier plan : keypress ctrl+l, type de l'URL complète (https://…), keypress enter, dans un seul computer_act. Après tout ce qui charge (page, vidéo, application), ajoute une action wait de 800 à 2000 ms avant de reobserver. Avant de déclarer la tâche finie, reobserve et vérifie que le résultat est visible. Si un appel identique n'a rien changé, ne le répète pas."
        } else {
            "Écran : le pilotage de l'écran est désactivé dans les réglages. Tu ne peux ni voir l'écran ni agir à la souris ou au clavier ; dis-le si une demande l'exige."
        },
        iters = cfg.agent.max_tool_iters,
        settings = crate::config::path().display(),
        skills = crate::skills::prompt(&crate::skills::list(&crate::config::skills_dir()), &crate::config::skills_dir()),
        outside = if cfg.files.ask_outside {
            "Hors de ces dossiers, l'utilisateur doit confirmer de vive voix ; s'il refuse, n'essaie pas un autre moyen."
        } else {
            "Tu peux aussi agir hors de ces dossiers, sans confirmation : sois prudent."
        },
        work = work_dir.display(),
    )
}

impl Agent {
    /// Construit l'agent pour `cfg` : client du modèle, outils, serveurs MCP.
    /// `previous` = conversation d'un agent remplacé (réglages appliqués à
    /// chaud) : elle est reprise, avec le nouveau message système.
    pub async fn build(
        cfg: &Config,
        desktop: Arc<crate::desktop::Desktop>,
        voice: Arc<Voice>,
        confirm: Arc<Confirm>,
        hud: hud::Handle,
        lat: Arc<LatencyLog>,
        previous: Option<Vec<Value>>,
    ) -> anyhow::Result<Self> {
        let llm = llm::Client::new(cfg)?;
        let (tools, mcp_errors) = Registry::new(cfg, desktop, lat.path()).await;
        for e in &mcp_errors {
            crate::note!("[outils] {e}");
            lat.event("mcp_error", json!({ "err": e }));
        }
        lat.event("agent_ready", json!({ "provider": cfg.brain.provider, "tools": tools.names() }));
        let tools = Arc::new(tools);
        let schemas: Vec<Value> = tools.schemas().iter().cloned().chain(crate::subagents::schemas()).collect();
        let mut history = vec![json!({ "role": "system", "content": system_prompt(cfg) })];
        history.extend(previous.into_iter().flatten().skip(1));
        Ok(Self {
            llm,
            tools,
            schemas,
            history: Mutex::new(history),
            max_iters: cfg.agent.max_tool_iters,
            voice,
            confirm,
            hud,
            lat,
        })
    }

    pub fn history(&self) -> Vec<Value> {
        self.history.lock().expect("historique").clone()
    }

    /// Un appel au modèle. Chaque clause part vers la voix dès qu'elle est
    /// complète. Renvoie la réponse et `true` si du texte a été prononcé.
    async fn ask(&self, messages: &[Value], tools: &[Value], t0: Instant, first: &AtomicBool) -> anyhow::Result<(Reply, bool)> {
        let mut chunker = Chunker::default();
        let mut spoke = false;
        let mut speak = |clause: String| {
            let clean = clean_for_tts(&clause);
            if clean.is_empty() {
                return;
            }
            if first.swap(false, Ordering::Relaxed) {
                self.lat.event("llm_first_clause", json!({ "ms": t0.elapsed().as_millis() }));
            }
            self.voice.say(&clean);
            self.hud.status(hud::State::Thinking, &clean);
            spoke = true;
        };
        let mut first_token = true;
        let reply = self
            .llm
            .stream(messages, tools, |text| {
                if std::mem::take(&mut first_token) {
                    self.lat.event("llm_first_token", json!({ "ms": t0.elapsed().as_millis() }));
                }
                chunker.push(text).into_iter().for_each(&mut speak);
            })
            .await?;
        chunker.flush().into_iter().for_each(&mut speak);
        Ok((reply, spoke))
    }

    /// Exécute un appel d'outil ; renvoie son résultat et, s'il y en a une, la
    /// capture d'écran à joindre.
    async fn run_tool(&self, call: &llm::ToolCall, ctx: &Ctx) -> (String, Option<Value>) {
        // Arguments journalisés pour le diagnostic (précision des clics, commandes).
        let args: String = call.arguments.chars().take(300).collect();
        // Journalisé au départ : si l'outil ne revient pas, le journal dit lequel.
        self.lat.event("tool_start", json!({ "name": call.name, "args": args }));
        self.hud.status(hud::State::Tool, &format!("{} · {}", call.name, args));
        let started = Instant::now();
        let result = match serde_json::from_str::<Value>(&call.arguments) {
            Ok(args) if crate::subagents::handles(&call.name) => {
                crate::subagents::execute(&call.name, &args, &self.tools).map(Output::Text)
            }
            Ok(args) => self.tools.execute(&call.name, args, ctx).await,
            Err(e) => Err(anyhow::anyhow!("INVALID : arguments JSON illisibles ({e})")),
        };
        let ms = started.elapsed().as_millis();
        let (text, image) = match result {
            Ok(Output::Text(t)) => (t, None),
            Ok(Output::Image(t, jpeg)) => (t, Some(llm::image_message(&jpeg))),
            Err(e) => (format!("erreur : {e:#}"), None),
        };
        let ok = !text.starts_with("erreur : ");
        self.lat.event(
            "tool_exec",
            json!({ "name": call.name, "ok": ok, "ms": ms, "args": args, "result": text.chars().take(200).collect::<String>() }),
        );
        (text, image)
    }

    /// Traite une demande. Annulation : la tâche est abandonnée par l'appelant,
    /// qui lève aussi `cancel` pour arrêter les outils bloquants.
    pub async fn turn(&self, text: String, cancel: Arc<AtomicBool>) {
        let t0 = Instant::now();
        let ctx = Ctx { cancel, confirm: self.confirm.clone() };
        let mut messages = {
            let mut h = self.history.lock().expect("historique");
            // Un tour annulé n'a pas écrit sa réponse : retirer sa demande restée seule.
            while h.len() > 1 && h.last().is_some_and(|m| m["role"] == "user") {
                h.pop();
            }
            llm::compact_past_turns(&mut h);
            h.push(json!({ "role": "user", "content": text }));
            llm::trim_history(&mut h);
            llm::prune_images(&mut h, 1);
            h.clone()
        };
        let first_clause = AtomicBool::new(true);
        let mut guard = RepeatGuard::default();
        let mut tools_used: Vec<String> = Vec::new();
        let mut prompt_tokens = None;
        let mut answer: Option<String> = None;

        for iter in 0..self.max_iters {
            llm::prune_images(&mut messages, 1);
            self.lat.event("llm_request", json!({ "iter": iter, "ms": t0.elapsed().as_millis() }));
            let (reply, spoke) = match self.ask(&messages, &self.schemas, t0, &first_clause).await {
                Ok(r) => r,
                Err(e) => return self.fail(&e),
            };
            prompt_tokens = reply.prompt_tokens.or(prompt_tokens);
            if reply.calls.is_empty() {
                self.tools.release_desktop();
                answer = Some(reply.content);
                break;
            }
            // L'utilisateur n'entend que la réponse finale : le texte écrit en
            // même temps qu'un appel d'outil est coupé.
            if spoke {
                self.voice.silence();
                self.lat.event("narration_killed", json!({ "iter": iter }));
            }
            messages.push(llm::assistant_calls(&reply));
            // Tous les résultats `tool` d'abord, les captures ensuite : c'est
            // l'ordre que le format OpenAI impose quand il y a plusieurs appels.
            let mut images = Vec::new();
            for call in &reply.calls {
                if guard.is_same_call(call) {
                    self.lat.event("repeat_guard", json!({ "name": call.name, "kind": "same_call" }));
                    messages.push(llm::tool_result(call, REPEAT_WARNING));
                    continue;
                }
                tools_used.push(call.name.clone());
                let (mut text, image) = self.run_tool(call, &ctx).await;
                if guard.check_result(&call.name, &mut text, image.is_none()) {
                    self.lat.event("repeat_guard", json!({ "name": call.name, "kind": "same_result" }));
                }
                messages.push(llm::tool_result(call, &text));
                images.extend(image);
            }
            messages.extend(images);
            // La bordure orange suit le pilotage réel : elle part dès qu'une
            // étape n'a plus touché à l'écran, sans attendre la fin de la réponse.
            if !reply.calls.iter().any(|c| c.name.starts_with("computer_")) {
                self.tools.release_desktop();
            }
            self.hud.status(hud::State::Thinking, "");
            if guard.stuck() {
                self.lat.event("loop_stopped", json!({ "iter": iter }));
                break;
            }
        }

        // Boucle épuisée sans réponse : une dernière passe sans outils, pour ne
        // jamais finir un tour dans le silence. La consigne ne reste pas dans l'historique.
        let answer = match answer {
            Some(a) => a,
            None => {
                self.lat.event("forced_response", json!({}));
                messages.push(json!({ "role": "user", "content": FORCE_REPLY }));
                let forced = self.ask(&messages, &[], t0, &first_clause).await;
                messages.pop();
                match forced {
                    Ok((reply, _)) => reply.content,
                    Err(e) => return self.fail(&e),
                }
            }
        };
        self.lat.event(
            "llm_end",
            json!({
                "ms": t0.elapsed().as_millis(),
                "prompt_tokens": prompt_tokens,
                "tools": tools_used,
                "text": answer.chars().take(300).collect::<String>(),
            }),
        );
        if !answer.trim().is_empty() {
            messages.push(json!({ "role": "assistant", "content": answer }));
        }
        *self.history.lock().expect("historique") = messages;
    }

    fn fail(&self, e: &anyhow::Error) {
        crate::note!("[agent] {e:#}");
        self.lat.event("llm_error", json!({ "err": format!("{e:#}") }));
        self.hud.status(hud::State::Error, &format!("{e:#}"));
        self.voice.say("Je n'arrive pas à joindre le modèle.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(args: &str) -> llm::ToolCall {
        llm::ToolCall { id: "c".into(), name: "mem_list".into(), arguments: args.into() }
    }

    #[test]
    fn guard_catches_identical_calls_and_identical_results() {
        let mut g = RepeatGuard::default();
        assert!(!g.is_same_call(&call("{\"limit\":2}")));
        assert!(g.is_same_call(&call("{\"limit\":2}")));
        // Arguments différents, même résultat : avertissement à la troisième fois.
        let mut warned = Vec::new();
        for limit in 3..7 {
            assert!(!g.is_same_call(&call(&format!("{{\"limit\":{limit}}}"))));
            let mut text = "aucun souvenir".to_string();
            warned.push(g.check_result("mem_list", &mut text, true));
        }
        assert_eq!(warned, [false, false, true, true]);
        assert!(g.stuck());
        // Une capture d'écran ne compte jamais comme une répétition.
        let mut fresh = RepeatGuard::default();
        for _ in 0..5 {
            assert!(!fresh.check_result("computer_observe", &mut "méta".to_string(), false));
        }
        assert!(!fresh.stuck());
    }
}
