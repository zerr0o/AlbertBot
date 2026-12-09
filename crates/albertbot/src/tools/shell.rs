//! Outil `shell` : exécute une commande PowerShell dans le dossier de travail.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::Duration;

use super::files::{show, Files};
use super::{clip, schema, Ctx};
use crate::access;

const MAX_OUTPUT_CHARS: usize = 8_000;

pub fn spec() -> Value {
    schema(
        "shell",
        "Exécute une commande Windows PowerShell et renvoie sa sortie. Non interactif, arrêté après un délai : ne lance pas de programme qui ne se termine pas seul (serveur, interface). cwd = dossier d'exécution (dossier de travail par défaut). Préfère les outils file_* pour lire et modifier des fichiers.",
        json!({ "type": "object", "properties": {
            "command": { "type": "string" },
            "cwd": { "type": "string" }
        }, "required": ["command"] }),
    )
}

pub async fn execute(files: &Files, args: &Value, ctx: &Ctx) -> Result<String> {
    let command = args["command"].as_str().context("INVALID : command requis")?;
    let cwd = match args["cwd"].as_str() {
        Some(c) => access::resolve(c, &files.work_dir),
        None => access::resolve("", &files.work_dir),
    };
    if !cwd.is_dir() {
        bail!("dossier introuvable : {}", show(&cwd));
    }
    let free = !files.ask_outside
        || (access::is_allowed(&cwd, &files.allowed_dirs) && !access::shell_leaves_allowed(command, &files.allowed_dirs));
    if !free {
        let shown: String = command.chars().take(160).collect();
        if !ctx.confirm.ask("Exécuter une commande hors des dossiers autorisés ?", &format!("Exécuter : {shown}")).await {
            bail!("REFUSÉ : l'utilisateur n'a pas confirmé. N'essaie pas un autre moyen ; dis-le simplement.");
        }
    }
    // kill_on_drop : un tour annulé (tâche abandonnée) tue la commande.
    let child = tokio::process::Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; {command}"))
        .current_dir(show(&cwd))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .creation_flags(crate::NO_WINDOW)
        .spawn()
        .context("lancement de powershell.exe")?;
    let timeout = Duration::from_secs(files.shell_timeout_s);
    let Ok(out) = tokio::time::timeout(timeout, child.wait_with_output()).await else {
        bail!("commande arrêtée après {} s", files.shell_timeout_s);
    };
    let out = out?;
    let mut text = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
    let err = String::from_utf8_lossy(&out.stderr);
    if !err.trim().is_empty() {
        text.push_str(&format!("\n[stderr]\n{}", err.trim_end()));
    }
    let code = out.status.code().unwrap_or(-1);
    Ok(clip(format!("[code {code}]\n{text}"), MAX_OUTPUT_CHARS))
}
