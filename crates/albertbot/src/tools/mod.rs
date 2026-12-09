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
}

pub struct Registry {
    schemas: Vec<Value>,
    desktop: Arc<Desktop>,
    files: files::Files,
    mcp: mcp::Hub,
}

fn schema(name: &str, description: &str, parameters: Value) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": description, "parameters": parameters } })
}

impl Registry {
    /// Construit le registre et connecte les serveurs MCP activés. Renvoie aussi
    /// les erreurs de connexion : un serveur en panne n'empêche pas le démarrage.
    pub async fn new(cfg: &Config, desktop: Arc<Desktop>) -> (Self, Vec<String>) {
        let (mcp, errors) = mcp::Hub::connect(&cfg.mcp).await;
        let mut schemas = vec![schema(
            "get_time",
            "Renvoie la date et l'heure locales.",
            json!({ "type": "object", "properties": {} }),
        )];
        schemas.extend(computer::schemas());
        schemas.extend(files::schemas());
        schemas.push(shell::spec());
        schemas.extend(mcp.schemas());
        let files = files::Files::new(&cfg.files);
        (Self { schemas, desktop, files, mcp }, errors)
    }

    pub fn schemas(&self) -> &[Value] {
        &self.schemas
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
fn clip(mut text: String, max_chars: usize) -> String {
    if let Some((idx, _)) = text.char_indices().nth(max_chars) {
        let total = text.chars().count();
        text.truncate(idx);
        text.push_str(&format!("\n[tronqué : {max_chars} caractères sur {total}]"));
    }
    text
}

#[cfg(test)]
mod tests {
    #[test]
    fn clip_cuts_on_a_char_boundary_and_says_so() {
        let out = super::clip("é".repeat(50), 10);
        assert!(out.starts_with(&"é".repeat(10)));
        assert!(out.contains("10 caractères sur 50"));
        assert_eq!(super::clip("court".into(), 10), "court");
    }
}
