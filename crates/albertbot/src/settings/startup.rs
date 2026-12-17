//! Inscription volontaire pour le compte courant. Ne jamais écraser une autre installation.
use std::io::{self, ErrorKind};
use winreg::{RegKey, enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE}};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const NAME: &str = "AlbertBot";

fn command(path: &std::path::Path) -> io::Result<String> {
    let path = path.to_str().ok_or(ErrorKind::InvalidInput)?;
    let cmd = format!("\"{path}\"");
    if path.contains('"') || cmd.encode_utf16().count() > 260 { return Err(ErrorKind::InvalidInput.into()); }
    Ok(cmd)
}

fn registered(value: io::Result<String>, cmd: &str) -> io::Result<bool> {
    match value {
        Ok(v) if v == cmd => Ok(true),
        Ok(_) => Err(ErrorKind::AlreadyExists.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

#[derive(Default)]
pub(super) struct Startup {
    saved: Option<bool>,
    pub enabled: bool,
}

impl Startup {
    pub fn load() -> Self {
        let saved = Self::read().ok();
        Self { saved, enabled: saved.unwrap_or(false) }
    }

    fn read() -> io::Result<bool> {
        let cmd = command(&std::env::current_exe()?)?;
        let value = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN, KEY_QUERY_VALUE)
            .and_then(|key| key.get_value(NAME));
        registered(value, &cmd)
    }

    pub fn unavailable(&self) -> bool { self.saved.is_none() }
    pub fn dirty(&self) -> bool { self.saved.is_some_and(|v| v != self.enabled) }

    pub fn apply(&mut self) -> io::Result<()> {
        if !self.dirty() { return Ok(()); }
        let cmd = command(&std::env::current_exe()?)?;
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let key = if self.enabled {
            root.create_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE)?.0
        } else {
            root.open_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE)?
        };
        if registered(key.get_value(NAME), &cmd)? != self.enabled {
            if self.enabled { key.set_value(NAME, &cmd)?; } else { key.delete_value(NAME)?; }
        }
        self.saved = Some(self.enabled);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_command_and_foreign_entries() {
        let cmd = command(std::path::Path::new(r"C:\Mes applis\Été\albertbot.exe")).unwrap();
        assert_eq!(cmd, r#""C:\Mes applis\Été\albertbot.exe""#);
        assert!(registered(Ok(cmd.clone()), &cmd).unwrap());
        assert!(!registered(Err(ErrorKind::NotFound.into()), &cmd).unwrap());
        assert!(registered(Ok(format!("{cmd} --other")), &cmd).is_err());
        assert!(registered(Err(ErrorKind::PermissionDenied.into()), &cmd).is_err());
    }

    #[test]
    fn only_explicit_changes_need_writes() {
        for saved in [None, Some(false), Some(true)] {
            let mut s = Startup { saved, enabled: saved.unwrap_or(false) };
            assert!(!s.dirty());
            s.enabled = !s.enabled;
            assert_eq!(s.dirty(), saved.is_some());
        }
    }
}
