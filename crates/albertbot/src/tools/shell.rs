//! Outil `shell` : exécute une commande PowerShell après un accord explicite.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use super::files::{show, Files};
use super::{clip, schema, Ctx};
use crate::access;

const MAX_OUTPUT_CHARS: usize = 8_000;

pub fn spec() -> Value {
    schema(
        "shell",
        crate::i18n::tr("Exécute une commande Windows PowerShell et renvoie sa sortie. Non interactif, arrêté après un délai : ne lance pas de programme qui ne se termine pas seul (serveur, interface). cwd = dossier d'exécution (dossier de travail par défaut). Chaque commande demande l'accord de l'utilisateur. Préfère les outils file_* pour lire et modifier des fichiers.", "Runs one non-interactive Windows PowerShell command with a timeout. Do not start a server or a program that needs a GUI. cwd defaults to the working folder. Every command requires approval. Prefer file_* for reading and editing files."),
        json!({ "type": "object", "properties": {
            "command": { "type": "string" },
            "cwd": { "type": "string" }
        }, "required": ["command"] }),
    )
}

/// Chaque commande est confirmée à part avec son dossier complet, sans
/// déduction sur le texte. Rend la commande et le dossier approuvés.
async fn authorize(files: &Files, args: &Value, ctx: &Ctx) -> Result<(String, PathBuf)> {
    let command = args["command"].as_str().context("INVALID : command requis")?.trim().to_string();
    let raw = args["cwd"].as_str().unwrap_or("");
    let cwd = access::resolve(raw, &files.work_dir);
    if command.is_empty() || !cwd.is_dir() {
        bail!(crate::tr_fmt!("commande vide ou dossier introuvable : {}", "empty command or folder not found: {}", show(&cwd)));
    }
    let shown = crate::tr_fmt!("Exécuter dans {} : {command}", "Run in {}: {command}", show(&cwd));
    ctx.require(crate::i18n::tr("Exécuter une commande PowerShell ? Le détail est affiché.", "Run a PowerShell command? Details are on screen."), &shown).await?;
    if ctx.stopped() || access::resolve(raw, &files.work_dir) != cwd {
        ctx.deny();
        bail!(crate::i18n::tr("Le dossier a changé pendant la confirmation : refusé.", "The folder changed during confirmation: refused."));
    }
    Ok((command, cwd))
}

pub async fn execute(files: &Files, args: &Value, ctx: &Ctx) -> Result<String> {
    let (command, cwd) = authorize(files, args, ctx).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirm::Confirm;
    use std::sync::{atomic::AtomicBool, Arc};

    // Seule l'autorisation est testée : aucune commande n'est lancée.
    #[tokio::test]
    async fn each_command_needs_its_own_answer_and_unsafe_ones_are_never_asked() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let files = Files { allowed_dirs: vec![show(&dir)], ask_outside: false, work_dir: dir.clone(), shell_timeout_s: 1, settings: "unused".into(), skills: "unused".into(), projects: "unused".into() };
        let confirm = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
        let args = json!({ "command": "Get-ChildItem" });
        let mut asking = Box::pin(authorize(&files, &args, &ctx));
        assert!(futures::poll!(&mut asking).is_pending());
        confirm.answer(confirm.simulated_press(), Some(true));
        assert_eq!(asking.await.unwrap(), ("Get-ChildItem".to_string(), dir.clone()));
        let mut again = Box::pin(authorize(&files, &args, &ctx));
        assert!(futures::poll!(&mut again).is_pending(), "un accord n'est jamais réutilisé");
        confirm.answer(confirm.simulated_press(), None);
        assert!(again.await.is_err() && ctx.stopped());
        assert!(authorize(&files, &args, &ctx).await.is_err());

        let long = "x".repeat(crate::hud::DETAIL_LIMIT);
        for command in ["Get-Date\nRemove-Item x", long.as_str(), "echo sk-abcdefghijklmnopqrstuvwxyz0123"] {
            let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
            let args = json!({ "command": command });
            let mut asking = Box::pin(authorize(&files, &args, &ctx));
            assert!(futures::poll!(&mut asking).is_ready() && !confirm.is_pending() && ctx.stopped());
        }
        let ctx = Ctx::background(Arc::new(AtomicBool::new(false)), confirm.clone());
        assert!(authorize(&files, &args, &ctx).await.is_err() && !confirm.is_pending());
    }
}
