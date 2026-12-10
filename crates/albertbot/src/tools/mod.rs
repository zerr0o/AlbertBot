//! Registre d'outils : schémas présentés au modèle et exécution. La liste est
//! figée au démarrage : un préfixe de prompt stable garde le cache chaud.
mod computer;
mod files;
pub mod mcp;
mod shell;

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

/// Ce dont un outil a besoin pendant un tour.
pub struct Ctx {
    /// Levé quand le tour est annulé (Échap, nouvelle demande).
    pub cancel: Arc<AtomicBool>,
    pub confirm: Arc<Confirm>,
    /// L'utilisateur a déjà dit oui pendant cette tâche : les actions
    /// suivantes hors des dossiers autorisés ne redemandent pas.
    pub granted: AtomicBool,
}

impl Ctx {
    pub fn new(cancel: Arc<AtomicBool>, confirm: Arc<Confirm>) -> Self {
        Self { cancel, confirm, granted: AtomicBool::new(false) }
    }

    /// Demande une confirmation, sauf si elle a déjà été donnée pour cette tâche.
    pub async fn confirm(&self, spoken: &str, shown: &str) -> bool {
        if self.granted.load(Ordering::Relaxed) {
            return true;
        }
        let yes = self.confirm.ask(spoken, shown).await;
        self.granted.store(yes, Ordering::Relaxed);
        yes
    }
}

pub struct Registry {
    schemas: Vec<Value>,
    desktop: Arc<Desktop>,
    files: files::Files,
    mcp: mcp::Hub,
    log_path: std::path::PathBuf,
}

pub fn schema(name: &str, description: &str, parameters: Value) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": parameters } })
}

impl Registry {
    /// Construit le registre et connecte les serveurs MCP activés. Renvoie aussi
    /// les erreurs de connexion : un serveur en panne n'empêche pas le démarrage.
    pub async fn new(cfg: &Config, desktop: Arc<Desktop>, log_path: std::path::PathBuf) -> (Self, Vec<String>) {
        let (mcp, errors) = mcp::Hub::connect(&cfg.mcp).await;
        let mut schemas = vec![schema(
            "get_time",
            "Renvoie la date et l'heure locales.",
            json!({ "type": "object", "properties": {} }),
        )];
        schemas.push(schema(
            "log_read",
            "Lit le journal d'AlbertBot depuis son démarrage : demandes, appels d'outils avec arguments et résultats, erreurs, latences. last = nombre d'événements les plus récents (100 par défaut). contains = ne garde que les lignes qui contiennent ce texte.",
            json!({ "type": "object", "properties": {
                "last": { "type": "integer", "minimum": 1 },
                "contains": { "type": "string" }
            } }),
        ));
        schemas.push(schema(
            "settings_reload",
            "Recharge les réglages d'AlbertBot depuis son fichier, à la fin de la réponse en cours : fournisseur, touches, voix, serveurs MCP (reconnexion et nouvelle liste d'outils). À appeler après avoir modifié le fichier de réglages.",
            json!({ "type": "object", "properties": {} }),
        ));
        if cfg.agent.computer_use {
            schemas.extend(computer::schemas());
        }
        schemas.extend(files::schemas());
        schemas.push(shell::spec());
        schemas.extend(mcp.schemas());
        let files = files::Files::new(&cfg.files);
        (Self { schemas, desktop, files, mcp, log_path }, errors)
    }

    pub fn schemas(&self) -> &[Value] {
        &self.schemas
    }

    /// Le modèle a fini de piloter l'écran : retire la bordure orange et
    /// relâche les touches tenues.
    pub fn release_desktop(&self) {
        self.desktop.release();
    }

    pub fn names(&self) -> Vec<String> {
        self.schemas
            .iter()
            .filter_map(|s| s["function"]["name"].as_str().map(str::to_string))
            .collect()
    }

    pub async fn execute(&self, name: &str, args: Value, ctx: &Ctx) -> Result<Output> {
        match name {
            "get_time" => Ok(Output::Text(chrono::Local::now().format("%A %d/%m/%Y %H:%M").to_string())),
            "settings_reload" => {
                let text = std::fs::read_to_string(crate::config::path())?;
                let cfg = Config::parse(&text).map_err(|e| anyhow::anyhow!("fichier de réglages invalide, rien n'est rechargé : {e}"))?;
                crate::orchestrator::apply_config_after_turn(cfg);
                Ok(Output::Text("réglages valides : ils seront rechargés à la fin de cette réponse".into()))
            }
            "log_read" => {
                let text = std::fs::read_to_string(&self.log_path)?;
                Ok(Output::Text(log_tail(&text, args["last"].as_u64().unwrap_or(100) as usize, args["contains"].as_str())))
            }
            n if n.starts_with("computer_") => {
                // Captures et pauses bloquantes : hors du runtime async.
                let desktop = self.desktop.clone();
                let cancel = ctx.cancel.clone();
                let name = name.to_string();
                tokio::task::spawn_blocking(move || {
                    computer::execute(&desktop, &name, &args, &|| cancel.load(Ordering::Relaxed))
                })
                .await?
            }
            n if n.starts_with("file_") => self.files.execute(name, &args, ctx).await.map(Output::Text),
            "shell" => shell::execute(&self.files, &args, ctx).await.map(Output::Text),
            n if self.mcp.has(n) => self.mcp.call(n, args).await.map(Output::Text),
            other => bail!("outil inconnu : {other}"),
        }
    }
}

/// Borne un résultat d'outil : un résultat énorme remplit le contexte et
/// ralentit tous les appels suivants.
pub fn clip(mut text: String, max_chars: usize) -> String {
    if let Some((idx, _)) = text.char_indices().nth(max_chars) {
        let total = text.chars().count();
        text.truncate(idx);
        text.push_str(&format!("\n[tronqué : {max_chars} caractères sur {total}]"));
    }
    text
}

/// Les `last` derniers événements du journal qui contiennent `contains`.
fn log_tail(journal: &str, last: usize, contains: Option<&str>) -> String {
    let lines: Vec<&str> = journal.lines().filter(|l| contains.is_none_or(|c| l.contains(c))).collect();
    let kept = &lines[lines.len().saturating_sub(last)..];
    clip(format!("[{} événements sur {}]\n{}", kept.len(), lines.len(), kept.join("\n")), 30_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_yes_holds_for_the_rest_of_the_task() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let queue: crate::audio::PlaybackQueue = Default::default();
        let voice = Arc::new(crate::voice::Voice::new(queue, 48000, tokio::runtime::Handle::current()));
        let confirm = Arc::new(Confirm::new(voice, crate::hud::Handle::new(tx)));
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
        let asking = { let c = confirm.clone(); tokio::spawn(async move { while !c.is_pending() { tokio::task::yield_now().await; } c.answer(Some(true)); }) };
        assert!(ctx.confirm("Supprimer a ?", "a").await);
        asking.await.unwrap();
        // Plus de question : sans réponse, ce second appel attendrait 45 s.
        assert!(tokio::time::timeout(std::time::Duration::from_millis(200), ctx.confirm("Supprimer b ?", "b")).await.unwrap());
        // Une nouvelle tâche redemande.
        let next = Ctx::new(Arc::new(AtomicBool::new(false)), confirm);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(200), next.confirm("Supprimer c ?", "c")).await.is_err());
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
