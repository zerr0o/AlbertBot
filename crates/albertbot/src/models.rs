//! Modèles à télécharger : transcription et voix. Rien n'est embarqué dans
//! l'exécutable ; l'installation les prend sur Hugging Face et les range dans
//! `models/`, à côté d'AlbertBot. Chaque fichier est contrôlé par sa taille et sa
//! somme SHA-256 au téléchargement ; l'affichage ne lit que la taille. Un téléchargement interrompu
//! reprend où il s'était arrêté.
use crate::i18n::tr;
use anyhow::{bail, Context, Result};
use futures::StreamExt;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct File {
    pub url: &'static str,
    /// Chemin dans `models/`.
    pub path: &'static str,
    pub size: u64,
    /// Empreinte du fichier complet à la révision indiquée dans l’URL.
    pub sha256: &'static str,
}

pub struct Pack {
    pub id: &'static str,
    pub name: &'static str,
    pub name_en: &'static str,
    pub about: &'static str,
    pub about_en: &'static str,
    /// Proposé par défaut : sans transcription, AlbertBot ne peut pas écouter.
    pub required: bool,
    /// Lot de transcription (et non de voix).
    pub transcription: bool,
    pub files: &'static [File],
}

impl Pack {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Missing,
    /// Octets reçus sur le total du lot.
    Downloading(u64, u64),
    Installed,
    Failed(String),
}

fn dir() -> PathBuf {
    crate::config::root().join("models")
}

fn file_ok(f: &File) -> bool {
    std::fs::metadata(dir().join(f.path)).is_ok_and(|m| m.is_file() && m.len() == f.size)
}

pub fn pack(id: &str) -> Option<&'static Pack> {
    PACKS.iter().find(|p| p.id == id)
}

/// Une transcription est installée : Whisper, Parakeet compressé, ou
/// l'ancienne version complète des premières installations.
pub fn transcription_installed() -> bool {
    PACKS.iter().any(|p| p.transcription && installed(p.id))
}

/// Valeur de `audio.transcription` qui choisit le moteur tout seul.
pub const AUTO: &str = "auto";

/// Le choix manuel est conservé. En automatique, tester la compatibilité effective.
pub fn auto_order(cuda: bool) -> [&'static str; 6] {
    if cuda {
        ["whisper-large-v3", "whisper-large-v3-q5", "whisper-large-v3-turbo-q5", "whisper-medium", "parakeet-int8", "parakeet"]
    } else {
        ["parakeet-int8", "parakeet", "whisper-large-v3", "whisper-large-v3-q5", "whisper-large-v3-turbo-q5", "whisper-medium"]
    }
}

/// Cible demandée au moteur. La présence d'un GPU ou de CUDA ne prouve pas son utilisation.
pub fn hardware(id: &str) -> &'static str {
    match id {
        AUTO => "",
        id if id.starts_with("whisper-") && crate::cuda::available() => tr("GPU CUDA demandé", "CUDA GPU requested"),
        _ => "CPU",
    }
}

