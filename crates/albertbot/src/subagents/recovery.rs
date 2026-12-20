//! Reprise d’une mission : les traces d’effets survivent au compactage du dialogue.
use super::*;
use crate::tools::{Evidence, Expected};
use std::collections::{HashMap, HashSet};

type Key = [u8; 32];

// Ne pas mémoriser le contenu d’un fichier dans l’empreinte de récupération.
fn effect(name: &str, args: &Value, tools: &Registry) -> Option<Key> {
    let path = |key: &str| args[key].as_str().map(|p| tools.file_identity(p));
    let fields = match name {
        "file_write" => json!([path("path")?, args["content"]]),
        "file_edit" => json!([path("path")?, args["old"], args["new"]]),
        "file_move" => json!([path("from")?, path("to")?]),
        "file_delete" => json!([path("path")?]),
        _ => return None,
    };
    Some(crate::agent::signature(&llm::ToolCall {
        id: String::new(), name: name.into(), arguments: fields.to_string(),
    }))
}

/// Le bilan explique le fait manquant, jamais une autorisation supposée.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Gap { Missing, Pending, Changed, Command, Tool, Reply }

impl Gap {
    pub(super) fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Missing => (tr("Aucun résultat d’outil ne confirme l’action annoncée.", "No tool result confirms the reported action."),
                tr("Il faut contrôler le résultat sur la cible, sans répéter l’action.", "Check the target without repeating the action.")),
            Self::Pending => (tr("Une opération a été interrompue sans reçu de fin. Son effet reste inconnu.", "An operation was interrupted without a receipt. Its effect is unknown."),
                tr("Vérifiez son effet avant toute nouvelle tentative.", "Check its effect before any further attempt.")),
            Self::Changed => (tr("Au moins un fichier modifié est différent ou n’a pas pu être relu.", "At least one changed file differs or could not be read back."),
                tr("Il faut comparer les fichiers concernés avant de continuer.", "Compare the affected files before continuing.")),
            Self::Command => (tr("PowerShell n’a pas renvoyé de code de réussite.", "PowerShell did not return a successful exit code."),
                tr("Il faut vérifier la commande et son résultat avant de poursuivre.", "Check the command and its result before proceeding.")),
            Self::Tool => (tr("L’outil a signalé un échec sans résultat vérifiable.", "The tool failed without a verifiable result."),
                tr("Contrôlez l’état de la cible avant de reprendre.", "Check the target state before resuming.")),
            Self::Reply => (tr("La réponse ne correspond pas au texte attendu ou est incomplète.", "The reply is incomplete or does not match the requested text."),
                tr("Il faut corriger la réponse, sans exécuter d’action.", "Correct the reply without performing an action.")),
        }
    }
}

#[derive(Default)]
pub(super) struct Checks {
    paths: Vec<String>,
    seen: HashSet<Key>,
    pending: HashSet<Key>,
    /// Dernier état attendu par cible, et preuve obtenue pendant cette exécution.
    targets: HashMap<Key, (Expected, bool)>,
    observed: bool,
    reply_only: bool,
    failure: Option<Gap>,
}

