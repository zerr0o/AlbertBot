//! Reprise d’une mission : les traces d’effets survivent au compactage du dialogue.
use super::*;
use std::collections::HashSet;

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
pub(super) enum Gap { Missing, Pending, Command, Tool }

impl Gap {
    pub(super) fn details(self) -> (&'static str, &'static str) {
        match self {
            Self::Missing => (tr("Aucun résultat d’outil ne confirme l’action annoncée.", "No tool result confirms the reported action."),
                tr("Il faut contrôler le résultat sur la cible, sans répéter l’action.", "Check the target without repeating the action.")),
            Self::Pending => (tr("Une opération a été interrompue sans reçu de fin. Son effet reste inconnu.", "An operation was interrupted without a receipt. Its effect is unknown."),
                tr("Vérifiez son effet avant toute nouvelle tentative.", "Check its effect before any further attempt.")),
            Self::Command => (tr("PowerShell n’a pas renvoyé de code de réussite.", "PowerShell did not return a successful exit code."),
                tr("Il faut vérifier la commande et son résultat avant de poursuivre.", "Check the command and its result before proceeding.")),
            Self::Tool => (tr("L’outil a signalé un échec sans résultat vérifiable.", "The tool failed without a verifiable result."),
                tr("Contrôlez l’état de la cible avant de reprendre.", "Check the target state before resuming.")),
        }
    }
}

#[derive(Default)]
pub(super) struct Checks {
    seen: HashSet<Key>,
    pending: HashSet<Key>,
    pub(super) observed: bool,
    result_suffices: bool,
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
                        // Reçu de fin : l’effet est connu. Les anciennes empreintes de cibles
                        // (« verified ») ne sont plus revérifiées et ne bloquent plus la reprise.
                        Some("done") => ensure!(checks.pending.remove(&key), "invalid file receipt"),
                        Some("verified") => ensure!(checks.pending.remove(&key)
                            && line["targets"].as_array().is_some_and(|t| !t.is_empty()), "invalid file receipt"),
                        _ => bail!("invalid file receipt"),
                    }
                }
                // Archives antérieures : même un appel sans réponse a pu modifier un fichier.
                Some("message") => {
                    if let Some(calls) = line["message"]["tool_calls"].as_array() {
                        for c in calls {
                            let f = &c["function"];
                            let name = f["name"].as_str().unwrap_or_default();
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

    pub(super) async fn execute(&mut self, sub: &Sub, name: &str, args: &Value, tools: &Arc<Registry>, ctx: &Ctx) -> Result<String> {
        ensure!(!ctx.stopped(), tr("Mission arrêtée.", "Mission stopped."));
        let result = self.run_tool(sub, name, args, tools, ctx).await;
        match &result {
            Err(_) => self.failure = Some(Gap::Tool),
            Ok(text) if name == "shell" && !proves(name, text) => self.failure = Some(Gap::Command),
            Ok(_) if name.starts_with("file_") && self.failure == Some(Gap::Command) => (),
            Ok(text) if name.starts_with("file_") || proves(name, text) => {
                // Seul un changement réussi pendant cette exécution compte. Une lecture ou une
                // liste n’est jamais le reçu d’un changement, ni un ancien reçu une preuve nouvelle.
                let effect = if name.starts_with("file_") { mutates(name) } else { name != "reminder" || args["action"] != "list" };
                self.observed |= effect;
                if effect || self.result_suffices { self.failure = None; }
            }
            _ => (),
        }
        result
    }

    async fn run_tool(&mut self, sub: &Sub, name: &str, args: &Value, tools: &Arc<Registry>, ctx: &Ctx) -> Result<String> {
        let checkpoint = |key: Key, result: &str| record_at(sub, json!({"kind":"effect", "key":key, "result":result}), &dir(), keep());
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
                checkpoint(key, "pending")?;
            }
            let result = crate::agent::Agent::dispatch(tools, name, args.clone(), ctx, &sub.task, chrono::Utc::now().timestamp()).await;
            if let Some(key) = key {
                checkpoint(key, "done")?;
                self.pending.remove(&key);
            }
            let (Output::Text(text) | Output::Image(text, _)) = result?;
            return Ok(text);
        }
        let key = effect(name, args, tools);
        // Un refus ou un argument incorrect ne doit pas laisser une fausse intention en suspens.
        // Les protections d’écriture (texte source, droits, fichiers internes, destination
        // existante) restent dans l’outil, vérifiées sur l’état actuel.
        let text = tools.file_operation(name, args, ctx, || {
            let key = key.context("invalid file action")?;
            ensure!(!self.seen.contains(&key), tr("Action déjà demandée, non répétée. Relis le résultat avant de conclure.",
                "Action already requested, not repeated. Read back the result before concluding."));
            ensure!(self.pending.is_empty(), tr("Action interrompue sans reçu de fin : effet incertain. Signale le blocage, sans réessayer.",
                "Interrupted action without a completion receipt: uncertain effect. Report the blocker without retrying."));
            self.seen.insert(key);
            self.pending.insert(key);
            checkpoint(key, "pending")
        }).await?;
        // Lecture ou liste : aucune intention enregistrée, donc aucun reçu.
        if let Some(key) = key {
            checkpoint(key, "done")?;
            self.pending.remove(&key);
        }
        Ok(text)
    }

    pub(super) fn gap(&self) -> Option<Gap> {
        if !self.pending.is_empty() { return Some(Gap::Pending); }
        self.failure.or_else(|| (!self.result_suffices && !self.observed).then_some(Gap::Missing))
    }

    pub(super) fn objective(&mut self, effect: bool, observed: bool) {
        self.result_suffices = !effect;
        self.observed = observed;
        self.failure = None;
    }

    pub(super) fn verified(&self) -> bool { self.gap().is_none() }

    #[cfg(test)]
    fn ready(&self) -> bool { self.gap() != Some(Gap::Pending) }
}

