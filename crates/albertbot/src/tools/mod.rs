//! Registre d'outils : schémas présentés au modèle et exécution. La liste est
//! figée au démarrage : un préfixe de prompt stable garde le cache chaud.
mod computer;
mod files;
pub(crate) use files::{Evidence, Expected};
mod heure;
pub mod mcp;
mod shell;
pub mod process;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::config::Config;
use crate::confirm::Confirm;
use crate::desktop::Desktop;

pub enum Output {
    Text(String),
    /// Texte du résultat et capture JPEG en base64.
    Image(String, String),
}

/// Une instance par tour. Un refus est terminal, un accord n’est jamais mémorisé.
pub struct Ctx {
    pub cancel: Arc<AtomicBool>,
    confirm: Arc<Confirm>,
    background: bool,
    blocked: AtomicBool,
    pub(crate) unsafe_shell: AtomicBool,
    // Un arrêt doit viser une entrée réellement observée pendant ce tour.
    listed_jobs: std::sync::Mutex<Vec<String>>,
    pub(crate) listed_reminders: std::sync::Mutex<Vec<String>>,
}

impl Ctx {
    pub fn new(cancel: Arc<AtomicBool>, confirm: Arc<Confirm>) -> Self {
        Self { cancel, confirm, background: false, blocked: AtomicBool::new(false), unsafe_shell: AtomicBool::new(false), listed_jobs: Default::default(), listed_reminders: Default::default() }
    }

    pub(crate) fn background(cancel: Arc<AtomicBool>, confirm: Arc<Confirm>) -> Self {
        Self { background: true, ..Self::new(cancel, confirm) }
    }

    pub(crate) fn blocked(&self) -> bool { self.blocked.load(Ordering::Acquire) }

    // Fermer aussi la fenêtre entre l’erreur CPAL et l’annulation du tour.
    // Les missions indépendantes n’utilisent pas la session vocale.
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire) || (!self.background && self.confirm.audio_failed())
    }

    pub(crate) fn stopped(&self) -> bool { self.blocked() || self.cancelled() }

    pub(crate) fn deny(&self) { self.blocked.store(true, Ordering::Release); }

    /// Évaluer l'autorisation à chaque itération, jamais au début du lot. Les
    /// appels sautés gardent le résultat `tool` exigé par le protocole.
    pub(crate) fn batch<'a>(&'a self, calls: &'a [crate::llm::ToolCall])
        -> impl Iterator<Item = Result<&'a crate::llm::ToolCall, Value>> + 'a {
        calls.iter().map(move |call| {
            if self.stopped() {
                Err(crate::llm::tool_result(call, crate::i18n::tr(
                    "Non exécuté : opération refusée ou annulée.", "Skipped: operation denied or cancelled.")))
            } else {
                Ok(call)
            }
        })
    }

    /// Refus terminal pour toute opération qui ne peut pas être présentée ou autorisée.
    pub(crate) async fn require(&self, spoken: &str, shown: &str) -> Result<()> {
        if !self.confirm(spoken, shown).await {
            bail!(crate::i18n::tr("Action non confirmée. Ne pas réessayer.", "Action not confirmed. Do not retry."));
        }
        Ok(())
    }

    pub async fn confirm(&self, spoken: &str, shown: &str) -> bool {
        // Un refus antérieur, Échap et le verrouillage restent prioritaires.
        if crate::config::get().files.no_confirmations {
            if self.stopped() || !self.confirm.available() || self.confirm.is_pending() {
                self.deny();
                return false;
            }
            return true;
        }
        // Même question à usage unique pour une mission. Un refus est terminal.
        if self.stopped() || !self.confirm.ask_for(spoken, shown, self.background).await || self.stopped() {
            self.deny();
            return false;
        }
        true
    }
}

pub struct Registry {
    /// Absent quand le pilotage de l’écran est désactivé.
    desktop: Option<Arc<Desktop>>,
    files: files::Files,
    jobs: Arc<process::Manager>,
    /// Chemin original pour détecter les redirections avant de toucher une fiche.
    pub(crate) skills_dir: std::path::PathBuf,
    mcp: mcp::Hub,
    log_path: std::path::PathBuf,
    /// Réveil des rappels d'agenda après une écriture réussie du modèle.
    agenda_wake: Arc<crate::agenda_watch::Wake>,
}

/// Date, jour de semaine, heure et décalage UTC de Windows, sans ambiguïté,
/// pour le prompt et `get_time`.
/// Ex. : `vendredi 11 décembre 2026, 09:05 (2026-12-11T09:05:00+01:00, UTC+01:00)`.
pub(crate) fn local_time() -> String {
    heure::local_time()
}

