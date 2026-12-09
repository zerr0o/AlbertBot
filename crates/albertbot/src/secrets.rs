//! Clés API : gestionnaire d'identifiants Windows, sinon variable d'environnement.
//! Une clé n'est jamais écrite dans `albertbot.toml` ni dans les journaux.
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Security::Credentials::{
    CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
};

fn target(provider: &str) -> HSTRING {
    HSTRING::from(format!("AlbertBot/{provider}"))
}

/// Clé du fournisseur : identifiant enregistré par l'app de paramétrage, sinon
/// variable d'environnement `env_name`.
pub fn api_key(provider: &str, env_name: &str) -> Option<String> {
    stored(provider).or_else(|| {
        if env_name.is_empty() {
            return None;
        }
        std::env::var(env_name).ok().filter(|k| !k.is_empty())
    })
}

pub fn stored(provider: &str) -> Option<String> {
    unsafe {
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        CredReadW(&target(provider), CRED_TYPE_GENERIC, None, &mut cred).ok()?;
        let c = &*cred;
        let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
        let key = String::from_utf8_lossy(bytes).to_string();
        CredFree(cred as *const _);
        (!key.is_empty()).then_some(key)
    }
}

/// Enregistre la clé ; une clé vide efface l'identifiant.
pub fn store(provider: &str, key: &str) -> anyhow::Result<()> {
    let name = target(provider);
    unsafe {
        if key.is_empty() {
            let _ = CredDeleteW(&name, CRED_TYPE_GENERIC, None);
            return Ok(());
        }
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(name.as_ptr() as *mut u16),
            CredentialBlobSize: key.len() as u32,
            CredentialBlob: key.as_ptr() as *mut u8,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        CredWriteW(&cred, 0)?;
    }
    Ok(())
}
