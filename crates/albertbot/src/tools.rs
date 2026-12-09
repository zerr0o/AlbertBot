//! Registre d'outils (phase 2) : schémas JSON figés + dispatch synchrone.
//! Validé 09/12/2026 : basalt gère le tool calling natif OpenAI en streaming
//! (delta.tool_calls + finish_reason=tool_calls, retour role:"tool" -> suite orale).
//! ponytail: registre par tour, sans état partagé — quand les outils computer use
//! arriveront (desktop, capture écran), restructurer avec des handles Arc et les
//! garde-fous T0/T1/T2 (voir spikes/p2/port-spec.md).
use anyhow::{bail, Result};
use serde_json::{json, Value};

pub struct Registry {
    specs: Vec<Value>,
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

impl Registry {
    pub fn new() -> Self {
        let specs = vec![json!({
            "type": "function",
            "function": {
                "name": "get_time",
                "description": "Renvoie l'heure locale actuelle au format HH:MM.",
                "parameters": { "type": "object", "properties": {}, "required": [] }
            }
        })];
        Self { specs }
    }

    /// Schémas pour le paramètre "tools" de la requête OpenAI.
    pub fn schemas(&self) -> Vec<Value> {
        self.specs.clone()
    }

    pub fn execute(&self, name: &str, _args: Value) -> Result<String> {
        match name {
            "get_time" => Ok(chrono::Local::now().format("%H:%M").to_string()),
            other => bail!("outil inconnu : {other}"),
        }
    }
}
