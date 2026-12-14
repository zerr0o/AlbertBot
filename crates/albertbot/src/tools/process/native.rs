//! Lancements détachés : un Job Object Windows nommé par lancement, jamais kill-on-close,
//! pour que les processus survivent à AlbertBot. Aucun PID n’est conservé ni réutilisé.
use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use windows::core::{HRESULT, HSTRING, PWSTR};
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, GetLastError, SetLastError, DUPLICATE_HANDLE_OPTIONS, ERROR_ALREADY_EXISTS,
    ERROR_FILE_NOT_FOUND, HANDLE, WIN32_ERROR,
};
use windows::Win32::System::Com::CoCreateGuid;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation, OpenJobObjectW,
    QueryInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, ResumeThread, TerminateProcess, CREATE_NO_WINDOW, CREATE_SUSPENDED,
    PROCESS_INFORMATION, STARTUPINFOW,
};

const PREFIX: &str = r"Local\AlbertBot.Process.";
// Droits de winnt.h, sans la feature Win32_System_SystemServices.
const JOB_OBJECT_QUERY: u32 = 0x4;
const JOB_OBJECT_TERMINATE: u32 = 0x8;

/// Handle fermé sur tous les chemins.
struct Owned(HANDLE);
// Un handle noyau est utilisable depuis n’importe quel thread.
unsafe impl Send for Owned {}
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe { let _ = CloseHandle(self.0); }
        }
    }
}

/// Tue le processus encore suspendu si le lancement échoue : aucun code utilisateur n’a tourné.
struct KillSuspended<'a>(&'a Owned);
impl Drop for KillSuspended<'_> {
    fn drop(&mut self) {
        unsafe { let _ = TerminateProcess((self.0).0, 1); }
    }
}

/// Le nom d’un job disparaît avec son dernier handle, même si ses processus tournent encore.
/// AlbertBot garde donc le sien jusqu’à l’arrêt ou la fin du job.
static KEEP: Mutex<Vec<(String, Owned)>> = Mutex::new(Vec::new());

fn release(key: &str) {
    KEEP.lock().unwrap_or_else(PoisonError::into_inner).retain(|(k, _)| k != key);
}

/// Clé = GUID en 32 chiffres hexadécimaux majuscules ; le préfixe est toujours recréé ici.
pub(super) fn valid(key: &str) -> bool {
    key.len() == 32 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
}

fn job_name(key: &str) -> Result<HSTRING> {
    ensure!(valid(key), crate::i18n::tr("INVALID : identifiant de processus", "INVALID: process identifier"));
    Ok(HSTRING::from(format!("{PREFIX}{key}")))
}