/// Choix proposés pour `audio.transcription` : valeur, libellé (fr, en), matériel (fr, en).
/// Toutes les valeurs sauf `auto` sont des identifiants de lot.
pub fn transcriptions() -> [(&'static str, (&'static str, &'static str), (&'static str, &'static str)); 7] {
    let cuda = crate::cuda::available();
    [
        (AUTO, ("Automatique", "Automatic"), if cuda {
            ("Priorité à Whisper sur GPU CUDA, puis à Parakeet sur CPU.", "Prefer Whisper on a CUDA GPU, then Parakeet on CPU.")
        } else {
            ("Priorité à Parakeet INT8, puis à Parakeet complet. Sans Parakeet, Whisper fonctionne sur CPU.",
             "Prefer Parakeet INT8, then full Parakeet. Without Parakeet, Whisper runs on CPU.")
        }),
        ("whisper-large-v3", ("Whisper Large-v3", "Whisper Large-v3"), if cuda {
            ("Carte graphique NVIDIA (CUDA) : environ 4 Go de mémoire vidéo (VRAM).", "NVIDIA GPU (CUDA): about 4 GB of video memory (VRAM).")
        } else {
            ("CPU : beaucoup plus lent que Parakeet.", "CPU: much slower than Parakeet.")
        }),
        ("whisper-large-v3-q5", ("Whisper Large-v3 Q5", "Whisper Large-v3 Q5"), if cuda {
            (
                "Carte graphique NVIDIA (CUDA) : Large-v3 quantifié en 5 bits, 1,08 Go à télécharger, moins de VRAM que la version complète.",
                "NVIDIA GPU (CUDA): Large-v3 quantized to 5 bits, 1.08 GB download, less VRAM than the full version.",
            )
        } else {
            ("CPU : Large-v3 quantifié en 5 bits, plus lent que Parakeet.", "CPU: Large-v3 quantized to 5 bits, slower than Parakeet.")
        }),
        ("whisper-large-v3-turbo-q5", ("Whisper Large-v3 Turbo Q5", "Whisper Large-v3 Turbo Q5"), if cuda {
            (
                "Carte graphique NVIDIA (CUDA) : Large-v3 Turbo quantifié en 5 bits, 574 Mo à télécharger, le plus rapide des Large-v3.",
                "NVIDIA GPU (CUDA): Large-v3 Turbo quantized to 5 bits, 574 MB download, the fastest Large-v3.",
            )
        } else {
            ("CPU : Large-v3 Turbo quantifié en 5 bits, plus lent que Parakeet.", "CPU: Large-v3 Turbo quantized to 5 bits, slower than Parakeet.")
        }),
        ("whisper-medium", ("Whisper Medium", "Whisper Medium"), if cuda {
            ("Carte graphique NVIDIA (CUDA) : plus léger que large-v3, 1,53 Go à télécharger.", "NVIDIA GPU (CUDA): lighter than large-v3, 1.53 GB download.")
        } else {
            ("CPU : plus lent que Parakeet.", "CPU: slower than Parakeet.")
        }),
        ("parakeet-int8", ("Parakeet INT8 · compressé", "Parakeet INT8 · compressed"), (
            "Processeur (CPU) : environ 700 Mo de mémoire, 0 VRAM. Rapide.",
            "Processor (CPU): about 700 MB of memory, no VRAM. Fast.",
        )),
        ("parakeet", ("Parakeet · complet", "Parakeet · full"), ("Processeur (CPU) : environ 2,4 Go de mémoire, 0 VRAM.", "Processor (CPU): about 2.4 GB of memory, no VRAM.")),
    ]
}

/// Lot de transcription à charger pour le réglage `choice`, selon `installed`.
/// `auto`, vide ou valeur inconnue : premier lot installé de `auto_order`.
/// Lot nommé mais absent : erreur, sans repli silencieux sur un autre moteur.
pub fn resolve_transcription(choice: &str, installed: impl Fn(&str) -> bool) -> Result<&'static Pack> {
    let choice = choice.trim();
    let named = pack(choice).is_some_and(|p| p.transcription);
    if named {
        let p = pack(choice).context(tr("lot de transcription inconnu", "unknown transcription pack"))?;
        if !installed(p.id) {
            bail!(crate::tr_fmt!(
                "transcription « {} » non installée : installez-la dans les réglages, page Installation, ou choisissez Automatique",
                "transcription \"{}\" is not installed: install it in Settings, Installation page, or choose Automatic",
                tr(p.name, p.name_en)
            ));
        }
        return Ok(p);
    }
    match auto_order(crate::cuda::available()).iter().find(|id| installed(id)) {
        Some(id) => Ok(pack(id).expect("lot du catalogue")),
        None => bail!(tr(
            "modèle de transcription absent : installez-le dans les réglages, page Installation",
            "transcription model missing: install it in Settings, Installation page"
        )),
    }
}

/// La vérification explicite d'un lot déjà en mémoire ne doit pas déloger
/// celui-ci. Ne jamais admettre un nouveau lot partiel ou en échec.
fn available(state: &State, resident: bool) -> bool {
    matches!(state, State::Installed) || (resident && matches!(state, State::Downloading(..)))
}

pub fn transcription_pack(choice: &str) -> Result<&'static Pack> {
    let loaded = crate::stt::loaded();
    resolve_transcription(choice, |id| available(&state(id), Some(id) == loaded))
}

/// Dossier d'un lot : `models/<id>`.
pub fn pack_dir(id: &str) -> PathBuf {
    dir().join(id)
}

/// Chemin local d'un fichier de lot.
pub fn local_path(f: &File) -> PathBuf {
    dir().join(f.path)
}

/// Après un contrôle négatif, la taille seule ne suffit plus : une nouvelle
/// vérification ou réparation explicite est nécessaire.
pub fn installed(id: &str) -> bool {
    matches!(state(id), State::Installed)
}

static PROGRESS: Mutex<Option<HashMap<&'static str, State>>> = Mutex::new(None);

fn set(id: &'static str, state: State) {
    PROGRESS.lock().expect("modèles").get_or_insert_with(HashMap::new).insert(id, state);
}

pub fn state(id: &str) -> State {
    let progress = PROGRESS.lock().expect("modèles").as_ref().and_then(|m| m.get(id)).cloned();
    match progress {
        Some(State::Downloading(done, total)) => State::Downloading(done, total),
        Some(State::Failed(e)) => State::Failed(e),
        _ if pack(id).is_some_and(|p| p.files.iter().all(file_ok)) => State::Installed,
        _ => State::Missing,
    }
}

