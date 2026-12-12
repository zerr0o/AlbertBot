//! Outils fichiers : lire, lister, écrire, modifier, déplacer, supprimer.
//! Libres dans les dossiers autorisés ; confirmation vocale ailleurs.
//! La suppression envoie à la corbeille.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::{clip, schema, Ctx};
use crate::access;

const MAX_READ_CHARS: usize = 20_000;
const MAX_LIST_ENTRIES: usize = 200;

pub fn schemas() -> Vec<Value> {
    let path = json!({ "type": "string", "description": "Chemin absolu, ou relatif au dossier de travail." });
    vec![
        schema(
            "file_read",
            "Lit un fichier texte. offset = première ligne (1 par défaut), limit = nombre de lignes.",
            json!({ "type": "object", "properties": {
                "path": path, "offset": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1 }
            }, "required": ["path"] }),
        ),
        schema(
            "file_list",
            "Liste le contenu d'un dossier (nom, taille ; les dossiers finissent par /).",
            json!({ "type": "object", "properties": { "path": path }, "required": ["path"] }),
        ),
        schema(
            "file_write",
            "Crée ou remplace un fichier texte avec content. Crée les dossiers parents.",
            json!({ "type": "object", "properties": { "path": path, "content": { "type": "string" } }, "required": ["path", "content"] }),
        ),
        schema(
            "file_edit",
            "Remplace old par new dans un fichier. old doit apparaître exactement une fois.",
            json!({ "type": "object", "properties": {
                "path": path, "old": { "type": "string" }, "new": { "type": "string" }
            }, "required": ["path", "old", "new"] }),
        ),
        schema(
            "file_move",
            "Déplace ou renomme un fichier ou un dossier. Échoue si la destination existe.",
            json!({ "type": "object", "properties": { "from": path, "to": path }, "required": ["from", "to"] }),
        ),
        schema(
            "file_delete",
            "Envoie un fichier ou un dossier à la corbeille.",
            json!({ "type": "object", "properties": { "path": path }, "required": ["path"] }),
        ),
    ]
}

pub struct Files {
    pub allowed_dirs: Vec<String>,
    /// Faux : l'utilisateur a levé la confirmation hors des dossiers autorisés.
    pub ask_outside: bool,
    pub work_dir: PathBuf,
    pub shell_timeout_s: u64,
}

/// Chemin lisible : sans le préfixe `\\?\` des chemins canoniques Windows.
pub fn show(path: &Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().with_context(|| format!("INVALID : {key} requis"))
}

impl Files {
    pub fn new(cfg: &crate::config::Files) -> Self {
        // Les dossiers fournis avec AlbertBot existent dès le premier lancement.
        let _ = std::fs::create_dir_all(crate::config::work_dir());
        let _ = std::fs::create_dir_all(crate::config::skills_dir());
        let allowed_dirs = access::allowed(&cfg.allowed_dirs);
        Self {
            allowed_dirs,
            ask_outside: cfg.ask_outside,
            work_dir: access::work_dir(&cfg.allowed_dirs),
            shell_timeout_s: cfg.shell_timeout_s.unwrap_or(60),
        }
    }