/// Commande transmise en `-EncodedCommand` (UTF-16LE, base64) : aucun guillemet à échapper.
fn command_line(exe: &str, command: &str) -> String {
    let utf16: Vec<u8> = command.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let encoded = base64::engine::general_purpose::STANDARD.encode(utf16);
    format!("\"{exe}\" -NoLogo -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

/// Binaire système authentique, jamais cherché dans le PATH ni le dossier courant.
fn powershell() -> Result<String> {
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    ensure!(n > 0 && n < buf.len(), "GetSystemDirectoryW");
    Ok(format!(r"{}\WindowsPowerShell\v1.0\powershell.exe", String::from_utf16(&buf[..n])?))
}

pub(super) fn launch(command: &str, cwd: &Path, register: impl FnOnce(&str) -> Result<()>) -> Result<()> {
    let key = format!("{:032X}", unsafe { CoCreateGuid() }.context("CoCreateGuid")?.to_u128());
    let name = job_name(&key)?;
    let job = unsafe {
        SetLastError(WIN32_ERROR(0));
        let job = Owned(CreateJobObjectW(None, &name).context("CreateJobObjectW")?);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            bail!(crate::i18n::tr("Identifiant de processus déjà utilisé.", "Process identifier already in use."));
        }
        job
    };
    let exe = powershell()?;
    let mut line: Vec<u16> = command_line(&exe, command).encode_utf16().chain([0]).collect();
    let startup = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
    let mut info = PROCESS_INFORMATION::default();
    // Console masquée, pas de pipe, aucun handle hérité ; les fenêtres lancées restent visibles.
    unsafe {
        CreateProcessW(
            &HSTRING::from(exe.as_str()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED | CREATE_NO_WINDOW,
            None,
            &HSTRING::from(crate::tools::files::show(cwd)),
            &startup,
            &mut info,
        )
    }
    .context("CreateProcessW powershell.exe")?;
    let (process, thread) = (Owned(info.hProcess), Owned(info.hThread));
    let guard = KillSuspended(&process);
    unsafe {
        AssignProcessToJobObject(job.0, process.0).context("AssignProcessToJobObject")?;
        // Copie héritable en lecture seule : garde le nom tant que PowerShell (ou un héritier) vit,
        // y compris après un redémarrage d’AlbertBot.
        let mut copy = HANDLE::default();
        DuplicateHandle(GetCurrentProcess(), job.0, process.0, &mut copy, JOB_OBJECT_QUERY, true, DUPLICATE_HANDLE_OPTIONS(0))
            .context("DuplicateHandle")?;
    }
    register(&key)?;
    ensure!(unsafe { ResumeThread(thread.0) } != u32::MAX, "ResumeThread");
    std::mem::forget(guard);
    KEEP.lock().unwrap_or_else(PoisonError::into_inner).push((key, job));
    Ok(())
}

/// `None` seulement si le nom n’existe pas ; toute autre erreur remonte.
fn open(key: &str, access: u32) -> Result<Option<Owned>> {
    let name = job_name(key)?;
    match unsafe { OpenJobObjectW(access, false, &name) } {
        Ok(job) => Ok(Some(Owned(job))),
        Err(e) if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => Ok(None),
        Err(e) => Err(e).context("OpenJobObjectW"),
    }
}

fn running(job: &Owned) -> Result<bool> {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    unsafe {
        QueryInformationJobObject(
            Some(job.0),
            JobObjectBasicAccountingInformation,
            (&raw mut info).cast(),
            size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
            None,
        )
    }
    .context("QueryInformationJobObject")?;
    Ok(info.ActiveProcesses > 0)
}

pub(super) fn active(key: &str) -> Result<Option<bool>> {
    let Some(job) = open(key, JOB_OBJECT_QUERY)? else { return Ok(None) };
    let on = running(&job)?;
    if !on {
        release(key);
    } else {
        // Un groupe retrouvé après réouverture doit rester interrogeable après la fin du lanceur.
        let mut held = KEEP.lock().unwrap_or_else(PoisonError::into_inner);
        if !held.iter().any(|(k, _)| k == key) { held.push((key.into(), job)); }
    }
    Ok(Some(on))
}

/// Termine le job exact s’il est encore actif ; jamais de repli par PID ou nom de processus.
pub(super) fn stop(key: &str) -> Result<()> {
    let ended = crate::i18n::tr("Groupe déjà terminé.", "Group already ended.");
    let job = open(key, JOB_OBJECT_QUERY | JOB_OBJECT_TERMINATE)?.context(ended)?;
    ensure!(running(&job)?, ended);
    // Garder le handle jusqu’au contrôle qui constate effectivement zéro processus.
    unsafe { TerminateJobObject(job.0, 1) }.context("TerminateJobObject")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_bare_uppercase_guids() {
        assert!(valid("0123456789ABCDEF0123456789ABCDEF"));
        for bad in [
            "",
            "0123456789ABCDEF0123456789ABCDE",
            "0123456789ABCDEF0123456789ABCDEF0",
            "0123456789abcdef0123456789abcdef",
            "{0123456789ABCDEF0123456789ABCD}",
            "01234567-89AB-CDEF-0123-456789AB",
            r"..\..\..\BaseNamedObjects\XXXXXX",
            "0123456789ABCDEF0123456789ABCDÉ",
        ] {
            assert!(!valid(bad), "{bad}");
            assert!(job_name(bad).is_err());
        }
        assert_eq!(
            job_name("0123456789ABCDEF0123456789ABCDEF").unwrap().to_string(),
            r"Local\AlbertBot.Process.0123456789ABCDEF0123456789ABCDEF"
        );
    }

    #[test]
    fn command_is_encoded_not_spliced() {
        let command = "Start-Process notepad; \"quoted\" 'été'";
        let line = command_line(r"C:\Windows\system32\WindowsPowerShell\v1.0\powershell.exe", command);
        assert!(line.starts_with(r#""C:\Windows\system32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -EncodedCommand "#));
        assert!(!line.contains("notepad"));
        let bytes = base64::engine::general_purpose::STANDARD.decode(line.rsplit(' ').next().unwrap()).unwrap();
        let utf16: Vec<u16> = bytes.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        assert_eq!(String::from_utf16(&utf16).unwrap(), command);
    }
}
