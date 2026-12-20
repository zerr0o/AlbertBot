//! Outils fichiers : lire, lister, écrire, modifier, déplacer, supprimer.
//! Accès global ou limité à la liste, même sans confirmation. Réglages privés
//! exclus dans les deux cas, écritures de skills soumises au mode d’accord.
//! La suppression envoie à la corbeille.
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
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
            crate::i18n::tr("Lit 1 à 6 fichiers texte indépendants, mêmes limites par fichier. offset = première ligne (1 par défaut), limit = nombre de lignes.", "Reads 1 to 6 independent text files, same limits per file. offset is the first line (default 1), limit is the number of lines."),
            json!({ "type": "object", "properties": {
                "path": path, "additional_paths": {"type":"array","maxItems":5,"items":{"type":"string"}}, "offset": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1 }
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

/// Preuves des outils, avant troncature du texte transmis au modèle.
/// Aucun chemin ou contenu en clair dans les reçus de reprise.
pub(crate) type Key = [u8; 32];

pub(super) fn key(path: &Path) -> Key {
    Sha256::digest(show(path).to_lowercase().as_bytes()).into()
}

#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) enum Expected {
    Content(Key),
    Entry { folder: Key, exists: bool },
}

pub(crate) enum Evidence {
    Targets(Vec<(Key, Expected)>),
    Listing(Key, std::collections::HashSet<Key>),
}

impl Evidence {
    fn content(path: &Path, text: &str) -> Self {
        Self::Targets(vec![(key(path), Expected::Content(Sha256::digest(text.as_bytes()).into()))])
    }
}

fn entry(path: &Path, exists: bool) -> (Key, Expected) {
    (key(path), Expected::Entry { folder: key(path.parent().unwrap_or(path)), exists })
}

pub struct Files {
    pub allowed_dirs: Vec<String>,
    pub allowed_only: bool,
    pub work_dir: PathBuf,
    pub ask_powershell: bool,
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
            allowed_only: cfg.allowed_only,
            work_dir: access::work_dir(&cfg.allowed_dirs),
            ask_powershell: cfg.ask_powershell && !cfg.no_confirmations,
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
            allowed_dirs: vec![show(&ok)], allowed_only: true, work_dir: ok.clone(),
            ask_powershell: crate::config::Files::default().ask_powershell, shell_timeout_s: 8,
            settings: lower(&ok.join("albertbot.toml")), skills: lower(&ok.join("skills")),
            projects: lower(&access::resolve(&projects.display().to_string(), Path::new(""))),
        }
    }

    fn outside(&self, path: &Path) -> bool {
        self.allowed_only && !access::is_allowed(path, &self.allowed_dirs)
    }

    fn needs_ok(&self, path: &Path, write: bool) -> bool {
        let p = lower(path);
        write && (p.starts_with(&self.skills) || self.skills.starts_with(p))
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
        let jobs = self.projects.with_file_name(super::process::FILE);
        let private = [&self.settings, &self.projects, &jobs];
        if paths.iter().map(|p| lower(p)).any(|p| private.iter().any(|f| **f == p || (write && f.starts_with(&p)))) {
            ctx.deny();
            bail!(crate::i18n::tr("Fichier protégé. Utilisez les Réglages d’AlbertBot.", "Protected file. Use AlbertBot Settings."));
        }
        // Une restriction de périmètre n’est pas une demande de confirmation.
        if paths.iter().any(|p| self.outside(p)) {
            ctx.deny();
            bail!(crate::i18n::tr("Dossier hors liste. Modifiez l’accès dans Réglages → Outils.",
                "Folder not allowed. Change folder access in Settings → Tools."));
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

    /// Ne pas déduire le succès d’une écriture de la taille fournie par le modèle.
    fn write_checked(path: &Path, content: &str) -> Result<()> {
        std::fs::write(path, content).with_context(|| crate::tr_fmt!("écriture de {}", "writing {}", show(path)))?;
        anyhow::ensure!(std::fs::read(path)? == content.as_bytes(), crate::i18n::tr(
            "Contenu différent à la relecture. Vérifie le fichier.", "Contents changed on readback. Check the file."));
        Ok(())
    }

    pub async fn execute(&self, name: &str, args: &Value, ctx: &Ctx, before_change: impl FnOnce() -> Result<()>) -> Result<(String, Evidence)> {
        // Aucun verrou pendant une autorisation. Sérialiser ensuite la lecture-modification-écriture.
        static CHANGES: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let begin = || {
            if ctx.stopped() { bail!(crate::i18n::tr("Action annulée.", "Action cancelled.")); }
            before_change()
        };
        match name {
            "file_read" => {
                let mut paths = vec![str_arg(args, "path")?];
                if let Some(extra) = args.get("additional_paths") {
                    let extra = extra.as_array().filter(|v| v.len() <= 5).context("additional_paths: 0–5")?;
                    for raw in extra {
                        let raw = raw.as_str().filter(|s| !s.trim().is_empty()).context("additional_paths: string")?;
                        if !paths.contains(&raw) { paths.push(raw); }
                    }
                }
                let offset = args["offset"].as_u64().unwrap_or(1).max(1) as usize - 1;
                let limit = args["limit"].as_u64().map_or(usize::MAX, |n| n as usize);
                let budget = MAX_READ_CHARS / paths.len();
                let mut parts = Vec::new();
                let mut targets = Vec::new();
                for raw in paths {
                    // Contrôle individuel, jamais d’autorisation pour le lot entier.
                    if ctx.stopped() { bail!(crate::i18n::tr("Action annulée.", "Action cancelled.")); }
                    let path = self.one(raw, false, ctx, "Lire", "Read").await?;
                    if ctx.stopped() { bail!(crate::i18n::tr("Action annulée.", "Action cancelled.")); }
                    let text = std::fs::read_to_string(&path).with_context(|| crate::tr_fmt!("lecture de {}", "reading {}", show(&path)))?;
                    let total = text.lines().count();
                    let body: Vec<&str> = text.lines().skip(offset).take(limit).collect();
                    parts.push(clip(crate::tr_fmt!("[{} · {total} lignes]\n{}", "[{} · {total} lines]\n{}", show(&path), body.join("\n")), budget));
                    targets.push((key(&path), Expected::Content(Sha256::digest(text.as_bytes()).into())));
                }
                Ok((parts.join("\n\n"), Evidence::Targets(targets)))
            }
            "file_list" => {
                let path = self.one(str_arg(args, "path")?, false, ctx, "Lister", "List").await?;
                let mut entries = std::collections::HashSet::new();
                let mut rows = std::fs::read_dir(&path)
                    .with_context(|| crate::tr_fmt!("lecture du dossier {}", "reading folder {}", show(&path)))?
                    .map(|e| {
                        let e = e?;
                        if ctx.background { entries.insert(key(&e.path())); }
                        let name = e.file_name().to_string_lossy().to_string();
                        Ok(match e.metadata() {
                            Ok(m) if m.is_dir() => format!("{name}/"),
                            Ok(m) => crate::tr_fmt!("{name}  {} o", "{name}  {} B", m.len()),
                            Err(_) => name,
                        })
                    })
                    .collect::<std::io::Result<Vec<String>>>()?;
                rows.sort();
                let total = rows.len();
                rows.truncate(MAX_LIST_ENTRIES);
                let result = crate::tr_fmt!("[{} · {total} entrées]\n{}", "[{} · {total} entries]\n{}", show(&path), rows.join("\n"));
                Ok((result, Evidence::Listing(key(&path), entries)))
            }
            "file_write" => {
                let path = self.one(str_arg(args, "path")?, true, ctx, "Créer ou remplacer", "Create or replace").await?;
                let _lock = CHANGES.lock().expect("fichiers");
                let content = str_arg(args, "content")?;
                begin()?;
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                Self::write_checked(&path, content)?;
                let result = crate::tr_fmt!("écrit : {} ({} octets)", "written: {} ({} bytes)", show(&path), content.len());
                Ok((result, Evidence::content(&path, content)))
            }
            "file_edit" => {
                let path = self.one(str_arg(args, "path")?, true, ctx, "Modifier", "Edit").await?;
                let (old, new) = (str_arg(args, "old")?, str_arg(args, "new")?);
                if old.is_empty() || old == new {
                    bail!(crate::i18n::tr("old doit être non vide et différent de new : aucune modification", "old must be nonempty and different from new: nothing changed"));
                }
                let _lock = CHANGES.lock().expect("fichiers");
                let text = std::fs::read_to_string(&path).with_context(|| crate::tr_fmt!("lecture de {}", "reading {}", show(&path)))?;
                match text.matches(old).count() {
                    1 => {}
                    0 => bail!(crate::tr_fmt!("old introuvable dans {} : relis le fichier", "old not found in {}: read the file again", show(&path))),
                    n => bail!(crate::tr_fmt!("old apparaît {n} fois dans {} : donne plus de contexte", "old occurs {n} times in {}: provide more context", show(&path))),
                }
                let updated = text.replacen(old, new, 1);
                begin()?;
                Self::write_checked(&path, &updated)?;
                Ok((crate::tr_fmt!("modifié : {}", "edited: {}", show(&path)), Evidence::content(&path, &updated)))
            }
            "file_move" => {
                // Une seule question pour la source et la destination.
                let raws = [str_arg(args, "from")?, str_arg(args, "to")?];
                let [from, to] = self.checked(raws, true, ctx, |[f, t]| {
                    crate::tr_fmt!("Déplacer {} vers {} ?", "Move {} to {}?", show(f), show(t))
                }).await?;
                let _lock = CHANGES.lock().expect("fichiers");
                if to.exists() {
                    bail!(crate::tr_fmt!("la destination existe déjà : {}", "target already exists: {}", show(&to)));
                }
                begin()?;
                if let Some(parent) = to.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&from, &to).with_context(|| crate::tr_fmt!("déplacement de {}", "moving {}", show(&from)))?;
                anyhow::ensure!(!from.try_exists()? && to.try_exists()?, crate::i18n::tr("Déplacement non vérifié.", "Move not verified."));
                let result = crate::tr_fmt!("déplacé : {} -> {}", "moved: {} -> {}", show(&from), show(&to));
                Ok((result, Evidence::Targets(vec![entry(&from, false), entry(&to, true)])))
            }
            "file_delete" => {
                let path = self.one(str_arg(args, "path")?, true, ctx, "Mettre à la corbeille", "Move to the Recycle Bin").await?;
                let _lock = CHANGES.lock().expect("fichiers");
                if !path.exists() {
                    bail!(crate::tr_fmt!("introuvable : {}", "not found: {}", show(&path)));
                }
                begin()?;
                recycle(&path)?;
                anyhow::ensure!(!path.try_exists()?, crate::i18n::tr("Suppression non vérifiée.", "Deletion not verified."));
                let result = crate::tr_fmt!("envoyé à la corbeille : {}", "moved to the Recycle Bin: {}", show(&path));
                Ok((result, Evidence::Targets(vec![entry(&path, false)])))
            }
            other => bail!(crate::tr_fmt!("outil inconnu : {other}", "unknown tool: {other}")),
        }
    }
}

