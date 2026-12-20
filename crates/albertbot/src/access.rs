//! Ces autorisations concernent uniquement les outils de fichiers. Elles ne
//! couvrent ni PowerShell, ni l'écran, ni les appels MCP.
use std::path::{Component, Path, PathBuf};

/// Chemin absolu, sans `.` ni `..`, liens résolus pour la partie qui existe.
/// Un chemin relatif part de `base`.
pub fn resolve(path: &str, base: &Path) -> PathBuf {
    let p = Path::new(path.trim());
    let joined = if p.is_absolute() { p.to_path_buf() } else { base.join(p) };
    let mut clean = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other),
        }
    }
    // Résout les liens et jonctions sur le plus long préfixe existant : un lien
    // placé dans un dossier autorisé ne doit pas ouvrir l'accès à sa cible.
    let mut existing = clean.as_path();
    let mut rest: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if let Ok(real) = existing.canonicalize() {
            let mut out = real;
            out.extend(rest.iter().rev());
            return out;
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name);
                existing = parent;
            }
            _ => return clean,
        }
    }
}

/// Vrai si `path` (déjà passé par [`resolve`]) est dans un des dossiers autorisés.
pub fn is_allowed(path: &Path, allowed_dirs: &[String]) -> bool {
    allowed_dirs
        .iter()
        .filter_map(|d| Path::new(d).canonicalize().ok())
        .any(|d| path.starts_with(d))
}

/// Dossiers autorisés : ceux des réglages, plus le dossier de travail et le
/// dossier des skills fournis avec AlbertBot. Les écritures sensibles restent protégées.
pub fn allowed(cfg_dirs: &[String]) -> Vec<String> {
    let builtin = [crate::config::work_dir(), crate::config::skills_dir()];
    cfg_dirs.iter().cloned().chain(builtin.iter().map(|d| d.display().to_string())).collect()
}

/// Texte partagé par Albert et les missions. Ne pas envoyer une liste inactive au modèle.
pub fn scope(files: &crate::config::Files, lang: crate::i18n::Language) -> String {
    use crate::i18n::Language;
    if files.allowed_only {
        let dirs = allowed(&files.allowed_dirs).join(", ");
        match lang {
            Language::Fr => format!("Fichiers : uniquement dans {dirs}. Ne contourne pas cette limite."),
            Language::En => format!("Files: only within {dirs}. Do not bypass this limit."),
        }
    } else {
        match lang {
            Language::Fr => "Fichiers : tous les dossiers accessibles à l’utilisateur, sauf fichiers protégés.".into(),
            Language::En => "Files: all folders the user can access, except protected files.".into(),
        }
    }
}

/// Dossier de travail : le premier dossier choisi par l'utilisateur, sinon
/// celui fourni avec AlbertBot.
pub fn work_dir(cfg_dirs: &[String]) -> PathBuf {
    cfg_dirs.first().map(PathBuf::from).unwrap_or_else(crate::config::work_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("albertbot-test-{name}-{}", std::process::id()));
        std::fs::create_dir_all(d.join("ok")).unwrap();
        d.canonicalize().unwrap()
    }

    #[test]
    fn inside_outside_and_dotdot_escape() {
        let root = sandbox("access");
        let allowed = vec![root.join("ok").display().to_string()];
        let base = root.join("ok");
        assert!(is_allowed(&resolve("a.txt", &base), &allowed));
        assert!(is_allowed(&resolve("neuf/sous/b.txt", &base), &allowed));
        assert!(!is_allowed(&resolve("../hors.txt", &base), &allowed));
        assert!(!is_allowed(&resolve(&root.join("ok-voisin/x").display().to_string(), &base), &allowed));
        assert!(!is_allowed(&resolve("C:/Windows/System32/drivers/etc/hosts", &base), &allowed));
        assert!(!is_allowed(&resolve("a.txt", &base), &[]));
        std::fs::remove_dir_all(root).ok();
    }
}
