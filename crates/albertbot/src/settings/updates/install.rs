//! Préparation hors interface. L'assistant n'est fermé qu'après validation du ZIP.
use super::{download::Asset, Failure};
use std::{path::PathBuf, process::Stdio, sync::{atomic::AtomicU64, Arc}, time::Duration};
use tokio::{io::AsyncReadExt, process::{Child, Command}};

pub(super) const FAILED: Failure = (
    "Installation impossible. Vérifiez le ZIP, PowerShell et les droits du dossier, ou installez manuellement.",
    "Cannot install. Check the ZIP, PowerShell and folder permissions, or install manually.",
);

pub(super) struct Ready(Child);

impl Ready {
    // Sans ce signal (fenêtre fermée, mission démarrée…), le script abandonne.
    pub(super) fn commit(mut self) -> Result<(), Failure> {
        use std::io::Write;
        let input = self.0.stdin.take().ok_or(FAILED)?;
        let handle = input.into_owned_handle().map_err(|_| FAILED)?;
        std::fs::File::from(handle).write_all(b"Y\n").map_err(|_| FAILED)
    }
}

const SCRIPT: &str = concat!(
    "try {\n", include_str!("prepare.ps1"), "\n} catch { [Console]::Out.Write('LOCAL'); exit 1 }\n",
    "try { & {\n", include_str!("extract.ps1"), "\n} } catch { [Console]::Out.Write('UNZIP'); exit 1 }\n",
    include_str!("apply.ps1"),
);

/// `received` suit le téléchargement (octets reçus) pour l'interface.
pub(super) async fn prepare(asset: Asset, received: Arc<AtomicU64>) -> Result<Ready, Failure> {
    let exe = std::env::current_exe().map_err(|_| FAILED)?;
    if !exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case("albertbot.exe")) {
        return Err(("Le programme doit se nommer albertbot.exe.", "The program must be named albertbot.exe."));
    }
    let root = exe.parent().ok_or(FAILED)?;
    // Le ZIP fournit les voix, même si le dossier local manque.
    match tokio::fs::symlink_metadata(root.join("espeak-ng-data")).await {
        Ok(m) if m.is_dir() && std::os::windows::fs::MetadataExt::file_attributes(&m) & 0x400 == 0 => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(("espeak-ng-data doit être un dossier accessible, sans lien ni jonction.",
            "espeak-ng-data must be an accessible directory, not a link or junction.")),
    }
    let zip = asset.download(&received).await?;
    let stage = root.join(format!(".albert-update-{}", std::process::id()));
    tokio::fs::create_dir(&stage).await.map_err(|_| ("Création du dossier temporaire impossible. Vérifiez les droits d’écriture.",
        "Cannot create the staging folder. Check write permissions."))?;
    let result = async {
        tokio::fs::write(stage.join("download.zip"), zip).await.map_err(|_| ("Écriture du ZIP impossible. Vérifiez l’espace disque.",
            "Cannot write the ZIP. Check free disk space."))?;
        let powershell = PathBuf::from(std::env::var_os("SystemRoot").ok_or(FAILED)?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut child = Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("AB_UPDATE_DIR", &stage).env("AB_UPDATE_SHA", asset.digest())
            .env("AB_UPDATE_PID", std::process::id().to_string())
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
            .creation_flags(0x08000000).spawn().map_err(|_| ("Windows PowerShell ne démarre pas.", "Windows PowerShell could not start."))?;
        let mut signal = [0; 5];
        let read = child.stdout.as_mut().ok_or(FAILED)?.read_exact(&mut signal);
        if !matches!(tokio::time::timeout(Duration::from_secs(120), read).await, Ok(Ok(_))) || &signal != b"READY" {
            let _ = child.kill().await;
            return Err(match &signal {
                b"LOCAL" => ("Impossible de valider le dossier d’installation ou ses accès.",
                    "Cannot validate the installation folder or its permissions."),
                b"UNZIP" => ("Vérification ou extraction du ZIP impossible. Vérifiez l’espace disque et l’archive.",
                    "ZIP verification or extraction failed. Check free space and the archive."),
                _ => ("PowerShell n’a pas confirmé la préparation dans le délai prévu.",
                    "PowerShell did not confirm preparation in time."),
            });
        }
        Ok(Ready(child))
    }.await;
    if result.is_err() { let _ = tokio::fs::remove_dir_all(stage).await; }
    result
}
