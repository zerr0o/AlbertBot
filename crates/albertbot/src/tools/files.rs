//! Outils fichiers : lire, lister, écrire, modifier, déplacer, supprimer.
//! Libres dans les dossiers autorisés ; confirmation ailleurs et pour toute
//! modification des réglages ou des skills d'AlbertBot.
//! La suppression envoie à la corbeille.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

use super::{clip, schema, Ctx};
use crate::access;

const MAX_READ_CHARS: usize = 20_000;
const MAX_LIST_ENTRIES: usize = 200;

pub fn schemas() -> Vec<Value> {
    let path = json!({ "type": "string", "description": crate::i18n::tr("Chemin absolu, ou relatif au dossier de travail.", "Absolute path or path relative to the working folder.") });
    vec![
        schema(
            "file_read",
            crate::i18n::tr("Lit un fichier texte. offset = première ligne (1 par défaut), limit = nombre de lignes.", "Reads a text file. offset is the first line (default 1), limit is the number of lines."),
            json!({ "type": "object", "properties": {
                "path": path, "offset": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1 }
            }, "required": ["path"] }),
        ),
        schema(
            "file_list",
            crate::i18n::tr("Liste le contenu d'un dossier (nom, taille ; les dossiers finissent par /).", "Lists a folder (name, size; folders end in /)."),
            json!({ "type": "object", "properties": { "path": path }, "required": ["path"] }),
        ),
        schema(
            "file_write",
            crate::i18n::tr("Crée ou remplace un fichier texte avec content. Crée les dossiers parents.", "Creates or replaces a text file with content. Creates parent folders."),
            json!({ "type": "object", "properties": { "path": path, "content": { "type": "string" } }, "required": ["path", "content"] }),
        ),
        schema(
            "file_edit",
            crate::i18n::tr("Remplace old par new dans un fichier. old doit apparaître exactement une fois.", "Replaces old with new in a file. old must occur exactly once."),
            json!({ "type": "object", "properties": {
                "path": path, "old": { "type": "string" }, "new": { "type": "string" }
            }, "required": ["path", "old", "new"] }),
        ),
        schema(
            "file_move",
            crate::i18n::tr("Déplace ou renomme un fichier ou un dossier. Échoue si la destination existe.", "Moves or renames a file or folder. Fails if the target already exists."),
            json!({ "type": "object", "properties": { "from": path, "to": path }, "required": ["from", "to"] }),
        ),
        schema(
            "file_delete",
            crate::i18n::tr("Envoie un fichier ou un dossier à la corbeille.", "Moves a file or folder to the Recycle Bin."),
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
    /// Le fichier de réglages peut contenir des clés. Les skills sont lus par le modèle.
    pub settings: PathBuf,
    /// Notes projets privées, gérées hors des outils `file_*`.
    pub projects: PathBuf,
    pub skills: PathBuf,
}

/// Comparaison sans casse : Windows ne distingue pas `A.toml` de `a.toml`.
fn lower(p: &Path) -> PathBuf {
    PathBuf::from(show(p).to_lowercase())
}

/// Chemin lisible : sans le préfixe `\\?\` des chemins canoniques Windows.
pub fn show(path: &Path) -> String {
    let s = path.display().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().with_context(|| crate::tr_fmt!("INVALID : {key} requis", "INVALID: {key} is required"))
}

impl Files {
    /// `projects` : `log_path.with_file_name(PROJECTS_FILE)`.
    pub fn new(cfg: &crate::config::Files, projects: &Path) -> Self {
        // Les dossiers fournis avec AlbertBot existent dès le premier lancement.
        let _ = std::fs::create_dir_all(crate::config::work_dir());
        let _ = std::fs::create_dir_all(crate::config::skills_dir());
        let allowed_dirs = access::allowed(&cfg.allowed_dirs);
        let protected = |p: PathBuf| lower(&access::resolve(&p.display().to_string(), Path::new("")));
        Self {
            allowed_dirs,
            ask_outside: cfg.ask_outside,
            work_dir: access::work_dir(&cfg.allowed_dirs),
            shell_timeout_s: cfg.shell_timeout_s.unwrap_or(60),
            settings: protected(crate::config::path()),
            skills: protected(crate::config::skills_dir()),
            projects: protected(projects.to_path_buf()),
        }
    }

    /// Seul `ok` (existant) est autorisé ; réglages et skills fictifs dedans.
    #[cfg(test)]
    pub(super) fn simulated(ok: &Path, projects: &Path) -> Self {
        let ok = ok.canonicalize().expect("dossier de test");
        Self {
            allowed_dirs: vec![show(&ok)], ask_outside: true, work_dir: ok.clone(), shell_timeout_s: 1,
            settings: lower(&ok.join("albertbot.toml")), skills: lower(&ok.join("skills")),
            projects: lower(&access::resolve(&projects.display().to_string(), Path::new(""))),
        }
    }

    /// Hors des dossiers autorisés (si demandé), ou modification des skills ou de leur dossier parent.
    fn needs_ok(&self, path: &Path, write: bool) -> bool {
        let p = lower(path);
        (self.ask_outside && !access::is_allowed(path, &self.allowed_dirs))
            || (write && (p.starts_with(&self.skills) || self.skills.starts_with(p)))
    }

    /// Résout les chemins. Si l'un d'eux l'exige, une seule question couvre
    /// l'effet et toutes les cibles ; seules ces cibles, inchangées après la
    /// réponse, sont rendues.
    async fn checked<const N: usize>(
        &self, raws: [&str; N], write: bool, ctx: &Ctx, shown: impl Fn(&[PathBuf; N]) -> String,
    ) -> Result<[PathBuf; N]> {
        if ctx.stopped() { bail!(crate::i18n::tr("Action annulée.", "Action cancelled.")); }
        let paths = raws.map(|r| access::resolve(r, &self.work_dir));
        // Ni lecture de clés ou de notes privées, ni élévation de droits au prochain démarrage.
        let private = [&self.settings, &self.projects];
        if paths.iter().map(|p| lower(p)).any(|p| private.iter().any(|f| **f == p || (write && f.starts_with(&p)))) {
            ctx.deny();
            bail!(crate::i18n::tr("Fichier protégé. Utilisez les Réglages d’AlbertBot.", "Protected file. Use AlbertBot Settings."));
        }
        if paths.iter().any(|p| self.needs_ok(p, write)) {
            let spoken = crate::i18n::tr("Autoriser cette action sur des fichiers ? Le détail est affiché.", "Allow this file action? Details are on screen.");
            ctx.require(spoken, &shown(&paths)).await?;
            if ctx.stopped() || raws.map(|r| access::resolve(r, &self.work_dir)) != paths {
                ctx.deny();
                bail!(crate::i18n::tr("La cible a changé pendant la confirmation : refusé.", "The target changed during confirmation: refused."));
            }
        }
        Ok(paths)
    }

    /// Un seul chemin : « Effet chemin ? ».
    async fn one(&self, raw: &str, write: bool, ctx: &Ctx, fr: &str, en: &str) -> Result<PathBuf> {
        let verb = crate::i18n::tr(fr, en);
        let [path] = self.checked([raw], write, ctx, |[p]| crate::tr_fmt!("{verb} {} ?", "{verb} {}?", show(p))).await?;
        Ok(path)
    }

    pub async fn execute(&self, name: &str, args: &Value, ctx: &Ctx) -> Result<String> {
        match name {
            "file_read" => {
                let path = self.one(str_arg(args, "path")?, false, ctx, "Lire", "Read").await?;
                let text = std::fs::read_to_string(&path).with_context(|| crate::tr_fmt!("lecture de {}", "reading {}", show(&path)))?;
                let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize - 1;
                let limit = args["limit"].as_u64().map_or(usize::MAX, |n| n as usize);
                let total = text.lines().count();
                let body: Vec<&str> = text.lines().skip(offset).take(limit).collect();
                Ok(clip(crate::tr_fmt!("[{} · {total} lignes]\n{}", "[{} · {total} lines]\n{}", show(&path), body.join("\n")), MAX_READ_CHARS))
            }
            "file_list" => {
                let path = self.one(str_arg(args, "path")?, false, ctx, "Lister", "List").await?;
                let mut rows: Vec<String> = std::fs::read_dir(&path)
                    .with_context(|| crate::tr_fmt!("lecture du dossier {}", "reading folder {}", show(&path)))?
                    .flatten()
                    .map(|e| {
                        let name = e.file_name().to_string_lossy().to_string();
                        match e.metadata() {
                            Ok(m) if m.is_dir() => format!("{name}/"),
                            Ok(m) => crate::tr_fmt!("{name}  {} o", "{name}  {} B", m.len()),
                            Err(_) => name,
                        }
                    })
                    .collect();
                rows.sort();
                let total = rows.len();
                rows.truncate(MAX_LIST_ENTRIES);
                Ok(crate::tr_fmt!("[{} · {total} entrées]\n{}", "[{} · {total} entries]\n{}", show(&path), rows.join("\n")))
            }
            "file_write" => {
                let path = self.one(str_arg(args, "path")?, true, ctx, "Créer ou remplacer", "Create or replace").await?;
                let content = str_arg(args, "content")?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, content).with_context(|| crate::tr_fmt!("écriture de {}", "writing {}", show(&path)))?;
                Ok(crate::tr_fmt!("écrit : {} ({} octets)", "written: {} ({} bytes)", show(&path), content.len()))
            }
            "file_edit" => {
                let path = self.one(str_arg(args, "path")?, true, ctx, "Modifier", "Edit").await?;
                let (old, new) = (str_arg(args, "old")?, str_arg(args, "new")?);
                if old.is_empty() || old == new {
                    bail!(crate::i18n::tr("old doit être non vide et différent de new : aucune modification", "old must be nonempty and different from new: nothing changed"));
                }
                let text = std::fs::read_to_string(&path).with_context(|| crate::tr_fmt!("lecture de {}", "reading {}", show(&path)))?;
                match text.matches(old).count() {
                    1 => {}
                    0 => bail!(crate::tr_fmt!("old introuvable dans {} : relis le fichier", "old not found in {}: read the file again", show(&path))),
                    n => bail!(crate::tr_fmt!("old apparaît {n} fois dans {} : donne plus de contexte", "old occurs {n} times in {}: provide more context", show(&path))),
                }
                std::fs::write(&path, text.replacen(old, new, 1))?;
                Ok(crate::tr_fmt!("modifié : {}", "edited: {}", show(&path)))
            }
            "file_move" => {
                // Une seule question pour la source et la destination.
                let raws = [str_arg(args, "from")?, str_arg(args, "to")?];
                let [from, to] = self.checked(raws, true, ctx, |[f, t]| {
                    crate::tr_fmt!("Déplacer {} vers {} ?", "Move {} to {}?", show(f), show(t))
                }).await?;
                if to.exists() {
                    bail!(crate::tr_fmt!("la destination existe déjà : {}", "target already exists: {}", show(&to)));
                }
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&from, &to).with_context(|| crate::tr_fmt!("déplacement de {}", "moving {}", show(&from)))?;
                Ok(crate::tr_fmt!("déplacé : {} -> {}", "moved: {} -> {}", show(&from), show(&to)))
            }
            "file_delete" => {
                let path = self.one(str_arg(args, "path")?, true, ctx, "Mettre à la corbeille", "Move to the Recycle Bin").await?;
                if !path.exists() {
                    bail!(crate::tr_fmt!("introuvable : {}", "not found: {}", show(&path)));
                }
                recycle(&path)?;
                Ok(crate::tr_fmt!("envoyé à la corbeille : {}", "moved to the Recycle Bin: {}", show(&path)))
            }
            other => bail!(crate::tr_fmt!("outil inconnu : {other}", "unknown tool: {other}")),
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
        bail!(crate::tr_fmt!("mise à la corbeille impossible (code {code}) : {}", "cannot move to the Recycle Bin (code {code}): {}", show(path)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::confirm::Confirm;
    use std::sync::{atomic::AtomicBool, Arc};

    fn sandbox(name: &str, ask_outside: bool) -> (PathBuf, Files) {
        let root = std::env::temp_dir().join(format!("albertbot-files-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        let root = root.canonicalize().unwrap();
        let mut files = Files::simulated(&root.join("ok"), &root.join("ok").join(crate::agent::PROJECTS_FILE));
        files.ask_outside = ask_outside;
        (root, files)
    }

    // Seules les autorisations sont testées : aucun fichier n'est déplacé.
    #[tokio::test]
    async fn move_asks_once_for_both_targets_and_a_refusal_is_terminal() {
        let (root, files) = sandbox("move", true);
        let confirm = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
        let out = show(&root.join("hors").join("b.txt"));
        let shown = |[f, t]: &[PathBuf; 2]| format!("{} -> {}", show(f), show(t));
        let mut asking = Box::pin(files.checked(["a.txt", out.as_str()], true, &ctx, shown));
        assert!(futures::poll!(&mut asking).is_pending());
        confirm.answer(confirm.simulated_press(), Some(true));
        let [from, to] = asking.await.unwrap();
        assert_eq!((from, show(&to)), (root.join("ok").join("a.txt"), out.clone()));
        assert!(!confirm.is_pending());
        let mut again = Box::pin(files.checked(["a.txt", out.as_str()], true, &ctx, shown));
        assert!(futures::poll!(&mut again).is_pending(), "un accord n'est jamais réutilisé");
        confirm.answer(confirm.simulated_press(), Some(false));
        assert!(again.await.is_err() && ctx.stopped());
        let args = json!({ "from": "a.txt", "to": out });
        let mut retry = Box::pin(files.execute("file_move", &args, &ctx));
        assert!(matches!(futures::poll!(&mut retry), std::task::Poll::Ready(Err(_))) && !confirm.is_pending());
        std::fs::remove_dir_all(root).ok();
    }

    #[tokio::test]
    async fn settings_and_skills_changes_ask_and_unshowable_targets_are_refused() {
        let (root, files) = sandbox("protected", false);
        let ok = root.join("ok");
        assert!(files.needs_ok(&ok.join("skills").join("x.md"), true));
        assert!(files.needs_ok(&PathBuf::from(show(&ok.join("SKILLS").join("x.md")).to_uppercase()), true));
        assert!(files.needs_ok(&ok, true), "déplacer un dossier parent touche aussi les skills");
        assert!(!files.needs_ok(&ok.join("skills").join("x.md"), false));
        assert!(!files.needs_ok(&ok.join("notes.txt"), true));
        assert!(!files.needs_ok(&root.join("hors.txt"), false), "ask_outside désactivé");

        let confirm = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
        for write in [false, true] {
            let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
            assert!(files.one("ALBERTBOT.toml", write, &ctx, "Accès", "Access").await.is_err());
            assert!(ctx.blocked() && !confirm.is_pending());
            let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
            let projects = crate::agent::PROJECTS_FILE.to_uppercase();
            assert!(files.one(&projects, write, &ctx, "Accès", "Access").await.is_err(), "notes projets privées, même autorisées");
            assert!(ctx.blocked() && !confirm.is_pending());
        }
        let long = format!("skills/{}.md", "x".repeat(crate::hud::DETAIL_LIMIT));
        let mut asking = Box::pin(files.one(&long, true, &ctx, "Modifier", "Edit"));
        assert!(futures::poll!(&mut asking).is_ready() && !confirm.is_pending() && ctx.stopped());
        let ctx = Ctx::background(Arc::new(AtomicBool::new(false)), confirm.clone());
        assert!(files.one("skills/x.md", true, &ctx, "Modifier", "Edit").await.is_err() && !confirm.is_pending());
        std::fs::remove_dir_all(root).ok();
    }
}