fn mutates(name: &str) -> bool { matches!(name, "file_write" | "file_edit" | "file_move" | "file_delete") }

/// Preuve sans fichier : commande réellement exécutée avec le code 0, ou appel MCP réussi.
/// Ni un refus, ni une erreur, ni l’heure, le journal ou un rechargement de réglages.
fn proves(name: &str, text: &str) -> bool {
    match name {
        "shell" => text.starts_with("[code 0]\n"),
        "process_start" | "process_stop" => {
            let expected = if name == "process_start" { "running" } else { "stopped" };
            serde_json::from_str::<Value>(text).is_ok_and(|v| v["status"] == expected)
        }
        "reminder" => !text.trim().is_empty(),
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
    fn evidence_follows_the_objective_not_the_wording_or_the_tool_count() {
        let mut checks = Checks::default();
        checks.objective(false, false);
        assert_eq!(checks.gap(), None);
        let raw = json!({"status":"done", "requires":"none", "result":"Hello! Welcome back.",
            "summary":"Descriptive metadata.", "report":"private-marker"}).to_string();
        let (state, _, brief) = checked_outcome("Test", Ok(raw), checks.gap());
        assert_eq!(state, State::Done);
        assert_eq!(brief.spoken(), "Hello! Welcome back.");
        checks.objective(true, false);
        assert_eq!(checks.gap(), Some(Gap::Missing));
        checks.objective(true, true);
        assert_eq!(checks.gap(), None);
        checks.pending.insert([5; 32]);
        assert_eq!(checks.gap(), Some(Gap::Pending));
        assert_eq!(checked_outcome("Test", Ok("Done".into()), checks.gap()).0, State::Blocked);
    }

    fn sandbox(name: &str) -> (std::path::PathBuf, Arc<Registry>, Sub, Ctx) {
        let root = std::env::temp_dir().join(format!("ab-{name}-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        let tools = Arc::new(Registry::simulated(&root));
        let sub = load(r#"{"kind":"meta","id":"s1","task":"test"}"#).unwrap();
        sub.persist.store(false, Ordering::Release);
        let ctx = Ctx::background(sub.cancel.clone(), Arc::new(Confirm::simulated()));
        (root, tools, sub, ctx)
    }

    #[tokio::test]
    async fn restored_edits_are_not_replayed_and_a_read_is_never_new_evidence() {
        let (root, tools, sub, ctx) = sandbox("recovery");
        let path = root.join("ok/note.txt");
        std::fs::write(&path, "A").unwrap();
        let mut run = Checks::default();
        run.objective(true, false);
        run.execute(&sub, "file_edit", &json!({"path":"note.txt","old":"A","new":"AB"}), &tools, &ctx).await.unwrap();
        assert!(run.verified(), "changement réussi pendant cette exécution");
        let journal = sub.memo.lock().unwrap().join("\n") + "\n{\"kind\":\"reset\"}";
        assert!(!journal.contains("note.txt") && !journal.contains("targets"), "empreintes seules");
        let mut resumed = Checks::restore(&journal, &tools).unwrap();
        let again = json!({"new":"AB","old":"A","path":"./NOTE.txt"});
        assert!(resumed.execute(&sub, "file_edit", &again, &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "AB");
        assert!(!resumed.verified());
        let (state, _, brief) = checked_outcome("test", Ok("Done".into()), resumed.gap());
        assert_eq!(state, State::Blocked);
        assert_eq!(brief.requires, report::Requires::None, "un refus de répétition ne sollicite pas l’utilisateur");
        assert_eq!(brief.blocker, Gap::Tool.details().0);
        assert_eq!(brief.next_action, Gap::Tool.details().1);
        let mut reread = Checks::restore(&journal, &tools).unwrap();
        reread.objective(true, false);
        reread.execute(&sub, "file_read", &json!({"path":"note.txt"}), &tools, &ctx).await.unwrap();
        reread.execute(&sub, "file_list", &json!({"path":"."}), &tools, &ctx).await.unwrap();
        assert_eq!(reread.gap(), Some(Gap::Missing), "une lecture ne prouve aucun changement");
        // Intention sans reçu de fin : ni répétition, ni nouvelle écriture, ni succès par lecture.
        let mut uncertain = Checks::restore(journal.lines().next().unwrap(), &tools).unwrap();
        assert!(uncertain.execute(&sub, "file_edit", &again, &tools, &ctx).await.is_err());
        assert!(uncertain.execute(&sub, "file_write", &json!({"path":"new.txt","content":"X"}), &tools, &ctx).await.is_err());
        assert!(!root.join("ok/new.txt").exists());
        uncertain.execute(&sub, "file_read", &json!({"path":"note.txt"}), &tools, &ctx).await.unwrap();
        assert_eq!(uncertain.gap(), Some(Gap::Pending));
        assert!(Checks::restore("{", &tools).is_err());
        sub.cancel.store(true, Ordering::Release);
        assert!(resumed.execute(&sub, "file_write", &json!({"path":"note.txt","content":"C"}), &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "AB");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn stale_historical_receipts_never_block_new_independent_work() {
        let (root, tools, sub, ctx) = sandbox("stale");
        let meta = json!({"kind":"meta", "id":"s1", "task":"move"});
        let confirm = Arc::new(Confirm::simulated());
        let mut run = Checks::default();
        let outside = json!({"path":"../outside.txt", "content":"no"});
        let denied_ctx = Ctx::background(sub.cancel.clone(), confirm.clone());
        {
            let mut denied = Box::pin(run.execute(&sub, "file_write", &outside, &tools, &denied_ctx));
            assert!(matches!(futures::poll!(&mut denied), std::task::Poll::Ready(Err(_))));
        }
        assert!(!root.join("outside.txt").exists());
        assert!(denied_ctx.blocked() && !confirm.is_pending() && sub.memo.lock().unwrap().is_empty());
        // Un vrai refus de confirmation reste terminal, sans reçu en suspens.
        let denied_ctx = Ctx::background(sub.cancel.clone(), confirm.clone());
        let skill = json!({"path":"skills/demo.md", "content":"no"});
        {
            let mut denied = Box::pin(run.execute(&sub, "file_write", &skill, &tools, &denied_ctx));
            assert!(futures::poll!(&mut denied).is_pending());
            confirm.answer(confirm.simulated_press(), Some(false));
            assert!(denied.await.is_err());
        }
        assert!(denied_ctx.blocked() && !confirm.is_pending() && sub.memo.lock().unwrap().is_empty());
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
        // Reçus d’un ancien format, avec empreintes de cibles devenues fausses.
        let (old, target, hash) = ([9u8; 32], [1u8; 32], [2u8; 32]);
        for result in [json!({"result":"pending"}), json!({"result":"verified", "targets":[[target, {"Content":hash}]]})] {
            let mut line = json!({"kind":"effect", "key":old});
            line.as_object_mut().unwrap().extend(result.as_object().unwrap().clone());
            record_at(&archive, line, &root, true).unwrap();
        }
        let text = std::fs::read_to_string(root.join("s1.jsonl")).unwrap();
        assert_eq!(info(&load(&text).unwrap()).state, State::Interrupted);
        // Historique dépassé : la source du déplacement est recréée et b.txt a changé.
        std::fs::write(root.join("ok/a.txt"), "recreated").unwrap();
        std::fs::write(root.join("ok/b.txt"), "changed").unwrap();
        let mut resumed = Checks::restore(&text, &tools).unwrap();
        resumed.objective(true, false);
        assert!(resumed.ready());
        for path in [".", "out"] {
            resumed.execute(&sub, "file_list", &json!({"path":path}), &tools, &ctx).await.unwrap();
        }
        assert_eq!(resumed.gap(), Some(Gap::Missing));
        // Pas de répétition, et les protections réelles restent actives.
        assert!(resumed.execute(&sub, "file_move", &json!({"from":"a.txt","to":"out/new.txt"}), &tools, &ctx).await.is_err());
        assert!(resumed.execute(&sub, "file_move", &json!({"from":"a.txt","to":"b.txt"}), &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(root.join("ok/b.txt")).unwrap(), "changed", "destination existante non écrasée");
        assert_eq!(resumed.gap(), Some(Gap::Tool));
        assert!(resumed.execute(&sub, "file_edit", &json!({"path":"b.txt","old":"X","new":"Y"}), &tools, &ctx).await.is_err());
        assert_eq!(std::fs::read_to_string(root.join("ok/b.txt")).unwrap(), "changed", "ancien texte comparé à l’état actuel");
        // Un nouveau résultat indépendant réussi suffit, malgré les anciens reçus.
        resumed.execute(&sub, "file_write", &json!({"path":"report.txt", "content":"new"}), &tools, &ctx).await.unwrap();
        assert!(resumed.verified());
        resumed.execute(&sub, "file_edit", &json!({"path":"b.txt","old":"changed","new":"fixed"}), &tools, &ctx).await.unwrap();
        assert!(resumed.verified());
        assert_eq!(std::fs::read_to_string(root.join("ok/b.txt")).unwrap(), "fixed");
        // Un reçu ancien sans cible reste invalide : il ne prouve aucune fin.
        let bad = [json!({"kind":"effect","key":old,"result":"pending"}), json!({"kind":"effect","key":old,"result":"verified"})]
            .map(|l| l.to_string()).join("\n");
        assert!(Checks::restore(&bad, &tools).is_err());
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
                             ("get_time", "x"), ("log_read", "x"), ("settings_reload", "x"), ("process_list", "x"), ("agent_list", "x")] {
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