/// Lance le téléchargement d'un lot en arrière-plan ; `state` donne l'avancement.
/// La fin du transfert ne coupe pas la conversation et ne réapplique pas d’anciens réglages.
pub fn download(id: &str) {
    let Some(pack) = pack(id) else { return };
    let mut progress = PROGRESS.lock().expect("modèles");
    let states = progress.get_or_insert_with(HashMap::new);
    if matches!(states.get(pack.id), Some(State::Downloading(..))) { return; }
    states.insert(pack.id, State::Downloading(0, pack.size()));
    drop(progress);
    crate::runtime().spawn(async move {
        match fetch(pack).await {
            Ok(()) => {
                set(pack.id, State::Installed);
                crate::note!("[modèles] {} installé", pack.id);
            }
            Err(e) => {
                crate::note!("[modèles] {} : {e:#}", pack.id);
                set(pack.id, State::Failed(format!("{e:#}")));
            }
        }
        crate::orchestrator::models_changed();
    });
}

/// 200 : le serveur a ignoré Range. 206 : n'ajouter les octets au partiel
/// que si le serveur confirme précisément l'intervalle demandé.
fn resume_offset(status: reqwest::StatusCode, range: Option<&str>, have: u64, size: u64) -> Result<u64> {
    if status == reqwest::StatusCode::OK { return Ok(0); }
    if status == reqwest::StatusCode::PARTIAL_CONTENT && have < size {
        let expected = format!("bytes {have}-{}/{size}", size - 1);
        if range == Some(expected.as_str()) { return Ok(have); }
    }
    bail!(tr("Reprise incohérente. Réessayez le téléchargement.", "Invalid download range. Retry the download."))
}

async fn fetch(pack: &'static Pack) -> Result<()> {
    // Sans délai de lecture, une connexion figée laisserait le lot « en cours » pour toujours.
    let http = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()?;
    let total = pack.size();
    let mut done: u64 = 0;
    for f in pack.files {
        let target = local_path(f);
        // Fichier déjà là : contrôlé ici, en arrière-plan, jamais à l'affichage.
        // Altéré, il est conservé puis remplacé par la copie vérifiée.
        if file_ok(f) && check(target.clone(), f).await.is_ok() {
            done += f.size;
            set(pack.id, State::Downloading(done, total));
            continue;
        }
        std::fs::create_dir_all(target.parent().context(tr("chemin sans dossier", "path has no parent directory"))?)?;
        let mut part = target.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&part)?;
        // Début plus long que le fichier attendu : inutilisable, on repart de zéro.
        if have > f.size {
            out.set_len(0)?;
            have = 0;
        }
        let mut received = have;
        if have < f.size {
            let resp = http.get(f.url).header("Range", format!("bytes={have}-")).send().await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| e.without_url()).context(tr(
                    "Téléchargement impossible. Vérifiez la connexion puis réessayez.",
                    "Download failed. Check your connection and retry."
                ))?;
            let range = resp.headers().get(reqwest::header::CONTENT_RANGE).and_then(|v| v.to_str().ok());
            received = resume_offset(resp.status(), range, have, f.size)?;
            if received != have { out.set_len(0)?; }
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|e| e.without_url()).context(tr(
                    "téléchargement interrompu : relancez-le pour reprendre",
                    "download interrupted: start it again to resume",
                ))?;
                received += chunk.len() as u64;
                if received > f.size {
                    drop(out);
                    let _ = std::fs::remove_file(&part);
                    bail!(crate::tr_fmt!("{} : plus de {} octets reçus, relancez le téléchargement",
                        "{}: more than {} bytes received, download it again", f.path, f.size));
                }
                out.write_all(&chunk)?;
                set(pack.id, State::Downloading(done + received, total));
            }
        }
        drop(out);
        finish_part(part, &target, received, f).await?;
        done += f.size;
        set(pack.id, State::Downloading(done, total));
    }
    Ok(())
}