impl Checks {
    pub(super) fn restore(text: &str, tools: &Registry) -> Result<Self> {
        let mut checks = Self::default();
        let mut legacy = true;
        for raw in text.lines() {
            // Ne pas sauter une ligne illisible : elle pourrait être le seul reçu d’une écriture.
            let line: Value = serde_json::from_str(raw)?;
            match line["kind"].as_str() {
                Some("state") if line["checked"] == true => legacy = false,
                Some("effect") => {
                    let key: Key = serde_json::from_value(line["key"].clone())?;
                    match line["result"].as_str() {
                        Some("pending") => {
                            checks.seen.insert(key);
                            checks.pending.insert(key);
                        }
                        // Commande ou outil non fichier terminé dans le processus : effet connu du modèle.
                        Some("done") => ensure!(checks.pending.remove(&key), "invalid file receipt"),
                        Some("verified") => {
                            let targets: Vec<(Key, Expected)> = serde_json::from_value(line["targets"].clone())?;
                            ensure!(checks.pending.remove(&key) && !targets.is_empty(), "invalid file receipt");
                            checks.targets.extend(targets.into_iter().map(|(id, item)| (id, (item, false))));
                        }
                        _ => bail!("invalid file receipt"),
                    }
                }
                // Archives antérieures : même un appel sans réponse a pu modifier un fichier.
                Some("message") => {
                    if let Some(calls) = line["message"]["tool_calls"].as_array() {
                        for c in calls {
                            let f = &c["function"];
                            let name = f["name"].as_str().unwrap_or_default();
                            if matches!(name, "file_write" | "file_edit") {
                                if let Ok(args) = serde_json::from_str::<Value>(f["arguments"].as_str().unwrap_or_default()) {
                                    if let Some(path) = args["path"].as_str() { checks.paths.push(path.to_owned()); }
                                }
                            }
                            if legacy && matches!(name, "file_write" | "file_edit" | "file_move" | "file_delete") {
                                let args = serde_json::from_str(f["arguments"].as_str().unwrap_or_default())?;
                                let key = effect(name, &args, tools).context("invalid file action")?;
                                checks.seen.insert(key);
                                // Sans reçu, pas de réexécution ni de succès automatique.
                                checks.pending.insert(key);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(checks)
    }

    // Les chemins proviennent des appels archivés, jamais de nouveaux champs du journal.
    pub(super) async fn local_check(&mut self, tools: Arc<Registry>, cancel: Arc<AtomicBool>) -> (usize, usize, usize) {
        let mut ids: HashSet<Key> = self.targets.iter().filter_map(|(id, (expected, _))|
            matches!(expected, Expected::Content(_)).then_some(*id)).collect();
        let total = ids.len();
        if total == 0 { return (0, 0, 0); }
        let paths = std::mem::take(&mut self.paths);
        let found = tokio::task::spawn_blocking(move || {
            let mut found = Vec::new();
            let mut seen = HashSet::new();
            for path in paths.iter().rev() {
                if ids.is_empty() || cancel.load(Ordering::Acquire) { break; }
                if !seen.insert(path) { continue; }
                if let Some((id, hash)) = tools.local_hash(path, &ids) {
                    ids.remove(&id);
                    found.push((id, hash));
                }
            }
            found
        }).await.unwrap_or_default();
        let checked = found.len();
        let mut same = 0;
        for (id, hash) in found {
            if let Some((Expected::Content(expected), ok)) = self.targets.get_mut(&id) {
                *ok = *expected == hash;
                same += usize::from(*ok);
            }
        }
        self.observed |= same > 0;
        (same, checked - same, total - checked)
    }

    pub(super) async fn execute(&mut self, sub: &Sub, name: &str, args: &Value, tools: &Arc<Registry>, ctx: &Ctx) -> Result<String> {
        ensure!(!ctx.stopped(), tr("Mission arrêtée.", "Mission stopped."));
        let result = self.run_tool(sub, name, args, tools, ctx).await;
        match &result {
            Err(_) => self.failure = Some(Gap::Tool),
            Ok(text) if name == "shell" && !proves(name, text) => self.failure = Some(Gap::Command),
            Ok(_) if name.starts_with("file_") && self.failure == Some(Gap::Command) => (),
            Ok(text) if name.starts_with("file_") || proves(name, text) => {
                self.observed = true;
                self.failure = None;
            }
            _ => (),
        }
        result
    }

    async fn run_tool(&mut self, sub: &Sub, name: &str, args: &Value, tools: &Arc<Registry>, ctx: &Ctx) -> Result<String> {
        let checkpoint = |key: Key, result: &str, targets: &[(Key, Expected)]| {
            record_at(sub, json!({"kind":"effect", "key":key, "result":result, "targets":targets}), &dir(), keep())
        };
        if !name.starts_with("file_") {
            // Empreinte seule, jamais le texte de la commande. Sans reçu de fin, l’effet reste incertain.
            let listing = name == "reminder" && args["action"] == "list";
            let key = (!listing && !matches!(name, "get_time" | "log_read" | "process_list")).then(|| crate::agent::signature(&llm::ToolCall {
                id: String::new(), name: name.into(), arguments: args.to_string(),
            }));
            if let Some(key) = key {
                ensure!(!self.pending.contains(&key), tr("Action interrompue, effet incertain : non répétée. Vérifie l’état actuel avant de conclure.",
                    "Interrupted action with an uncertain effect: not repeated. Check the current state before concluding."));
                ensure!(self.pending.is_empty(), tr("Action interrompue sans reçu de fin : effet incertain. Signale le blocage, sans réessayer.",
                    "Interrupted action without a completion receipt: uncertain effect. Report the blocker without retrying."));
                self.pending.insert(key);
                checkpoint(key, "pending", &[])?;
            }
            let result = crate::agent::Agent::dispatch(tools, name, args.clone(), ctx, &sub.task, chrono::Utc::now().timestamp()).await;
            if let Some(key) = key {
                checkpoint(key, "done", &[])?;
                self.pending.remove(&key);
            }
            let (Output::Text(text) | Output::Image(text, _)) = result?;
            return Ok(text);
        }
        let key = effect(name, args, tools);
        // Un refus ou un argument incorrect ne doit pas laisser une fausse intention en suspens.
        let (text, proof) = tools.file_operation(name, args, ctx, || {
            let key = key.context("invalid file action")?;
            ensure!(!self.seen.contains(&key), tr("Action déjà demandée, non répétée. Relis le résultat avant de conclure.",
                "Action already requested, not repeated. Read back the result before concluding."));
            ensure!(self.pending.is_empty(), tr("Action interrompue sans reçu de fin : effet incertain. Signale le blocage, sans réessayer.",
                "Interrupted action without a completion receipt: uncertain effect. Report the blocker without retrying."));
            // Une cible obsolète ne verrouille pas le reste du projet. file_edit vérifie déjà le texte source.
            if name != "file_edit" {
                for field in ["path", "from", "to"] {
                    if let Some(raw) = args[field].as_str() {
                        let id = tools.file_key(raw);
                        ensure!(!matches!(self.targets.get(&id), Some((_, false))), tr(
                            "Cible non vérifiée ou modifiée : relis-la. Si le contenu a changé, utilise une modification ciblée sur le texte actuel.",
                            "Target unchecked or changed: read it back. If it changed, use a targeted edit matching the current text."));
                    }
                }
            }
            self.seen.insert(key);
            self.pending.insert(key);
            checkpoint(key, "pending", &[])
        }).await?;
        match (key, proof) {
            (Some(key), Evidence::Targets(targets)) => {
                checkpoint(key, "verified", &targets)?;
                self.pending.remove(&key);
                self.targets.extend(targets.into_iter().map(|(id, item)| (id, (item, true))));
            }
            (None, Evidence::Targets(read)) => {
                for (id, value) in read {
                    if let Some((expected, ok)) = self.targets.get_mut(&id) {
                        *ok = match (expected, value) {
                            (Expected::Content(hash), Expected::Content(actual)) => *hash == actual,
                            (Expected::Entry { exists, .. }, _) => *exists,
                            _ => false,
                        };
                    }
                }
            }
            (_, Evidence::Listing(path, entries)) => {
                for (id, (expected, ok)) in &mut self.targets {
                    if let Expected::Entry { folder, exists } = expected {
                        if *folder == path { *ok = entries.contains(id) == *exists; }
                    }
                }
            }
        }
        Ok(text)
    }

    pub(super) fn gap(&self) -> Option<Gap> {
        if !self.pending.is_empty() { return Some(Gap::Pending); }
        // Les anciens fichiers restent à contrôler pour les actions, jamais pour un simple texte.
        if !self.reply_only && self.targets.values().any(|(_, ok)| !ok) { return Some(Gap::Changed); }
        self.failure.or_else(|| (!self.observed).then_some(Gap::Missing))
    }

    pub(super) fn next_request(&mut self) {
        self.observed = false;
        self.reply_only = false;
        self.failure = None;
    }

    pub(super) fn check_reply(&mut self, task: &str, raw: &str) -> Option<String> {
        let answer = report::requested_reply(task, raw);
        self.reply_only = true;
        self.observed = answer.is_some();
        self.failure = answer.is_none().then_some(Gap::Reply);
        answer
    }

    pub(super) fn verified(&self) -> bool { self.gap().is_none() }

    #[cfg(test)]
    fn ready(&self) -> bool { !matches!(self.gap(), Some(Gap::Pending | Gap::Changed)) }
}

/// Preuve sans fichier : commande réellement exécutée avec le code 0, ou appel MCP réussi.
/// Ni un refus, ni une erreur, ni l’heure, le journal ou un rechargement de réglages.
fn proves(name: &str, text: &str) -> bool {
    match name {
        "shell" => text.starts_with("[code 0]\n"),
        "process_start" | "process_stop" => {
            let expected = if name == "process_start" { "running" } else { "stopped" };
            serde_json::from_str::<Value>(text).is_ok_and(|v| v["status"] == expected)
        }
        "reminder" | "process_list" | "agent_read" | "agent_list" | "notifications_read" | "journal_read" => !text.trim().is_empty(),
        _ => name.contains("__"),
    }
}

/// Une phrase reconnue ne déclenche jamais une nouvelle mission via le modèle.
pub(super) fn request(text: &str, lang: Language) -> Option<String> {
    let lower = text.to_lowercase();
    let mut words = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).peekable();
    if words.peek() == Some(&"albert") { words.next(); }
    let phrase = match lang { Language::Fr => ["termine", "et", "vérifie"], Language::En => ["finish", "and", "verify"] };
    for word in phrase {
        let heard = words.next()?;
        if heard != word && !(word == "vérifie" && heard == "verifie") { return None; }
    }
    let tail: Vec<_> = words.collect();
    let tail = tail.strip_prefix(&["la", "mission"]).or_else(|| tail.strip_prefix(&["the", "mission"]))
        .or_else(|| tail.strip_prefix(&["mission"])).unwrap_or(&tail);
    let digits = match tail {
        [] => return Some(String::new()),
        ["s", n] => *n,
        [n] => n.strip_prefix('s').unwrap_or(n),
        _ => return Some("?".into()),
    };
    Some(match digits {
        "un" | "une" | "one" => "s1".into(), "deux" | "two" => "s2".into(), "trois" | "three" => "s3".into(),
        n if n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty() => format!("s{n}"),
        _ => "?".into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_reply_does_not_inherit_file_checks_or_clear_an_interrupted_effect() {
        let mut checks = Checks::default();
        checks.targets.insert([3; 32], (Expected::Content([4; 32]), false));
        let instruction = Instruction::new("Greet the user.", &json!({"reply_only":true}));
        let raw = json!({"status":"done", "requires":"none", "headline":"Answer", "summary":"Hello! Welcome back."}).to_string();
        assert!(instruction.reply_only);
        let answer = checks.check_reply(&instruction.text, &raw).unwrap();
        assert_eq!(checks.gap(), None);
        let spoken = Brief { headline:answer, ..Brief::default() }.spoken();
        assert_eq!(spoken, "Hello! Welcome back.");
        checks.next_request();
        assert_eq!(checks.gap(), Some(Gap::Changed));
        checks.pending.insert([5; 32]);
        assert!(checks.check_reply(&instruction.text, &raw).is_some());
        assert_eq!(checks.gap(), Some(Gap::Pending));
    }

    #[test]
    fn literal_reply_is_checked_locally_without_claiming_an_external_action() {
        let raw = json!({"status":"done", "requires":"none", "headline":"Salut !", "summary":"Salut !"}).to_string();
        let task = "Dis simplement « Salut ! » dans ta réponse finale sans outil ni fichier.";
        let mut checks = Checks::default();
        assert_eq!(checks.check_reply(task, &raw).as_deref(), Some("Salut !"));
        assert!(checks.verified());
        let (state, _, brief) = checked_outcome(task, Ok(raw.clone()), checks.gap());
        assert_eq!(state, State::Done);
        assert_eq!(brief.headline, "Salut !");
        checks.pending.insert([1; 32]);
        assert!(!checks.verified(), "un effet incertain reste prioritaire");
        assert!(report::requested_reply("Reply only with \"Salut !\" without tools.", &raw).is_some());
        for other in ["Crée le fichier « Salut ! ».", "Réponds « Bonjour » sans outil.", "Confirme que le dossier a été créé."] {
            assert!(!report::reply_only(other) || report::requested_reply(other, &raw).is_none());
        }
        assert!(report::requested_reply(task, &raw.replace("done", "blocked")).is_none());
        assert!(report::requested_reply(task, &raw.replace("none", "user")).is_none());
        assert!(report::requested_reply(task, "Done").is_none());
    }

    #[tokio::test]
    async fn restore_skips_even_reordered_edits_after_compaction_and_needs_new_evidence() {
        let root = std::env::temp_dir().join(format!("ab-recovery-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("ok")).unwrap();
        let path = root.join("ok/note.txt");
        std::fs::write(&path, "A").unwrap();
        let tools = Arc::new(Registry::simulated(&root));
        let sub = load(r#"{"kind":"meta","id":"s1","task":"test"}"#).unwrap();
        sub.persist.store(false, Ordering::Release);
        let ctx = Ctx::background(sub.cancel.clone(), Arc::new(Confirm::simulated()));
        let mut run = Checks::default();
        run.execute(&sub, "file_edit", &json!({"path":"note.txt","old":"A","new":"AB"}), &tools, &ctx).await.unwrap();
        assert!(run.verified());
        let journal = sub.memo.lock().unwrap().join("\n") + "\n{\"kind\":\"reset\"}";
        assert!(!journal.contains("note.txt"));
        let mut resumed = Checks::restore(&journal, &tools).unwrap();
        let again = json!({"new":"AB","old":"A","path":"./NOTE.txt"});
        assert!(resumed.execute(&sub, "file_edit", &again, &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "AB");
        assert!(!resumed.verified());
        let (state, _, brief) = checked_outcome("test", Ok("Done".into()), resumed.gap());
        assert_eq!(state, State::Blocked);
        assert_eq!(brief.requires, report::Requires::User);
        let read = json!({"path":"note.txt"});
        std::fs::write(root.join("ok/other.txt"), "AB").unwrap();
        resumed.execute(&sub, "file_read", &json!({"path":"other.txt"}), &tools, &ctx).await.unwrap();
        assert!(!resumed.verified(), "même contenu mais mauvais fichier");
        std::fs::write(&path, "A!").unwrap();
        resumed.execute(&sub, "file_read", &read, &tools, &ctx).await.unwrap();
        assert!(!resumed.verified(), "le contenu a changé depuis l’arrêt");
        assert!(resumed.execute(&sub, "file_write", &json!({"path":"note.txt","content":"C"}), &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "A!");
        std::fs::write(&path, "AB").unwrap();
        resumed.execute(&sub, "file_read", &read, &tools, &ctx).await.unwrap();
        assert!(resumed.verified());
        let mut uncertain = Checks::restore(journal.lines().next().unwrap(), &tools).unwrap();
        assert!(uncertain.execute(&sub, "file_edit", &again, &tools, &ctx).await.is_err());
        uncertain.execute(&sub, "file_read", &read, &tools, &ctx).await.unwrap();
        assert!(!uncertain.verified());
        assert!(Checks::restore("{", &tools).is_err());
        sub.cancel.store(true, Ordering::Release);
        assert!(resumed.execute(&sub, "file_write", &json!({"path":"note.txt","content":"C"}), &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "AB");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn restart_checks_both_ends_of_a_move_and_all_written_files() {
        let root = std::env::temp_dir().join(format!("ab-move-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        let tools = Arc::new(Registry::simulated(&root));
        let meta = json!({"kind":"meta", "id":"s1", "task":"move"});
        let sub = load(&meta.to_string()).unwrap();
        let confirm = Arc::new(Confirm::simulated());
        let ctx = Ctx::background(sub.cancel.clone(), confirm.clone());
        let mut run = Checks::default();
        sub.persist.store(false, Ordering::Release);
        let outside = json!({"path":"../outside.txt", "content":"no"});
        {
            let mut denied = Box::pin(run.execute(&sub, "file_write", &outside, &tools, &ctx));
            assert!(matches!(futures::poll!(&mut denied), std::task::Poll::Ready(Err(_))));
        }
        assert!(!root.join("outside.txt").exists());
        assert!(ctx.blocked() && !confirm.is_pending() && sub.memo.lock().unwrap().is_empty());
        // Un vrai refus de confirmation ne doit pas non plus laisser de reçu en suspens.
        let ctx = Ctx::background(sub.cancel.clone(), confirm.clone());
        let skill = json!({"path":"skills/demo.md", "content":"no"});
        {
            let mut denied = Box::pin(run.execute(&sub, "file_write", &skill, &tools, &ctx));
            assert!(futures::poll!(&mut denied).is_pending());
            confirm.answer(confirm.simulated_press(), Some(false));
            assert!(denied.await.is_err());
        }
        assert!(ctx.blocked() && !confirm.is_pending() && sub.memo.lock().unwrap().is_empty());
        let ctx = Ctx::background(sub.cancel.clone(), confirm);
        for path in ["a.txt", "b.txt"] {
            run.execute(&sub, "file_write", &json!({"path":path, "content":"X"}), &tools, &ctx).await.unwrap();
        }
        run.execute(&sub, "file_move", &json!({"from":"a.txt","to":"out/new.txt"}), &tools, &ctx).await.unwrap();
        let archive = load(&meta.to_string()).unwrap();
        for line in [meta, json!({"kind":"message", "message":{"role":"user", "content":"move"}}),
                     json!({"kind":"state", "state":"en cours", "checked":true})] {
            record_at(&archive, line, &root, true).unwrap();
        }
        for line in sub.memo.lock().unwrap().iter() {
            record_at(&archive, serde_json::from_str(line).unwrap(), &root, true).unwrap();
        }
        let text = std::fs::read_to_string(root.join("s1.jsonl")).unwrap();
        assert_eq!(info(&load(&text).unwrap()).state, State::Interrupted);
        let mut resumed = Checks::restore(&text, &tools).unwrap();
        for path in [".", "out"] {
            resumed.execute(&sub, "file_list", &json!({"path":path}), &tools, &ctx).await.unwrap();
            assert!(!resumed.verified()); // b.txt n’a pas encore été relu.
        }
        resumed.execute(&sub, "file_read", &json!({"path":"b.txt"}), &tools, &ctx).await.unwrap();
        assert!(resumed.verified());
        std::fs::write(root.join("ok/a.txt"), "recreated").unwrap();
        resumed.execute(&sub, "file_list", &json!({"path":"."}), &tools, &ctx).await.unwrap();
        assert!(!resumed.verified());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn local_resume_verifies_eight_files_without_model_reads() {
        let root = std::env::temp_dir().join(format!("ab-local-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        let tools = Arc::new(Registry::simulated(&root));
        let sub = load(r#"{"kind":"meta","id":"s1","task":"test"}"#).unwrap();
        sub.persist.store(false, Ordering::Release);
        let ctx = Ctx::background(sub.cancel.clone(), Arc::new(Confirm::simulated()));
        let mut run = Checks::default();
        let mut lines = vec![json!({"kind":"state","checked":true}).to_string()];
        for i in 0..8 {
            let args = json!({"path":format!("{i}.txt"),"content":"A"});
            lines.push(json!({"kind":"message","message":{"role":"assistant","tool_calls":[
                {"function":{"name":"file_write","arguments":args.to_string()}}]}}).to_string());
            run.execute(&sub,"file_write",&args,&tools,&ctx).await.unwrap();
        }
        lines.extend(sub.memo.lock().unwrap().clone());
        lines.push(json!({"kind":"reset"}).to_string());
        let journal = lines.join("\n");
        let mut fresh = Checks::restore(&journal, &tools).unwrap();
        assert_eq!(fresh.local_check(tools.clone(), sub.cancel.clone()).await, (8,0,0));
        assert!(fresh.verified());
        std::fs::write(root.join("ok/7.txt"), "changed").unwrap();
        std::fs::remove_file(root.join("ok/6.txt")).unwrap();
        let mut changed = Checks::restore(&journal, &tools).unwrap();
        assert_eq!(changed.local_check(tools.clone(), sub.cancel.clone()).await, (6,1,1));
        assert!(!changed.verified());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn eight_readbacks_allow_independent_work_and_targeted_reconciliation() {
        let root = std::env::temp_dir().join(format!("ab-eight-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        let tools = Arc::new(Registry::simulated(&root));
        let sub = load(r#"{"kind":"meta","id":"s1","task":"test"}"#).unwrap();
        sub.persist.store(false, Ordering::Release);
        let ctx = Ctx::background(sub.cancel.clone(), Arc::new(Confirm::simulated()));
        let mut run = Checks::default();
        for i in 0..8 {
            run.execute(&sub,"file_write",&json!({"path":format!("{i}.txt"),"content":"A"}),&tools,&ctx).await.unwrap();
        }
        let mut resumed = Checks::restore(&sub.memo.lock().unwrap().join("\n"), &tools).unwrap();
        std::fs::write(root.join("ok/7.txt"), "changed").unwrap();
        for i in [0,4] {
            let extra: Vec<_> = (1..4).map(|j| format!("{}.txt", i+j)).collect();
            resumed.execute(&sub,"file_read",&json!({"path":format!("{i}.txt"),"additional_paths":extra}),&tools,&ctx).await.unwrap();
        }
        assert!(!resumed.verified());
        resumed.execute(&sub,"file_write",&json!({"path":"other.txt","content":"independent"}),&tools,&ctx).await.unwrap();
        assert!(resumed.execute(&sub,"file_write",&json!({"path":"7.txt","content":"overwrite"}),&tools,&ctx).await.is_err());
        resumed.execute(&sub,"file_edit",&json!({"path":"7.txt","old":"changed","new":"fixed"}),&tools,&ctx).await.unwrap();
        assert!(resumed.verified());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn interrupted_commands_are_not_replayed_and_only_real_success_counts() {
        let root = std::env::temp_dir().join(format!("ab-shell-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        std::fs::write(root.join("ok/note.txt"), "A").unwrap();
        let tools = Arc::new(Registry::simulated(&root));
        let sub = load(r#"{"kind":"meta","id":"s1","task":"shell"}"#).unwrap();
        sub.persist.store(false, Ordering::Release);
        let confirm = Arc::new(Confirm::simulated());
        let ctx = || Ctx::background(sub.cancel.clone(), confirm.clone());
        let memo = || sub.memo.lock().unwrap().len();
        // Commande vide : rejetée avant tout lancement, jamais une preuve.
        let empty = json!({"command":" "});
        let mut run = Checks::default();
        assert!(run.execute(&sub, "shell", &empty, &tools, &ctx()).await.is_err());
        assert!(!run.verified() && run.ready() && memo() == 2);
        let journal = sub.memo.lock().unwrap().join("\n");
        assert!(!journal.contains("command"), "empreinte seule");
        assert!(Checks::restore(&journal, &tools).unwrap().ready());
        // Interruption pendant la commande : seul le reçu d’intention existe.
        let mut cut = Checks::restore(journal.lines().next().unwrap(), &tools).unwrap();
        for (name, args) in [("shell", &empty), ("srv__tool", &json!({})), ("file_write", &json!({"path":"new.txt","content":"X"}))] {
            assert!(cut.execute(&sub, name, args, &tools, &ctx()).await.is_err());
            assert_eq!(memo(), 2, "{name} refusé avant tout effet");
        }
        assert!(!root.join("ok/new.txt").exists());
        cut.execute(&sub, "get_time", &json!({}), &tools, &ctx()).await.unwrap();
        assert!(!cut.verified());
        // Une commande indépendante peut servir à vérifier les fichiers dès la reprise.
        run.execute(&sub, "file_edit", &json!({"path":"note.txt","old":"A","new":"AB"}), &tools, &ctx()).await.unwrap();
        let mut resumed = Checks::restore(&sub.memo.lock().unwrap().join("\n"), &tools).unwrap();
        let n = memo();
        assert!(resumed.execute(&sub, "shell", &empty, &tools, &ctx()).await.is_err());
        assert_eq!(memo(), n + 2);
        assert!(!resumed.verified());
        resumed.execute(&sub, "file_read", &json!({"path":"note.txt"}), &tools, &ctx()).await.unwrap();
        assert!(resumed.execute(&sub, "shell", &empty, &tools, &ctx()).await.is_err());
        assert_eq!(memo(), n + 4, "les deux tentatives ont un reçu de fin");
        assert!(proves("shell", "[code 0]\nok") && proves("srv__tool", "ok"));
        for (name, text) in [("shell", "[code 1]\n"), ("shell", "[code -1]\n"), ("shell", "erreur : [code 0]\n"),
                             ("get_time", "x"), ("log_read", "x"), ("settings_reload", "x")] {
            assert!(!proves(name, text), "{name} {text}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commands_select_only_one_resumable_mission_and_share_the_outcome() {
        let mut candidates = Vec::new();
        for (n, lang, phrase, named) in [
            (1, Language::Fr, "Termine et vérifie !", "Albert, termine et vérifie la mission S 1."),
            (2, Language::En, "Finish and verify.", "Finish and verify mission two"),
        ] {
            let id = format!("s{n}");
            assert_eq!(request(phrase, lang).as_deref(), Some(""));
            assert_eq!(request(named, lang), Some(id.clone()));
            assert!(request(&format!("No, {named}"), lang).is_none());
            let sub = load(&json!({"kind":"meta","id":id,"task":"demo"}).to_string()).unwrap();
            let mut item = info(&sub);
            item.resumable = true;
            candidates.push(item);
            assert_eq!(choose(&candidates, &id).unwrap(), id);
            assert_eq!(choose(&candidates, "").is_ok(), n == 1);
        }
        let (_, text, brief) = checked_outcome("demo", Ok("Done".into()), Some(Gap::Missing));
        let disk = format!("{}\n{}", json!({"kind":"meta","id":"s3","task":"demo"}),
            brief_line(5, Kind::Blocked, &State::Blocked, &brief, &text));
        let item = info(&load(&disk).unwrap());
        assert_eq!(item.state, State::Blocked);
        assert_eq!(item.outcome, brief.spoken());
        assert!(!item.decision.is_empty());
    }
}