/// Plafond de l’empreinte locale, pour borner le temps et la mémoire.
const MAX_HASH_BYTES: u64 = 16 << 20;

impl Files {
    /// SHA-256 d’un fichier local déjà lisible sans question, revalidé maintenant.
    /// Aucun contenu rendu. Bloquant.
    pub(super) fn local_hash(&self, raw: &str, ids: &std::collections::HashSet<Key>) -> Option<(Key, Key)> {
        use std::io::Read;
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        let path = access::resolve(raw, &self.work_dir);
        let p = lower(&path);
        let jobs = self.projects.with_file_name(super::process::FILE);
        let id = key(&path);
        if !ids.contains(&id) || [&self.settings, &self.projects, &jobs].contains(&&p) || self.outside(&path) || !local_drive(&path) {
            return None;
        }
        // FILE_FLAG_OPEN_REPARSE_POINT : un lien est ouvert lui-même, puis refusé.
        let file = std::fs::OpenOptions::new().read(true).custom_flags(0x0020_0000).open(&path).ok()?;
        let meta = file.metadata().ok()?;
        // Lien, périphérique, hors ligne ou à télécharger (fichiers cloud).
        const SPECIAL: u32 = 0x400 | 0x40 | 0x1000 | 0x4_0000 | 0x40_0000;
        if !meta.is_file() || meta.file_attributes() & SPECIAL != 0 || meta.len() > MAX_HASH_BYTES || !same_target(&file, &p) {
            return None;
        }
        let mut hasher = Sha256::new();
        let n = std::io::copy(&mut (&file).take(MAX_HASH_BYTES + 1), &mut hasher).ok()?;
        (n == meta.len()).then(|| (id, hasher.finalize().into()))
    }
}