pub fn schema(name: &str, description: &str, parameters: Value) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": parameters } })
}

impl Registry {
    /// Construit le registre et connecte les serveurs MCP activés. Renvoie aussi
    /// les erreurs de connexion : un serveur en panne n'empêche pas le démarrage.
    pub async fn new(cfg: &Config, desktop: Arc<Desktop>, log_path: std::path::PathBuf) -> (Self, Vec<String>) {
        let (mcp, errors) = mcp::Hub::connect(&cfg.mcp).await;
        let files = files::Files::new(&cfg.files, &log_path.with_file_name(crate::agent::PROJECTS_FILE));
        let desktop = cfg.agent.computer_use.then_some(desktop);
        (Self { desktop, files, jobs: process::shared(), skills_dir: crate::config::skills_dir(), mcp, log_path, agenda_wake: Arc::default() }, errors)
    }

    /// Vrai registre sans bureau ni MCP : seul `root/ok` (créé par l’appelant)
    /// est autorisé, toute autre cible demande confirmation.
    #[cfg(test)]
    pub(crate) fn simulated(root: &std::path::Path) -> Self {
        Self {
            jobs: Arc::new(process::Manager::new(root.join(process::FILE))),
            desktop: None, files: files::Files::simulated(&root.join("ok"), &root.join(crate::agent::PROJECTS_FILE)), mcp: mcp::Hub::default(),
            skills_dir: root.join("ok/skills"), log_path: root.join("latency.jsonl"), agenda_wake: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn simulated_mission_tools(root: &std::path::Path) -> Self {
        let mut tools = Self::simulated(root);
        tools.desktop = Some(Desktop::simulated());
        tools.mcp = mcp::tests::hub(&[("test", "read", "", false)]);
        tools
    }

    pub(crate) async fn file_operation(&self, name: &str, args: &Value, ctx: &Ctx, before_change: impl FnOnce() -> Result<()>) -> Result<(String, Evidence)> {
        self.files.execute(name, args, ctx, before_change).await
    }

    /// Même résolution Windows que les outils ; aucune lecture du contenu ici.
    pub(crate) fn file_key(&self, raw: &str) -> [u8; 32] {
        files::key(&crate::access::resolve(raw, &self.files.work_dir))
    }

    /// SHA-256 local d’un fichier lisible sans question, revalidé maintenant
    /// (chemin, empreinte dans `ids`, permissions). Rend (empreinte du chemin, SHA-256).
    /// Aucun contenu rendu. Bloquant.
    pub(crate) fn local_hash(&self, raw: &str, ids: &std::collections::HashSet<[u8; 32]>) -> Option<([u8; 32], [u8; 32])> {
        self.files.local_hash(raw, ids)
    }

    pub(crate) fn file_identity(&self, raw: &str) -> String {
        files::show(&crate::access::resolve(raw, &self.files.work_dir)).to_lowercase()
    }

    /// Reconstruire les libellés dans la langue active sans rouvrir les serveurs.
    pub fn schemas(&self) -> Vec<Value> {
        let mut schemas = vec![schema(
            "get_time",
            crate::i18n::tr("Renvoie la date, le jour de la semaine, l’heure locale et le décalage UTC.",
                "Returns the date, weekday, local time and UTC offset."),
            json!({ "type": "object", "properties": {} }),
        )];
        schemas.push(schema(
            "log_read",
            crate::i18n::tr("Lit le journal de diagnostic de cette session. last : nombre d’événements récents (100 par défaut). contains : filtre par texte.",
                "Reads this session’s diagnostics. last: recent event count (default 100). contains: filter by text."),
            json!({ "type": "object", "properties": {
                "last": { "type": "integer", "minimum": 1 },
                "contains": { "type": "string" }
            } }),
        ));
        schemas.push(schema(
            "settings_reload",
            crate::i18n::tr("Après accord, recharge les réglages non sensibles à la fin de la réponse. Les permissions, fournisseurs et serveurs requièrent une intervention dans Réglages.",
                "With approval, reload non-sensitive settings after this reply. Permissions, providers and servers can only be changed in Settings."),
            json!({ "type": "object", "properties": {} }),
        ));
        if self.desktop.is_some() {
            schemas.extend(computer::schemas());
        }
        schemas.extend(files::schemas());
        schemas.push(shell::spec(self.files.ask_powershell));
        schemas.extend(process::schemas());
        schemas.extend(self.mcp.schemas());
        schemas
    }

    /// Le modèle a fini de piloter l'écran : retire la bordure orange et
    /// relâche les touches tenues.
    pub fn release_desktop(&self) {
        if let Some(desktop) = &self.desktop { desktop.release(); }
    }

    /// Lecture seule de l'agenda pour les rappels autonomes : réponse JSON
    /// entière de l'unique `agenda_lire` (24 h, 100 max, moins de 30 s).
    /// Ne passe ni par le modèle ni par le journal.
    pub async fn agenda_read(&self) -> Result<String> {
        self.mcp.agenda_read().await
    }

    pub(crate) fn watch_name(&self, source: crate::inbox::watch::Source, server: &str) -> Option<&str> {
        self.mcp.watch_name(source, server)
    }

    pub(crate) async fn watch_read(&self, source: crate::inbox::watch::Source, server: &str) -> Option<Value> {
        self.mcp.watch_read(source, server).await
    }

    /// Lecteurs MCP génériques (`serveur__outil`) : lecture seule explicite, sans paramètre requis.
    pub(crate) fn watch_tools(&self) -> Vec<String> {
        self.mcp.watch_tools()
    }

    /// Empreinte du serveur, de l’outil, du schéma et des annotations ; `None` si inéligible.
    pub(crate) fn watch_identity(&self, name: &str) -> Option<[u8; 32]> {
        self.mcp.watch_identity(name)
    }

    /// Appel `{}` borné (12 s, taille max), JSON uniquement, éligibilité revérifiée.
    pub(crate) async fn watch_query(&self, name: &str) -> Option<Value> {
        self.mcp.watch_query(name).await
    }

    /// Réveil partagé avec `agenda_watch::run`.
    pub(crate) fn agenda_wake(&self) -> Arc<crate::agenda_watch::Wake> {
        self.agenda_wake.clone()
    }

    pub(crate) async fn process(&self, name: &str, args: &Value, ctx: &Ctx, request: &str) -> Result<Output> {
        self.jobs.execute(&self.files, name, args, ctx, request).await.map(Output::Text)
    }

    pub async fn execute(&self, name: &str, args: Value, ctx: &Ctx) -> Result<Output> {
        if ctx.stopped() { bail!(crate::i18n::tr("Action annulée.", "Action cancelled.")); }
        match name {
            "get_time" => Ok(Output::Text(local_time())),
            "settings_reload" => {
                let cfg = Config::load(&crate::config::path())?.ok_or_else(|| anyhow::anyhow!(crate::i18n::tr(
                    "Fichier de réglages absent. Aucun changement.", "Settings file not found. No changes made."
                )))?;
                let live = crate::config::get();
                // Ni un fichier écrit par un outil, ni son rechargement ne donnent de nouveaux droits.
                if !cfg.same_protected_settings(&live) {
                    ctx.deny();
                    bail!(crate::i18n::tr(
                        "Modification sensible refusée. Faites ce changement dans Réglages puis cliquez sur Appliquer.",
                        "Sensitive change refused. Make the change in Settings and click Apply."
                    ));
                }
                ctx.require(
                    crate::i18n::tr("Recharger les réglages et reconnecter les serveurs ?", "Reload settings and reconnect servers?"),
                    crate::i18n::tr("Recharger le fichier des réglages et reconnecter les serveurs MCP ?", "Reload the settings file and reconnect MCP servers?")
                ).await?;
                crate::orchestrator::apply_config_after_turn(cfg);
                Ok(Output::Text(crate::i18n::tr("Réglages valides : ils seront rechargés à la fin de cette réponse.", "Valid settings: they will reload after this reply.").into()))
            }
            "log_read" => {
                let text = std::fs::read_to_string(&self.log_path)?;
                Ok(Output::Text(log_tail(&text, args["last"].as_u64().unwrap_or(100) as usize, args["contains"].as_str())))
            }
            n if n.starts_with("computer_") => {
                if ctx.background {
                    ctx.deny();
                    bail!(crate::i18n::tr("Contrôle du PC réservé à l’agent principal.", "Computer use is reserved for the main agent."));
                }
                let Some(desktop) = &self.desktop else {
                    ctx.deny();
                    bail!(crate::i18n::tr("Contrôle du PC désactivé.", "Computer use is off."));
                };
                computer::dispatch(desktop.clone(), n, args, ctx).await
            }
            n if n.starts_with("file_") => self.file_operation(name, &args, ctx, || Ok(())).await.map(|(text, _)| Output::Text(text)),
            "shell" => shell::execute(&self.files, &args, ctx).await.map(Output::Text),
            n if self.mcp.has(n) => {
                // Garde horaire : un décalage incohérent est refusé avant
                // envoi, le modèle corrige et refait l'appel lui-même.
                if heure::guarded(n) {
                    heure::check_agenda(&args).map_err(anyhow::Error::msg)?;
                }
                self.mcp.authorize(n, &args, ctx)?;
                let result = self.mcp.call(n, args).await;
                after_mcp_call(&self.mcp, &self.agenda_wake, n, result.is_ok());
                result.map(Output::Text)
            }
            other => bail!(crate::tr_fmt!("outil inconnu : {other}", "unknown tool: {other}")),
        }
    }
}

/// Après un appel MCP : une écriture d'agenda réussie réveille les rappels
/// (sans effet s'ils sont désactivés). Ni lecture ni nouvel appel ici.
fn after_mcp_call(mcp: &mcp::Hub, wake: &crate::agenda_watch::Wake, name: &str, ok: bool) {
    if ok && mcp.is_agenda_write(name) {
        wake.signal();
    }
}

/// Borne un résultat d'outil : un résultat énorme remplit le contexte et
/// ralentit tous les appels suivants.
pub fn clip(mut text: String, max_chars: usize) -> String {
    if let Some((idx, _)) = text.char_indices().nth(max_chars) {
        let total = text.chars().count();
        text.truncate(idx);
        text.push_str(&crate::tr_fmt!("\n[tronqué : {max_chars} caractères sur {total}]", "\n[truncated: {max_chars} of {total} characters]"));
    }
    text
}

/// Les `last` derniers événements du journal qui contiennent `contains`.
fn log_tail(journal: &str, last: usize, contains: Option<&str>) -> String {
    let lines: Vec<&str> = journal.lines().filter(|l| contains.is_none_or(|c| l.contains(c))).collect();
    let kept = &lines[lines.len().saturating_sub(last)..];
    clip(crate::tr_fmt!("[{} événements sur {}]\n{}", "[{} of {} events]\n{}", kept.len(), lines.len(), kept.join("\n")), 30_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn no_confirmations_is_opt_in_and_respects_cancellation_and_denial() {
        let mut cfg = Config::parse("").unwrap();
        assert!(!cfg.files.no_confirmations);
        cfg.files.no_confirmations = true;
        assert!(!cfg.same_protected_settings(&Config::parse("").unwrap()));
        crate::config::TEST_CONFIG.scope(Arc::new(cfg), async {
            let c = Arc::new(Confirm::simulated());
            for background in [false, true] {
                let cancel = Arc::new(AtomicBool::new(false));
                let ctx = if background { Ctx::background(cancel.clone(), c.clone()) }
                          else { Ctx::new(cancel.clone(), c.clone()) };
                assert!(ctx.confirm("Test", "Test").await);
                assert!(!c.is_pending());
                if background { ctx.deny(); } else { cancel.store(true, Ordering::Release); }
                assert!(!ctx.confirm("Test", "Test").await);
                assert!(!c.is_pending());
            }
        }).await;
    }

    #[tokio::test]
    async fn yes_is_single_use_and_a_refusal_stops_the_whole_turn() {
        let c = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), c.clone());
        for (detail, yes) in [("Lire A ?", true), ("Lire A ?", true), ("Read B?", true), ("Delete B?", false)] {
            let mut question = Box::pin(ctx.confirm(detail, detail));
            assert!(futures::poll!(&mut question).is_pending());
            c.answer(c.simulated_press(), Some(yes));
            assert_eq!(question.await, yes);
        }
        assert!(ctx.blocked());
        assert!(!ctx.confirm("Autre moyen ?", "C").await && !c.is_pending());
    }

    #[tokio::test]
    async fn refusal_skips_even_preapproved_tools_in_the_same_batch() {
        let calls = ["shell", "file_read", "get_time"].map(|name| crate::llm::ToolCall {
            id: format!("id-{name}"), name: name.into(), arguments: "{}".into(),
        });
        for background in [false, true] {
            let c = Arc::new(Confirm::simulated());
            let mut ctx = Ctx::new(Arc::new(AtomicBool::new(false)), c.clone());
            ctx.background = background;
            let mut batch = ctx.batch(&calls);
            let first = batch.next().unwrap().unwrap();
            assert_eq!(first.name, "shell");
            let mut question = Box::pin(ctx.require("Allow?", "Allow test?"));
            assert!(futures::poll!(&mut question).is_pending());
            c.answer(c.simulated_press(), Some(false));
            assert!(question.await.is_err());
            for call in &calls[1..] {
                let Err(skipped) = batch.next().unwrap() else { panic!("a later call was allowed") };
                assert_eq!(skipped["role"], "tool");
                assert_eq!(skipped["tool_call_id"], call.id);
            }
            assert!(batch.next().is_none() && ctx.blocked() && !c.is_pending());
        }
    }

    #[tokio::test]
    async fn cancellation_wins_even_after_a_yes() {
        let c = Arc::new(Confirm::simulated());
        let cancel = Arc::new(AtomicBool::new(false));
        let ctx = Ctx::new(cancel.clone(), c.clone());
        let mut question = Box::pin(ctx.confirm("Lire ?", "Lire A ?"));
        assert!(futures::poll!(&mut question).is_pending());
        c.answer(c.simulated_press(), Some(true));
        cancel.store(true, Ordering::Release);
        assert!(!question.await);
        assert!(!ctx.confirm("Lire ?", "Lire B ?").await && !c.is_pending());
    }

    #[tokio::test]
    async fn mission_approvals_use_the_talk_key_and_never_steal_another_question() {
        let (tx, _) = std::sync::mpsc::channel();
        let hud = crate::hud::Handle::new(tx);
        let voice = Arc::new(crate::voice::Voice::new(Default::default(), 48000, tokio::runtime::Handle::current()));
        let c = Arc::new(Confirm::simulated_with(voice, hud.clone()));
        let first = Ctx::background(Arc::default(), c.clone());
        let other = Ctx::background(Arc::default(), c.clone());
        let mut question = Box::pin(first.confirm("Lire ?", "Lire A ?"));
        assert!(futures::poll!(&mut question).is_pending());
        assert!(!other.confirm("Lire ?", "Lire B ?").await && other.blocked());
        c.answer(c.simulated_press(), Some(true));
        assert!(question.await && !c.is_pending());
        assert_eq!(hud.state(), crate::hud::State::Ready);
        let mut again = Box::pin(first.confirm("Lire ?", "Lire A ?"));
        assert!(futures::poll!(&mut again).is_pending());
        c.clear();
        assert!(!again.await && first.stopped());
    }

    #[test]
    fn only_a_successful_agenda_write_signals_an_active_watcher() {
        let hub = mcp::tests::hub(&[("agenda", "agenda_creer", "", false), ("agenda", "agenda_lire", "", true), ("fs", "write_file", "", false)]);
        let wake = crate::agenda_watch::Wake::default();
        // Aucun moteur actif (rappels désactivés) : rien, même après création.
        after_mcp_call(&hub, &wake, "agenda__agenda_creer", true);
        assert!(!wake.test_take());
        let _active = wake.test_enter();
        for (name, ok) in [("agenda__agenda_lire", true), ("fs__write_file", true), ("agenda__agenda_creer", false), ("get_time", true)] {
            after_mcp_call(&hub, &wake, name, ok);
            assert!(!wake.test_take(), "{name}");
        }
        after_mcp_call(&hub, &wake, "agenda__agenda_creer", true);
        assert!(wake.test_take() && !wake.test_take());
    }

    #[tokio::test]
    async fn computer_tools_without_desktop_are_a_terminal_refusal() {
        let root = std::env::temp_dir().join(format!("albertbot-registry-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("ok")).unwrap();
        let tools = Registry::simulated(&root);
        assert!(!tools.schemas().iter().any(|s| s["function"]["name"].as_str().is_some_and(|n| n.starts_with("computer_"))));
        let c = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), c.clone());
        assert!(tools.execute("computer_observe", json!({}), &ctx).await.is_err());
        assert!(ctx.blocked() && !c.is_pending());
        tools.release_desktop();
        std::fs::remove_dir(root.join("ok")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn log_tail_filters_then_keeps_the_most_recent() {
        let journal = "a outil\nb\nc outil\nd outil\n";
        assert_eq!(super::log_tail(journal, 2, Some("outil")), "[2 événements sur 3]\nc outil\nd outil");
        assert_eq!(super::log_tail(journal, 10, None).lines().count(), 5);
    }

    #[test]
    fn clip_cuts_on_a_char_boundary_and_says_so() {
        let out = super::clip("é".repeat(50), 10);
        assert!(out.starts_with(&"é".repeat(10)));
        assert!(out.contains("10 caractères sur 50"));
        assert_eq!(super::clip("court".into(), 10), "court");
    }
}
