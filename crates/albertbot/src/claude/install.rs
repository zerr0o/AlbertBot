//! Binaire natif de Claude Code, sans shell ni lancement. Claude Desktop porte le même nom : il est écarté.
use crate::llm::ProviderError;
use anyhow::{Context, Result};
use std::{ffi::OsString, path::{Path, PathBuf}};

pub(super) fn executable() -> Result<PathBuf> {
    let var = |k: &str| std::env::var_os(k).map(PathBuf::from);
    find(var("USERPROFILE"), var("LOCALAPPDATA"), var("ProgramFiles"), std::env::var_os("PATH").unwrap_or_default())
        .context(ProviderError::new("claude_missing", None, "Claude Code"))
}

/// Ordre : installeur natif, liens WinGet (utilisateur puis machine), puis PATH. Aucun parcours récursif.
fn find(home: Option<PathBuf>, local: Option<PathBuf>, programs: Option<PathBuf>, path: OsString) -> Option<PathBuf> {
    let links = |p: PathBuf| p.join("Microsoft/WinGet/Links");
    home.map(|p| p.join(".local/bin")).into_iter()
        .chain(local.map(links))
        .chain(programs.map(|p| p.join("WinGet/Links")))
        .chain(std::env::split_paths(&path))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("claude.exe"))
        .find(|exe| exe.is_file() && !desktop(exe))
}

/// Claude Desktop : MSIX (WindowsApps), Squirrel (`AnthropicClaude\app-x`, `Update.exe` voisin) ou dossier `Claude`.
/// La cible réelle d’un lien est aussi vérifiée ; une cible illisible est refusée.
fn desktop(exe: &Path) -> bool {
    let Ok(real) = exe.canonicalize() else { return true };
    // Seulement les dossiers proches : un profil nommé `Claude` (C:\Users\Claude\.local\bin) reste valable.
    [exe, real.as_path()].iter().any(|p| p.ancestors().skip(1).take(3).enumerate().any(|(depth, d)| {
        let name = d.file_name().unwrap_or_default().to_string_lossy();
        ["windowsapps", "anthropicclaude", "slack", "squirrel"].contains(&name.to_lowercase().as_str())
            || (depth < 2 && (name.eq_ignore_ascii_case("Claude") || d.join("Update.exe").is_file()))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fichiers factices (jamais exécutés) dans un dossier temporaire propre au test.
    fn fake(root: &Path, dir: &str) -> PathBuf {
        let dir = root.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("claude.exe"), b"not a program").unwrap();
        dir
    }

    #[test]
    fn native_cli_wins_and_desktop_copies_are_ignored() {
        let root = std::env::temp_dir().join(format!("albertbot-claude-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let squirrel = fake(&root, "Local/AnthropicClaude/app-1.0.0");
        std::fs::write(root.join("Local/AnthropicClaude/Update.exe"), b"").unwrap();
        let store = fake(&root, "Local/Microsoft/WindowsApps");
        let named = fake(&root, "Programs/Claude");
        let update = fake(&root, "Other/app-2.0");
        std::fs::write(root.join("Other/Update.exe"), b"").unwrap();
        let path = std::env::join_paths([squirrel, store, named, update, "relative".into()]).unwrap();
        let home = Some(root.join("Home"));
        let local = Some(root.join("Local"));
        let programs = Some(root.join("Programs"));
        assert_eq!(find(home.clone(), local.clone(), programs.clone(), path.clone()), None);

        let cli = fake(&root, "Tools/cli");
        let mut dirs: Vec<_> = std::env::split_paths(&path).collect();
        dirs.push(cli.clone());
        let path = std::env::join_paths(dirs).unwrap();
        assert_eq!(find(home.clone(), local.clone(), programs.clone(), path.clone()), Some(cli.join("claude.exe")));
        let machine = fake(&root, "Programs/WinGet/Links");
        assert_eq!(find(home.clone(), local.clone(), programs.clone(), path.clone()), Some(machine.join("claude.exe")));
        let user = fake(&root, "Local/Microsoft/WinGet/Links");
        assert_eq!(find(home.clone(), local.clone(), programs.clone(), path.clone()), Some(user.join("claude.exe")));
        let native = fake(&root, "Home/.local/bin");
        assert_eq!(find(home, local, programs, path), Some(native.join("claude.exe")));
        assert_eq!(find(None, None, None, "relative".into()), None);
        let profile = fake(&root, "Users/Claude/.local/bin");
        assert_eq!(find(Some(root.join("Users/Claude")), None, None, "".into()), Some(profile.join("claude.exe")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