/// Reprise possible sur coupure. Seul un fichier complet et vérifié remplace l'ancien.
async fn finish_part(part: PathBuf, target: &std::path::Path, received: u64, f: &'static File) -> Result<()> {
    if received != f.size {
        bail!(crate::tr_fmt!("{} : {} octets reçus sur {}, relancez le téléchargement pour reprendre",
            "{}: received {} of {} bytes, start the download again to resume", f.path, received, f.size));
    }
    if let Err(e) = check(part.clone(), f).await {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::rename(&part, target)?;
    Ok(())
}

async fn check(path: PathBuf, f: &'static File) -> Result<()> {
    tokio::task::spawn_blocking(move || verify(&path, f)).await?
}

/// Contrôle complet : taille puis SHA-256. Lent sur les gros fichiers, donc
/// seulement au téléchargement ; l'affichage se contente de la taille (`file_ok`).
fn verify(path: &std::path::Path, f: &File) -> Result<()> {
    let len = std::fs::metadata(path)?.len();
    if len != f.size {
        bail!(crate::tr_fmt!("{} : {} octets au lieu de {}, relancez le téléchargement",
            "{}: {} bytes instead of {}, download it again", f.path, len, f.size));
    }
    if sha256(path)? != f.sha256 {
        bail!(crate::tr_fmt!("{} : fichier corrompu (somme de contrôle différente), relancez le téléchargement",
            "{}: checksum mismatch, download the file again", f.path));
    }
    Ok(())
}

fn sha256(path: &std::path::Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Catalogue. Tailles et sommes relevées sur Hugging Face ; les fichiers de
/// la machine de développement ont été contrôlés contre elles.
pub const PACKS: &[Pack] = &[
    Pack {
        id: "whisper-large-v3",
        name: "Transcription · Whisper Large-v3",
        name_en: "Transcription · Whisper Large-v3",
        about: "Modèle complet pour le français et l’anglais. Environ 4 Go de VRAM avec CUDA.",
        about_en: "Full model for French and English. About 4 GB of VRAM with CUDA.",
        required: false,
        transcription: true,
        files: &[
            // ggerganov/whisper.cpp, fichier LFS : taille et SHA-256 publiés par l'API Hugging Face.
            File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3.bin", path: "whisper-large-v3/ggml-large-v3.bin", size: 3095033483, sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2" },
        ],
    },
    Pack {
        id: "whisper-large-v3-q5",
        name: "Transcription · Whisper Large-v3 Q5",
        name_en: "Transcription · Whisper Large-v3 Q5",
        about: "Large-v3 quantifié en 5 bits : fichier trois fois plus léger.",
        about_en: "Large-v3 quantized to 5 bits: a file three times smaller.",
        required: false,
        transcription: true,
        files: &[
            // ggerganov/whisper.cpp, fichier LFS : taille et SHA-256 publiés par l'API Hugging Face.
            File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-q5_0.bin", path: "whisper-large-v3-q5/ggml-large-v3-q5_0.bin", size: 1081140203, sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1" },
        ],
    },
    Pack {
        id: "whisper-large-v3-turbo-q5",
        name: "Transcription · Whisper Large-v3 Turbo Q5",
        name_en: "Transcription · Whisper Large-v3 Turbo Q5",
        about: "Large-v3 Turbo quantifié en 5 bits : le plus léger et le plus rapide des Large-v3.",
        about_en: "Large-v3 Turbo quantized to 5 bits: the smallest and fastest Large-v3.",
        required: false,
        transcription: true,
        files: &[
            // ggerganov/whisper.cpp, fichier LFS : taille et SHA-256 publiés par l'API Hugging Face.
            File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin", path: "whisper-large-v3-turbo-q5/ggml-large-v3-turbo-q5_0.bin", size: 574041195, sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2" },
        ],
    },
    Pack {
        id: "whisper-medium",
        name: "Transcription · Whisper Medium",
        name_en: "Transcription · Whisper Medium",
        about: "Modèle multilingue pour la dictée et les commandes vocales.",
        about_en: "Multilingual model for dictation and voice commands.",
        required: false,
        transcription: true,
        files: &[File {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-medium.bin",
            path: "whisper-medium/ggml-medium.bin",
            size: 1533763059,
            sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
        }],
    },
    Pack {
        id: "parakeet-int8",
        name: "Transcription · Parakeet TDT v3 INT8",
        name_en: "Transcription · Parakeet TDT v3 INT8",
        about: "Transforme votre voix en texte, sur le processeur (CPU), sans mémoire vidéo. Version compressée : environ 700 Mo de mémoire.",
        about_en: "Turns your voice into text on the processor (CPU), with no video memory. Compressed version: about 700 MB of memory.",
        required: true,
        transcription: true,
        files: &[
            File { url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/37d4d29d83df16abf009c99a940e649ee9116828/encoder-model.int8.onnx", path: "parakeet-int8/encoder-model.int8.onnx", size: 652183999, sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09" },
            File { url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/37d4d29d83df16abf009c99a940e649ee9116828/decoder_joint-model.int8.onnx", path: "parakeet-int8/decoder_joint-model.int8.onnx", size: 18202004, sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70" },
            File { url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/37d4d29d83df16abf009c99a940e649ee9116828/vocab.txt", path: "parakeet-int8/vocab.txt", size: 93939, sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d" },
        ],
    },
    Pack {
        id: "parakeet",
        name: "Transcription · Parakeet complet",
        name_en: "Transcription · full Parakeet",
        about: "Même modèle en pleine précision : environ 2,4 Go de mémoire, sans gain de précision mesuré. Inutile si la version compressée est installée.",
        about_en: "Same model at full precision: about 2.4 GB of memory, with no measured accuracy gain. Not needed if the compressed version is installed.",
        required: false,
        transcription: true,
        files: &[
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/decoder_joint-model.onnx", path: "parakeet/decoder_joint-model.onnx", size: 72584074, sha256: "9ce45c12b84c88366e259d51701eb6061bb40a8f3caee486fb7c3fe52ac131ac" },
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/encoder-model.onnx", path: "parakeet/encoder-model.onnx", size: 3437572, sha256: "8f72233edd8175da74950bbcec59f4fe8405455f6e038cdb2e530c54ab0d46ed" },
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/encoder-model.onnx.data", path: "parakeet/encoder-model.onnx.data", size: 2476376064, sha256: "40c1f3a0455a376fe906eb6caab976231bf0420df1e4e70929b11fba1410ccbc" },
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/vocab.txt", path: "parakeet/vocab.txt", size: 93939, sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d" },
        ],
    },
    Pack {
        id: "piper-siwis",
        name: "Voix Piper · Siwis",
        name_en: "Piper voice · Siwis",
        about: "Très rapide et légère. Timbre synthétique.",
        about_en: "Very fast and light. Synthetic tone.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/787e2bde51f316fdd6727dbe37b765f37c766413/fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx", path: "piper/fr_FR-siwis-medium.onnx", size: 63221984, sha256: "b1d946fd68d0347155fa59bce0a018924abbef3c1561181db45ca463d83963ef" },
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/787e2bde51f316fdd6727dbe37b765f37c766413/fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx.json", path: "piper/fr_FR-siwis-medium.onnx.json", size: 6369, sha256: "3b3efdbcdcae930c40d8255527170ec5c87bf05e510b67f53d75fd028df40f43" },
        ],
    },
    Pack {
        id: "piper-upmc",
        name: "Voix Piper · UPMC",
        name_en: "Piper voice · UPMC",
        about: "Très rapide et légère. Timbre synthétique.",
        about_en: "Very fast and light. Synthetic tone.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/787e2bde51f316fdd6727dbe37b765f37c766413/fr/fr_FR/upmc/medium/fr_FR-upmc-medium.onnx", path: "piper/fr_FR-upmc-medium.onnx", size: 76753841, sha256: "5fb1f33170653efe62f5d209d7c89743c5402e24e6010cb0b66cd39ec836e315" },
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/787e2bde51f316fdd6727dbe37b765f37c766413/fr/fr_FR/upmc/medium/fr_FR-upmc-medium.onnx.json", path: "piper/fr_FR-upmc-medium.onnx.json", size: 6307, sha256: "ee6df9a4ee72b042c0f8dc666bf3045c8a0c126c71b7bc5e45d2c61bcbdf8954" },
        ],
    },
    Pack {
        id: "piper-tom",
        name: "Voix Piper · Tom",
        name_en: "Piper voice · Tom",
        about: "Très rapide et légère. Voix masculine, timbre synthétique.",
        about_en: "Very fast and light. Male voice, synthetic tone.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/787e2bde51f316fdd6727dbe37b765f37c766413/fr/fr_FR/tom/medium/fr_FR-tom-medium.onnx", path: "piper/fr_FR-tom-medium.onnx", size: 63511038, sha256: "bf65074ccdeeeeaa832e75edb1c0a513c01c9a972bdf085ff8a6e71ea234fd41" },
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/787e2bde51f316fdd6727dbe37b765f37c766413/fr/fr_FR/tom/medium/fr_FR-tom-medium.onnx.json", path: "piper/fr_FR-tom-medium.onnx.json", size: 4959, sha256: "2f7f885ad5a0aad802e3cc24e4f57239febdcb142b4876de5d238094674361cc" },
        ],
    },
    Pack {
        id: "kokoro",
        name: "Voix Kokoro · Siwis et Heart",
        name_en: "Kokoro voices · Siwis and Heart",
        about: "Deux voix sur le processeur : Siwis (français) et Heart (anglais).",
        about_en: "Two CPU voices: Siwis (French) and Heart (English).",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/onnx/model.onnx", path: "kokoro/model.onnx", size: 325532232, sha256: "8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb" },
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/voices/ff_siwis.bin", path: "kokoro/voices/ff_siwis.bin", size: 522240, sha256: "a35f5675ad08948e326ae75fd0ea16ba5d0042e4f76b5f3d1df77d0a48c54861" },
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/voices/af_heart.bin", path: "kokoro/voices/af_heart.bin", size: 522240, sha256: "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b" },
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231/tokenizer.json", path: "kokoro/tokenizer.json", size: 3497, sha256: "77a02c8e164413299b4b4c403b14f8e0e1c1b727db4d46a09d6327b861060a34" },
        ],
    },
    Pack {
        id: "supertonic",
        name: "Voix Supertonic 3",
        name_en: "Supertonic 3 voice",
        about: "Naturelle, dix voix (cinq féminines, cinq masculines), sur le processeur.",
        about_en: "Natural, ten voices (five female, five male), on the processor.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/onnx/duration_predictor.onnx", path: "supertonic/duration_predictor.onnx", size: 3700147, sha256: "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/onnx/text_encoder.onnx", path: "supertonic/text_encoder.onnx", size: 36416150, sha256: "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/onnx/tts.json", path: "supertonic/tts.json", size: 8253, sha256: "42078d3aef1cd43ab43021f3c54f47d2d75ceb4e75f627f118890128b06a0d09" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/onnx/unicode_indexer.json", path: "supertonic/unicode_indexer.json", size: 277676, sha256: "9bf7346e43883a81f8645c81224f786d43c5b57f3641f6e7671a7d6c493cb24f" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/onnx/vector_estimator.onnx", path: "supertonic/vector_estimator.onnx", size: 256534781, sha256: "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/onnx/vocoder.onnx", path: "supertonic/vocoder.onnx", size: 101424195, sha256: "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/F1.json", path: "supertonic/voice_styles/F1.json", size: 292046, sha256: "bbdec6ee00231c2c742ad05483df5334cab3b52fda3ba38e6a07059c4563dbc2" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/F2.json", path: "supertonic/voice_styles/F2.json", size: 292423, sha256: "7c722c6a72707b1a77f035d67f0d1351ba187738e06f7683e8c72b1df3477fc6" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/F3.json", path: "supertonic/voice_styles/F3.json", size: 290794, sha256: "12f6ef2573baa2defa1128069cb59f203e3ab67c92af77b42df8a0e3a2f7c6ab" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/F4.json", path: "supertonic/voice_styles/F4.json", size: 291808, sha256: "c2fa764c1225a76dfc3e2c73e8aa4f70d9ee48793860eb34c295fff01c2e032b" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/F5.json", path: "supertonic/voice_styles/F5.json", size: 291479, sha256: "45966e73316415626cf41a7d1c6f3b4c70dbc1ba2bee5c1978ef0ce33244fc8d" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/M1.json", path: "supertonic/voice_styles/M1.json", size: 291748, sha256: "e35604687f5d23694b8e91593a93eec0e4eca6c0b02bb8ed69139ab2ea6b0a5b" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/M2.json", path: "supertonic/voice_styles/M2.json", size: 292055, sha256: "b76cbf62bac707c710cf0ae5aba5e31eea1a6339a9734bfae33ab98499534a50" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/M3.json", path: "supertonic/voice_styles/M3.json", size: 290198, sha256: "ea1ac35ccb91b0d7ecad533a2fbd0eec10c91513d8951e3b25fbba99954e159b" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/M4.json", path: "supertonic/voice_styles/M4.json", size: 291522, sha256: "ca8eefad4fcd989c9379032ff3e50738adc547eeb5e221b82593a6d7b3bac303" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/3cadd1ee6394adea1bd021217a0e650ede09a323/voice_styles/M5.json", path: "supertonic/voice_styles/M5.json", size: 291469, sha256: "dd22b92740314321f8ae11c5e87f8dd60d060f15dd3a632b5adf77f471f77af2" },
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_coherent() {
        let mut ids: Vec<&str> = PACKS.iter().map(|p| p.id).collect();
        ids.dedup();
        assert_eq!(ids.len(), PACKS.len());
        assert!(pack("parakeet-int8").unwrap().required && !pack("parakeet").unwrap().required);
        for f in PACKS.iter().flat_map(|p| p.files) {
            assert!(f.url.starts_with("https://huggingface.co/") && f.size > 0 && !f.path.contains(".."), "{}", f.path);
            let (revision, _) = f.url.split_once("/resolve/").unwrap().1.split_once('/').unwrap();
            assert!(revision.len() == 40 && revision.bytes().all(|b| b.is_ascii_hexdigit()), "{}", f.path);
            assert!(f.sha256.len() == 64 && f.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", f.path);
        }
        let voices = pack("kokoro").unwrap().files;
        for name in ["ff_siwis.bin", "af_heart.bin"] {
            assert!(voices.iter().any(|f| f.path.ends_with(name)));
        }
        assert_eq!(state("inconnu"), State::Missing);
        // Chaque choix nommé est un lot de transcription ; l'ordre automatique aussi.
        for &(v, ..) in transcriptions().iter().filter(|c| c.0 != AUTO) {
            assert!(pack(v).is_some_and(|p| p.transcription), "{v}");
        }
        assert!(auto_order(crate::cuda::available()).iter().all(|id| pack(id).is_some_and(|p| p.transcription)));
        let w = pack("whisper-large-v3").unwrap();
        assert!(!w.required && w.files.len() == 1 && w.files[0].path.ends_with("ggml-large-v3.bin"));
        // Variantes Q5 : un seul fichier ggml chacune, à l'emplacement attendu par stt.rs.
        for (id, path, size) in [
            ("whisper-large-v3-q5", "whisper-large-v3-q5/ggml-large-v3-q5_0.bin", 1081140203),
            ("whisper-large-v3-turbo-q5", "whisper-large-v3-turbo-q5/ggml-large-v3-turbo-q5_0.bin", 574041195),
        ] {
            let p = pack(id).unwrap();
            assert!(p.transcription && !p.required && id.starts_with("whisper-"));
            assert!(p.files.len() == 1 && p.files[0].path == path && p.files[0].size == size && p.files[0].sha256.len() == 64);
            assert!(transcriptions().iter().any(|t| t.0 == id) && auto_order(crate::cuda::available()).contains(&id));
        }
        // Chaque lot de transcription est proposé page Transcription et dans l'ordre automatique.
        for p in PACKS.iter().filter(|p| p.transcription) {
            assert!(transcriptions().iter().any(|t| t.0 == p.id) && auto_order(crate::cuda::available()).contains(&p.id), "{}", p.id);
        }
    }

    #[test]
    fn verification_never_promotes_a_partial_pack_or_displaces_a_resident_one() {
        let progress = State::Downloading(0, 100);
        assert!(!available(&progress, false));
        assert!(available(&progress, true));
        for resident in [true, false] {
            assert!(!available(&State::Failed(String::new()), resident));
            assert!(!available(&State::Missing, resident));
            assert!(available(&State::Installed, resident));
        }
        let files = |id: &str| if id == "parakeet-int8" { available(&progress, true) } else { false };
        assert_eq!(resolve_transcription(AUTO, files).unwrap().id, "parakeet-int8");
    }

    #[test]
    fn automatic_choice_respects_gpu_availability_and_explicit_whisper() {
        assert_eq!(auto_order(true)[0], "whisper-large-v3");
        assert_eq!(auto_order(false)[0], "parakeet-int8");
        let both = |id: &str| matches!(id, "parakeet-int8" | "whisper-large-v3-turbo-q5");
        let auto = if crate::cuda::available() { "whisper-large-v3-turbo-q5" } else { "parakeet-int8" };
        assert_eq!(resolve_transcription(AUTO, both).unwrap().id, auto);
        assert_eq!(resolve_transcription("whisper-large-v3-turbo-q5", both).unwrap().id, "whisper-large-v3-turbo-q5");
        assert!(resolve_transcription("whisper-large-v3", both).is_err());
    }

    #[test]
    fn auto_order_keeps_large_v3_first_then_q5_then_medium() {
        fn id(ids: &[&str]) -> Option<&'static str> {
            resolve_transcription("auto", |id| ids.iter().any(|x| *x == id)).map(|p| p.id).ok()
        }
        // Utilisateur existant avec large-v3 : rien ne change, même avec les Q5 installés.
        assert_eq!(id(&["whisper-large-v3", "whisper-large-v3-q5", "whisper-large-v3-turbo-q5", "whisper-medium"]), Some("whisper-large-v3"));
        assert_eq!(id(&["whisper-large-v3-turbo-q5", "whisper-large-v3-q5", "whisper-medium"]), Some("whisper-large-v3-q5"));
        assert_eq!(id(&["whisper-large-v3-turbo-q5", "whisper-medium"]), Some("whisper-large-v3-turbo-q5"));
        assert_eq!(id(&["whisper-medium"]), Some("whisper-medium"));
        assert_eq!(id(&["parakeet-int8"]), Some("parakeet-int8"));
        // Choix nommé : utilisé s'il est installé, sinon signalé.
        let only_turbo = |id: &str| id == "whisper-large-v3-turbo-q5";
        assert_eq!(resolve_transcription("whisper-large-v3-turbo-q5", only_turbo).unwrap().id, "whisper-large-v3-turbo-q5");
        assert!(resolve_transcription("whisper-large-v3-q5", only_turbo).is_err());
        assert_eq!(resolve_transcription("whisper-large-v3-q5", |_: &str| true).unwrap().id, "whisper-large-v3-q5");
    }

    #[test]
    fn auto_prefers_compatible_hardware_but_keeps_named_choices() {
        fn id(choice: &str, ids: &[&str]) -> Option<&'static str> {
            resolve_transcription(choice, |id| ids.iter().any(|x| *x == id)).map(|p| p.id).ok()
        }
        assert_eq!(id("auto", &auto_order(crate::cuda::available())), Some(if crate::cuda::available() { "whisper-large-v3" } else { "parakeet-int8" }));
        assert_eq!(id("auto", &["parakeet-int8", "whisper-medium"]), Some(if crate::cuda::available() { "whisper-medium" } else { "parakeet-int8" }));
        assert_eq!(id("whisper-medium", &auto_order(crate::cuda::available())), Some("whisper-medium"));
        assert_eq!(id("whisper-medium", &["whisper-large-v3"]), None);
        assert_eq!(id("auto", &["parakeet", "parakeet-int8"]), Some("parakeet-int8"));
        assert_eq!(id("auto", &["parakeet"]), Some("parakeet"));
        assert_eq!(id("auto", &[]), None);
        // Ancien fichier sans réglage, ou valeur inconnue : comme `auto`.
        assert_eq!(id("", &["parakeet-int8"]), Some("parakeet-int8"));
        assert_eq!(id("kokoro", &["parakeet-int8"]), Some("parakeet-int8"));
    }

    #[test]
    fn named_engine_is_used_or_reported_missing() {
        let all = |_: &str| true;
        assert_eq!(resolve_transcription(" parakeet ", all).unwrap().id, "parakeet");
        assert_eq!(resolve_transcription("parakeet-int8", all).unwrap().id, "parakeet-int8");
        assert_eq!(resolve_transcription("whisper-large-v3", all).unwrap().id, "whisper-large-v3");
        // Pas de repli silencieux : l'utilisateur a choisi ce moteur.
        let only_parakeet = |id: &str| id == "parakeet-int8";
        let err = resolve_transcription("whisper-large-v3", only_parakeet).err().unwrap().to_string();
        assert!(err.contains("non installée"), "{err}");
    }

    #[test]
    fn resume_requires_an_exact_range_or_a_fresh_response() {
        use reqwest::StatusCode;
        assert_eq!(resume_offset(StatusCode::OK, None, 3, 10).unwrap(), 0);
        assert_eq!(resume_offset(StatusCode::PARTIAL_CONTENT, Some("bytes 3-9/10"), 3, 10).unwrap(), 3);
        for header in [None, Some("bytes 2-9/10"), Some("bytes 3-8/10"), Some("bytes 3-9/11")] {
            assert!(resume_offset(StatusCode::PARTIAL_CONTENT, header, 3, 10).is_err());
        }
    }

    static FIXTURE: File = File { url: "", path: "abc.bin", size: 3, sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" };

    #[tokio::test]
    async fn only_a_verified_download_replaces_an_existing_file() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("albertbot-repair-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        fs::create_dir(&dir).unwrap();
        let target = dir.join("test.model");
        let part = dir.join("pending.part");
        fs::write(&target, b"old").unwrap();
        fs::write(&part, b"ab").unwrap();
        assert!(finish_part(part.clone(), &target, 2, &FIXTURE).await.is_err());
        assert_eq!(fs::read(&part).unwrap(), b"ab");
        assert_eq!(fs::read(&target).unwrap(), b"old");
        fs::OpenOptions::new().append(true).open(&part).unwrap().write_all(b"d").unwrap();
        assert!(finish_part(part.clone(), &target, 3, &FIXTURE).await.is_err());
        assert!(!part.exists());
        assert_eq!(fs::read(&target).unwrap(), b"old");
        fs::write(&part, b"abc").unwrap();
        finish_part(part.clone(), &target, 3, &FIXTURE).await.unwrap();
        assert!(!part.exists());
        assert_eq!(fs::read(&target).unwrap(), b"abc");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn verify_checks_size_then_checksum() {
        // Fichiers factices dans un dossier temporaire, sans toucher aux réglages ni aux modèles.
        let dir = std::env::temp_dir().join(format!("albertbot-verify-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = &FIXTURE;
        let path = dir.join(f.path);
        std::fs::write(&path, b"abc").unwrap();
        assert!(verify(&path, f).is_ok());
        std::fs::write(&path, b"abd").unwrap(); // même taille, contenu altéré
        assert!(verify(&path, f).is_err());
        std::fs::write(&path, b"ab").unwrap(); // reprise partielle
        assert!(verify(&path, f).is_err());
        std::fs::write(&path, b"abcd").unwrap(); // trop long
        assert!(verify(&path, f).is_err());
        assert!(verify(&dir.join("absent"), f).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    /// Téléchargement réel d'un petit lot dans un dossier temporaire :
    /// `cargo test -p albertbot --lib download_live -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "télécharge 63 Mo depuis Hugging Face"]
    async fn download_live() {
        let dir = std::env::temp_dir().join(format!("albertbot-dl-{}", std::process::id()));
        unsafe { std::env::set_var("ALBERTBOT_ROOT", &dir) };
        let pack = pack("piper-siwis").unwrap();
        // Reprise : un début de fichier déjà présent ne doit pas corrompre le résultat.
        let first = &pack.files[0];
        let part = dir.join("models").join(format!("{}.part", first.path));
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        let head = reqwest::Client::new().get(first.url).header("Range", "bytes=0-999999").send().await.unwrap().bytes().await.unwrap();
        std::fs::write(&part, &head).unwrap();
        fetch(pack).await.unwrap();
        assert!(installed("piper-siwis"));
        assert!(!part.exists());
        std::fs::remove_dir_all(dir).ok();
    }
}