    /// Résout un chemin et, hors des dossiers autorisés, demande confirmation.
    /// `verb` décrit l'action à l'infinitif (« Supprimer »).
    async fn checked(&self, raw: &str, verb: &str, ctx: &Ctx) -> Result<PathBuf> {
        let path = access::resolve(raw, &self.work_dir);
        if self.ask_outside && !access::is_allowed(&path, &self.allowed_dirs) {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| show(&path));
            let spoken = format!("{verb} {name}, hors des dossiers autorisés ?");
            if !ctx.confirm(&spoken, &format!("{verb} {} ?", show(&path))).await {
                bail!("REFUSÉ : l'utilisateur n'a pas confirmé. N'essaie pas un autre moyen ; dis-le simplement.");
            }
        }
        Ok(path)
    }

    pub async fn execute(&self, name: &str, args: &Value, ctx: &Ctx) -> Result<String> {
        match name {
            "file_read" => {
                let path = self.checked(str_arg(args, "path")?, "Lire", ctx).await?;
                let text = std::fs::read_to_string(&path).with_context(|| format!("lecture de {}", show(&path)))?;
                let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize - 1;
                let limit = args["limit"].as_u64().map_or(usize::MAX, |n| n as usize);
                let total = text.lines().count();
                let body: Vec<&str> = text.lines().skip(offset).take(limit).collect();
                Ok(clip(format!("[{} · {total} lignes]\n{}", show(&path), body.join("\n")), MAX_READ_CHARS))
            }
            "file_list" => {
                let path = self.checked(str_arg(args, "path")?, "Lister", ctx).await?;
                let mut rows: Vec<String> = std::fs::read_dir(&path)
                    .with_context(|| format!("lecture du dossier {}", show(&path)))?
                    .flatten()
                    .map(|e| {
                        let name = e.file_name().to_string_lossy().to_string();
                        match e.metadata() {
                            Ok(m) if m.is_dir() => format!("{name}/"),
                            Ok(m) => format!("{name}  {} o", m.len()),
                            Err(_) => name,
                        }
                    })
                    .collect();
                rows.sort();
                let total = rows.len();
                rows.truncate(MAX_LIST_ENTRIES);
                Ok(format!("[{} · {total} entrées]\n{}", show(&path), rows.join("\n")))
            }
            "file_write" => {
                let path = self.checked(str_arg(args, "path")?, "Écrire", ctx).await?;
                let content = str_arg(args, "content")?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, content).with_context(|| format!("écriture de {}", show(&path)))?;
                Ok(format!("écrit : {} ({} octets)", show(&path), content.len()))
            }
            "file_edit" => {
                let path = self.checked(str_arg(args, "path")?, "Modifier", ctx).await?;
                let (old, new) = (str_arg(args, "old")?, str_arg(args, "new")?);
                if old.is_empty() || old == new {
                    bail!("old doit être non vide et différent de new : aucune modification");
                }
                let text = std::fs::read_to_string(&path).with_context(|| format!("lecture de {}", show(&path)))?;
                match text.matches(old).count() {
                    1 => {}
                    0 => bail!("old introuvable dans {} : relis le fichier", show(&path)),
                    n => bail!("old apparaît {n} fois dans {} : donne plus de contexte", show(&path)),
                }
                std::fs::write(&path, text.replacen(old, new, 1))?;
                Ok(format!("modifié : {}", show(&path)))
            }
            "file_move" => {
                let from = self.checked(str_arg(args, "from")?, "Déplacer", ctx).await?;
                let to = self.checked(str_arg(args, "to")?, "Déplacer vers", ctx).await?;
                if to.exists() {
                    bail!("la destination existe déjà : {}", show(&to));
                }
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&from, &to).with_context(|| format!("déplacement de {}", show(&from)))?;
                Ok(format!("déplacé : {} -> {}", show(&from), show(&to)))
            }
            "file_delete" => {
                let path = self.checked(str_arg(args, "path")?, "Supprimer", ctx).await?;
                if !path.exists() {
                    bail!("introuvable : {}", show(&path));
                }
                recycle(&path)?;
                Ok(format!("envoyé à la corbeille : {}", show(&path)))
            }
            other => bail!("outil inconnu : {other}"),
        }
    }
}

/// Envoie à la corbeille (récupérable), sans boîte de dialogue.
fn recycle(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, SHFILEOPSTRUCTW,
    };
    // SHFileOperation refuse le préfixe \\?\ ; la liste finit par deux zéros.
    let mut from: Vec<u16> = std::ffi::OsString::from(show(path)).encode_wide().collect();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code != 0 || op.fAnyOperationsAborted.as_bool() {
        bail!("mise à la corbeille impossible (code {code}) : {}", show(path));
    }
    Ok(())
}
