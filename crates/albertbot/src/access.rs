//! Dossiers autorisés : l'agent y agit sans confirmation. Ailleurs, chaque
//! action demande une confirmation vocale.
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
/// dossier des skills fournis avec AlbertBot, toujours autorisés.
pub fn allowed(cfg_dirs: &[String]) -> Vec<String> {
    let builtin = [crate::config::work_dir(), crate::config::skills_dir()];
    cfg_dirs.iter().cloned().chain(builtin.iter().map(|d| d.display().to_string())).collect()
}

/// Dossier de travail : le premier dossier choisi par l'utilisateur, sinon
/// celui fourni avec AlbertBot.
pub fn work_dir(cfg_dirs: &[String]) -> PathBuf {
    cfg_dirs.first().map(PathBuf::from).unwrap_or_else(crate::config::work_dir)
}

/// Vrai si une commande PowerShell peut toucher autre chose que son dossier
/// courant : chemin absolu ou UNC hors des dossiers autorisés, remontée `..`,
/// dossier personnel, variable d'environnement.
/// ponytail: heuristique sur le texte, pas un bac à sable. Une commande qui
/// construit un chemin (concaténation, appel .NET) passe au travers. Pour une
/// vraie barrière : exécuter dans un conteneur ou sous un compte restreint.
pub fn shell_leaves_allowed(command: &str, allowed_dirs: &[String]) -> bool {
    let lower = command.to_lowercase();
    if ["..", "~", "$env:", "$home", "\\\\", "%"].iter().any(|m| lower.contains(m)) {
        return true;
    }
    let bytes = command.as_bytes();
    for i in 1..bytes.len() {
        let drive = bytes[i] == b':'
            && bytes[i - 1].is_ascii_alphabetic()
            && (i < 2 || !bytes[i - 2].is_ascii_alphanumeric())
            && matches!(bytes.get(i + 1), Some(b'\\' | b'/'));
        if !drive {
            continue;
        }
        let end = command[i..]
            .find(|c: char| matches!(c, '"' | '\'' | ';' | '|' | ')' | '\n') || c.is_whitespace())
            .map_or(command.len(), |n| i + n);
        let path = resolve(&command[i - 1..end], Path::new(""));
        if !is_allowed(&path, allowed_dirs) {
            return true;
        }
    }
    false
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

    #[test]
    fn shell_heuristic_flags_paths_outside() {
        let root = sandbox("shell");
        // Chemin tel qu'un utilisateur l'écrit : sans le préfixe canonique `\\?\`.
        let ok = root.join("ok").display().to_string().replace(r"\\?\", "");
        let allowed = vec![ok.clone()];
        assert!(!shell_leaves_allowed("Get-ChildItem | Sort-Object Length", &allowed));
        assert!(!shell_leaves_allowed(&format!("Get-Content '{ok}\\a.txt'"), &allowed));
        assert!(!shell_leaves_allowed("Invoke-WebRequest https://example.com -OutFile page.html", &allowed));
        assert!(shell_leaves_allowed("Remove-Item C:\\Windows\\Temp -Recurse", &allowed));
        assert!(shell_leaves_allowed("Get-Content ..\\secret.txt", &allowed));
        assert!(shell_leaves_allowed("ls $env:USERPROFILE", &allowed));
        assert!(shell_leaves_allowed("ls ~", &allowed));
        std::fs::remove_dir_all(root).ok();
    }
}
