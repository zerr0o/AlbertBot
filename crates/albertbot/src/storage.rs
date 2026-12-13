//! Remplacement atomique : une panne ne doit pas détruire la version précédente.
use std::{fs, path::Path, sync::atomic::{AtomicU64, Ordering}};
use std::io::ErrorKind;
use std::os::windows::fs::MetadataExt;

const REPARSE: u32 = 0x400;

pub(crate) fn save(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    save_bytes(path, &serde_json::to_vec(value)?)
}

/// Refuser les chemins redirigés, même si la jonction se trouve au-dessus
/// de logs. Vérifier aussi les fichiers qui sont réécrits au lieu d'être retirés.
pub(crate) fn check_erase_path(path: &Path) -> std::io::Result<()> {
    let absolute = std::path::absolute(path)?;
    for component in absolute.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match fs::symlink_metadata(component) {
            Ok(m) if m.file_attributes() & REPARSE != 0 => return Err(ErrorKind::PermissionDenied.into()),
            Ok(_) => (),
            Err(e) if e.kind() == ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Effacer des fichiers gérés, jamais un arbre de dossiers.
pub(crate) fn remove_matching(dir: &Path, matches: impl Fn(&str) -> bool) -> std::io::Result<()> {
    check_erase_path(dir)?;
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut result = Ok(());
    for entry in entries {
        // Un fichier verrouillé n’empêche pas d’effacer les autres.
        let removed = entry.and_then(|entry| {
            if !entry.file_name().to_str().is_some_and(&matches) { return Ok(()); }
            let meta = fs::symlink_metadata(entry.path())?;
            if !meta.is_file() || meta.file_attributes() & REPARSE != 0 {
                return Err(ErrorKind::PermissionDenied.into());
            }
            fs::remove_file(entry.path())
        });
        result = result.and(removed);
    }
    result
}

/// Reste éventuel d'une sauvegarde atomique interrompue (extension tmp-PID-N).
pub(crate) fn is_temp_file(name: &str, stem: &str) -> bool {
    let Some(suffix) = name.strip_prefix(stem).and_then(|tail| tail.strip_prefix(".tmp-")) else { return false };
    let Some((pid, seq)) = suffix.split_once('-') else { return false };
    let (Ok(pid), Ok(seq)) = (pid.parse::<u32>(), seq.parse::<u64>()) else { return false };
    suffix == format!("{pid}-{seq}")
}

fn temporary(path: &Path) -> std::io::Result<(std::path::PathBuf, fs::File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let file = fs::File::create_new(&tmp)?;
    Ok((tmp, file))
}

/// Tester dans le même dossier que le futur remplacement, sans toucher à l'original.
pub(crate) fn check_writable(path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT};

    match path.metadata() {
        Ok(m) if m.is_dir() || m.permissions().readonly() => {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(_) => {
            // Le renommage atomique nécessite le droit de remplacer la cible.
            // Simple ouverture sans écriture, troncature ni suppression à la fermeture.
            fs::File::options().access_mode(DELETE.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0).open(path)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => (),
        Err(e) => return Err(e),
    }
    let (tmp, file) = temporary(path)?;
    drop(file);
    fs::remove_file(tmp)
}

pub(crate) fn save_bytes(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let (tmp, mut file) = temporary(path)?;
    let result = (|| {
        use std::io::Write;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(tmp); }
    Ok(result?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unremovable_entry_does_not_spare_other_managed_files() {
        let dir = std::env::temp_dir().join(format!("albert-clear-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        fs::create_dir_all(dir.join("first.log")).unwrap();
        fs::write(dir.join("first.log/user.txt"), b"kept").unwrap();
        fs::write(dir.join("last.log"), b"managed").unwrap();
        fs::write(dir.join("other.txt"), b"kept").unwrap();
        assert!(remove_matching(&dir, |n| n.ends_with(".log")).is_err());
        assert!(!dir.join("last.log").exists());
        assert!(dir.join("first.log/user.txt").is_file() && dir.join("other.txt").is_file());
        fs::remove_dir_all(dir).unwrap();
    }
}