/// Lecteur local (fixe ou amovible), jamais un partage réseau ou un chemin UNC.
fn local_drive(path: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    let s = show(path);
    let root = match s.as_bytes() {
        [d, b':', b'\\', ..] if d.is_ascii_alphabetic() => &s[..3],
        _ => return false,
    };
    // DRIVE_REMOVABLE = 2, DRIVE_FIXED = 3.
    matches!(unsafe { GetDriveTypeW(&windows::core::HSTRING::from(root)) }, 2 | 3)
}

/// Le fichier ouvert est bien le chemin validé, sans dossier remplacé entre-temps.
fn same_target(file: &std::fs::File, lowered: &Path) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED};
    let mut buf = [0u16; 2048];
    let n = unsafe { GetFinalPathNameByHandleW(windows::Win32::Foundation::HANDLE(file.as_raw_handle()), &mut buf, FILE_NAME_NORMALIZED) } as usize;
    n > 0 && n < buf.len() && lower(&PathBuf::from(String::from_utf16_lossy(&buf[..n]))) == lowered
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

    fn sandbox(name: &str, allowed_only: bool) -> (PathBuf, Files) {
        let root = std::env::temp_dir().join(format!("albertbot-files-{name}-{}", std::process::id()));
        std::fs::create_dir_all(root.join("ok")).unwrap();
        let root = root.canonicalize().unwrap();
        let mut files = Files::simulated(&root.join("ok"), &root.join("ok").join(crate::agent::PROJECTS_FILE));
        files.allowed_only = allowed_only;
        (root, files)
    }

    // Seules les autorisations sont testées : aucun fichier n'est déplacé.
    #[tokio::test]
    async fn no_confirmations_can_edit_an_env_file_without_a_ticket() {
        let (root, files) = sandbox("no-confirm-env", false);
        let mut cfg = crate::config::Config::default();
        cfg.files.no_confirmations = true;
        let path = root.join(".env");
        std::fs::write(&path, "PORT=8080").unwrap();
        crate::config::TEST_CONFIG.scope(Arc::new(cfg), async {
            let confirm = Arc::new(Confirm::simulated());
            let ctx = Ctx::background(Arc::new(AtomicBool::new(false)), confirm.clone());
            let args = serde_json::json!({"path":"../.env"});
            let (read, _) = files.execute("file_read", &args, &ctx, || Ok(())).await.unwrap();
            assert!(read.contains("PORT=8080"));
            let change = serde_json::json!({"path":"../.env","old":"8080","new":"8090"});
            files.execute("file_edit", &change, &ctx, || Ok(())).await.unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "PORT=8090");
            assert!(!confirm.is_pending());
        }).await;
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn restricted_folders_are_enforced_even_without_confirmations() {
        let (root, files) = sandbox("restricted", true);
        let mut cfg = crate::config::Config::default();
        cfg.files.no_confirmations = true;
        let ok = root.join("ok/a.txt");
        std::fs::write(&ok, "original").unwrap();
        crate::config::TEST_CONFIG.scope(Arc::new(cfg), async {
            let confirm = Arc::new(Confirm::simulated());
            for background in [false, true] {
                let ctx = || if background { Ctx::background(Arc::default(), confirm.clone()) }
                             else { Ctx::new(Arc::default(), confirm.clone()) };
                assert!(files.execute("file_read", &json!({"path":"a.txt"}), &ctx(), || Ok(())).await.is_ok());
                for (name, args) in [
                    ("file_read", json!({"path":"a.txt", "additional_paths":["../private.txt"]})),
                    ("file_list", json!({"path":".."})),
                    ("file_move", json!({"from":"a.txt", "to":"../private.txt"})),
                    ("file_write", json!({"path":"../private.txt", "content":"x"})),
                ] {
                    let run = ctx();
                    assert!(files.execute(name, &args, &run, || panic!("effect outside allowlist")).await.is_err());
                    assert!(run.blocked() && !confirm.is_pending());
                }
            }
        }).await;
        assert_eq!(std::fs::read_to_string(&ok).unwrap(), "original");
        assert!(!root.join("private.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn move_asks_once_for_both_targets_and_a_refusal_is_terminal() {
        let (root, files) = sandbox("move", true);
        let confirm = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(Arc::new(AtomicBool::new(false)), confirm.clone());
        let out = show(&root.join("ok").join("skills").join("b.txt"));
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
        let mut retry = Box::pin(files.execute("file_move", &args, &ctx, || Ok(())));
        assert!(matches!(futures::poll!(&mut retry), std::task::Poll::Ready(Err(_))) && !confirm.is_pending());
        std::fs::remove_dir_all(root).ok();
    }

    #[test]
    fn local_hash_revalidates_without_asking_or_exposing() {
        let (root, mut files) = sandbox("hash", true);
        let ok = root.join("ok");
        std::fs::write(ok.join("a.txt"), "abc").unwrap();
        std::fs::write(root.join("hors.txt"), "abc").unwrap();
        std::fs::write(ok.join("albertbot.toml"), "k").unwrap();
        let id = |p: &Path| std::collections::HashSet::from([key(&access::resolve(&show(p), Path::new("")))]);
        let a = key(&ok.join("a.txt"));
        let h = key(&root.join("hors.txt"));
        let want: Key = Sha256::digest(b"abc").into();
        assert_eq!(files.local_hash("a.txt", &id(&ok.join("a.txt"))), Some((a, want)));
        assert_eq!(files.local_hash("A.TXT", &id(&ok.join("a.txt"))), Some((a, want)), "Windows ignore la casse");
        assert_eq!(files.local_hash("a.txt", &id(&ok.join("b.txt"))), None, "autre empreinte de chemin");
        assert_eq!(files.local_hash("albertbot.toml", &id(&ok.join("albertbot.toml"))), None, "fichier protégé");
        assert_eq!(files.local_hash("", &id(&ok)), None, "dossier");
        let out = show(&root.join("hors.txt"));
        assert_eq!(files.local_hash(&out, &id(&root.join("hors.txt"))), None, "hors liste");
        files.allowed_only = false;
        assert_eq!(files.local_hash(&out, &id(&root.join("hors.txt"))), Some((h, want)));
        assert_eq!(files.local_hash(r"\\localhost\C$\x.txt", &id(Path::new(r"\\localhost\C$\x.txt"))), None, "partage réseau");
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
        assert!(!files.needs_ok(&root.join("hors.txt"), false), "accès à tous les dossiers");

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
            let ctx = Ctx::new(Arc::default(), confirm.clone());
            assert!(files.one("PROCESSES.JSON", write, &ctx, "Accès", "Access").await.is_err());
            assert!(ctx.blocked() && !confirm.is_pending());
        }
        let long = format!("skills/{}.md", "x".repeat(crate::hud::DETAIL_LIMIT));
        let mut asking = Box::pin(files.one(&long, true, &ctx, "Modifier", "Edit"));
        assert!(futures::poll!(&mut asking).is_ready() && !confirm.is_pending() && ctx.stopped());
        let ctx = Ctx::background(Arc::new(AtomicBool::new(false)), confirm.clone());
        let mut question = Box::pin(files.one("skills/x.md", true, &ctx, "Modifier", "Edit"));
        assert!(futures::poll!(&mut question).is_pending());
        confirm.answer(confirm.simulated_press(), Some(false));
        assert!(question.await.is_err() && ctx.blocked() && !confirm.is_pending());
        std::fs::remove_dir_all(root).ok();
    }
}
