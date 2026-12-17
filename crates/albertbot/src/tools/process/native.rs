//! Lancements détachés : un Job Object Windows nommé par lancement, jamais kill-on-close,
//! pour que les processus survivent à AlbertBot. Aucun PID n’est conservé ni réutilisé.
use anyhow::{bail, ensure, Context, Result};
use base64::Engine;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use windows::core::{HRESULT, HSTRING, PWSTR};
use super::Facts;
use windows::Win32::Foundation::{
    CloseHandle, DuplicateHandle, GetLastError, SetLastError, DUPLICATE_HANDLE_OPTIONS, ERROR_ALREADY_EXISTS,
    ERROR_FILE_NOT_FOUND, FILETIME, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Security::{
    EqualSid, GetTokenInformation, TokenElevation, TokenSessionId, TokenUser, TOKEN_INFORMATION_CLASS, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::System::Com::CoCreateGuid;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation, OpenJobObjectW,
    QueryInformationJobObject, TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
};
use windows::Win32::System::SystemInformation::{GetSystemDirectoryW, GetSystemWindowsDirectoryW};
use windows::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, GetCurrentProcessId, GetProcessId, GetProcessInformation, GetProcessTimes,
    OpenProcess, OpenProcessToken, ProcessProtectionLevelInfo, QueryFullProcessImageNameW, ResumeThread,
    TerminateProcess, WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_INFORMATION,
    PROCESS_NAME_WIN32, PROCESS_PROTECTION_LEVEL_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, PROTECTION_LEVEL_NONE, STARTUPINFOW,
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

/// Données de jeton alignées ; `None` si illisible (le processus est alors exclu).
fn token_info(token: &Owned, class: TOKEN_INFORMATION_CLASS) -> Option<Vec<u64>> {
    let mut len = 0u32;
    unsafe { let _ = GetTokenInformation(token.0, class, None, 0, &mut len); }
    let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
    unsafe { GetTokenInformation(token.0, class, Some(buf.as_mut_ptr().cast()), len, &mut len) }.ok()?;
    Some(buf)
}

fn token(process: HANDLE) -> Option<Owned> {
    let mut raw = HANDLE::default();
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut raw) }.ok().map(|_| Owned(raw))
}

fn first_u32(buf: &[u64]) -> u32 { buf[0] as u32 }

/// Identité d’AlbertBot, relue à chaque appel : utilisateur, session, exécutable, dossier Windows.
struct Me { user: Vec<u64>, session: u32, exe: String, windows: String }

fn me() -> Result<Me> {
    let token = token(unsafe { GetCurrentProcess() }).context("OpenProcessToken")?;
    let mut buf = [0u16; 260];
    let n = unsafe { GetSystemWindowsDirectoryW(Some(&mut buf)) } as usize;
    ensure!(n > 0 && n < buf.len(), "GetSystemWindowsDirectoryW");
    Ok(Me {
        user: token_info(&token, TokenUser).context("TokenUser")?,
        session: first_u32(&token_info(&token, TokenSessionId).context("TokenSessionId")?),
        exe: image(unsafe { GetCurrentProcess() }).context("QueryFullProcessImageNameW")?.to_lowercase(),
        windows: format!("{}\\", String::from_utf16(&buf[..n])?.trim_end_matches('\\').to_lowercase()),
    })
}

fn image(process: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len) }.ok()?;
    String::from_utf16(&buf[..len as usize]).ok()
}

/// Faits lus sur le handle lui-même ; tout doute exclut le processus.
fn facts(process: &Owned, me: &Me) -> Result<Facts> {
    let pid = unsafe { GetProcessId(process.0) };
    let mut times = [FILETIME::default(); 4];
    let [c, e, k, u] = &mut times;
    unsafe { GetProcessTimes(process.0, c, e, k, u) }.context("GetProcessTimes")?;
    let created = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
    let path = image(process.0).unwrap_or_default().to_lowercase();
    let mut level = PROCESS_PROTECTION_LEVEL_INFORMATION::default();
    let protected = unsafe { GetProcessInformation(process.0, ProcessProtectionLevelInfo, (&raw mut level).cast(),
        size_of::<PROCESS_PROTECTION_LEVEL_INFORMATION>() as u32) }.is_err() || level.ProtectionLevel != PROTECTION_LEVEL_NONE;
    let token = token(process.0);
    let ours = token.as_ref().is_some_and(|t| {
        let user = token_info(t, TokenUser);
        let session = token_info(t, TokenSessionId);
        match (user, session) {
            (Some(user), Some(session)) => first_u32(&session) == me.session && unsafe {
                let sid = |b: &[u64]| (*(b.as_ptr() as *const TOKEN_USER)).User.Sid;
                EqualSid(sid(&user), sid(&me.user)).is_ok()
            },
            _ => false,
        }
    });
    let elevated = token.as_ref().and_then(|t| token_info(t, TokenElevation)).is_none_or(|b| first_u32(&b) != 0);
    Ok(Facts {
        pid,
        created,
        name: path.rsplit('\\').next().unwrap_or_default().to_string(),
        ours,
        elevated,
        protected,
        system: path.is_empty() || path.starts_with(&me.windows) || path.contains("\\windows defender\\"),
        albert: pid == unsafe { GetCurrentProcessId() } || path == me.exe,
    })
}

fn alive(process: &Owned) -> bool { (unsafe { WaitForSingleObject(process.0, 0) }) == WAIT_TIMEOUT }

/// Processus encore vivants dont le handle de requête limitée s’ouvre sans privilège.
pub(super) fn processes() -> Result<Vec<Facts>> {
    let me = me()?;
    let mut pids = vec![0u32; 1024];
    loop {
        let mut used = 0u32;
        let bytes = (pids.len() * 4) as u32;
        unsafe { EnumProcesses(pids.as_mut_ptr(), bytes, &mut used) }.context("EnumProcesses")?;
        if used < bytes || pids.len() >= 65536 {
            pids.truncate(used as usize / 4);
            break;
        }
        pids.resize(pids.len() * 2, 0);
    }
    Ok(pids.into_iter().filter(|&pid| pid > 4).filter_map(|pid| {
        let process = Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }.ok()?);
        alive(&process).then(|| facts(&process, &me).ok()).flatten()
    }).collect())
}

/// Arrête ce seul processus. `check` voit les faits relus sur le handle même qui termine :
/// un PID réutilisé entre la liste et l’arrêt a une autre date de création.
pub(super) fn stop_process(pid: u32, check: impl FnOnce(&Facts) -> Result<()>) -> Result<bool> {
    let gone = crate::i18n::tr("Processus terminé ou inaccessible. Aucun arrêt.", "Process ended or inaccessible. Nothing stopped.");
    let me = me()?;
    let process = Owned(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, false, pid) }.context(gone)?);
    ensure!(alive(&process), gone);
    check(&facts(&process, &me)?)?;
    unsafe { TerminateProcess(process.0, 1) }.context("TerminateProcess")?;
    Ok(unsafe { WaitForSingleObject(process.0, 1000) } == WAIT_OBJECT_0)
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
