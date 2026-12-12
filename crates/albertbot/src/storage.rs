//! Remplacement atomique : une panne ne doit pas détruire la version précédente.
use std::{fs, path::Path, sync::atomic::{AtomicU64, Ordering}};

pub(crate) fn save(path: &Path, value: &impl serde::Serialize) -> anyhow::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() { fs::create_dir_all(parent)?; }
    let tmp = path.with_extension(format!("tmp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let bytes = serde_json::to_vec(value)?;
    let mut file = fs::File::create_new(&tmp)?;
    let result = (|| {
        use std::io::Write;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(tmp); }
    Ok(result?)
}
