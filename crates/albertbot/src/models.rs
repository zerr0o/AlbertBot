//! Modèles à télécharger : transcription et voix. Rien n'est embarqué dans
//! l'exécutable ; l'installation les prend sur Hugging Face et les range dans
//! `models/`, à côté d'AlbertBot. Chaque fichier est contrôlé par sa taille et,
//! quand elle est publiée, par sa somme SHA-256. Un téléchargement interrompu
//! reprend où il s'était arrêté.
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
    /// Vide quand la source n'en publie pas (petits fichiers texte).
    pub sha256: &'static str,
}

pub struct Pack {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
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
    std::fs::metadata(dir().join(f.path)).is_ok_and(|m| m.len() == f.size)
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

/// Ordre du choix automatique : Whisper large-v3 complet s'il est installé
/// (choix inchangé des installations existantes), puis ses variantes Q5, puis
/// Medium, sinon Parakeet comme avant (la version compressée d'abord : même
/// précision mesurée, 1,7 Go de mémoire en moins).
pub const AUTO_ORDER: [&str; 6] = [
    "whisper-large-v3",
    "whisper-large-v3-q5",
    "whisper-large-v3-turbo-q5",
    "whisper-medium",
    "parakeet-int8",
    "parakeet",
];

/// Choix proposés pour `audio.transcription` : valeur, libellé, matériel.
/// Toutes les valeurs sauf `auto` sont des identifiants de lot.
pub const TRANSCRIPTIONS: [(&str, &str, &str); 7] = [
    (AUTO, "Automatique · premier moteur installé", "Ordre : Whisper Large-v3, Large-v3 Q5, Large-v3 Turbo Q5, Medium, puis Parakeet."),
    ("whisper-large-v3", "Whisper Large-v3", if cfg!(feature = "cuda") {
        "Carte graphique NVIDIA (CUDA) : environ 4 Go de mémoire vidéo (VRAM)."
    } else {
        "Version CPU de l'application : beaucoup plus lent que Parakeet."
    }),
    ("whisper-large-v3-q5", "Whisper Large-v3 Q5", if cfg!(feature = "cuda") {
        "Carte graphique NVIDIA (CUDA) : Large-v3 quantifié en 5 bits, 1,08 Go à télécharger, moins de VRAM que la version complète."
    } else {
        "Version CPU de l'application : Large-v3 quantifié en 5 bits, plus lent que Parakeet."
    }),
    ("whisper-large-v3-turbo-q5", "Whisper Large-v3 Turbo Q5", if cfg!(feature = "cuda") {
        "Carte graphique NVIDIA (CUDA) : Large-v3 Turbo quantifié en 5 bits, 574 Mo à télécharger, le plus rapide des Large-v3."
    } else {
        "Version CPU de l'application : Large-v3 Turbo quantifié en 5 bits, plus lent que Parakeet."
    }),
    ("whisper-medium", "Whisper Medium", if cfg!(feature = "cuda") {
        "Carte graphique NVIDIA (CUDA) : plus léger que large-v3, 1,53 Go à télécharger."
    } else {
        "Version CPU de l'application : plus lent que Parakeet."
    }),
    ("parakeet-int8", "Parakeet · compressé", "Processeur (CPU) : environ 700 Mo de mémoire, 0 VRAM. Rapide."),
    ("parakeet", "Parakeet · complet", "Processeur (CPU) : environ 2,4 Go de mémoire, 0 VRAM."),
];

/// Lot de transcription à charger pour le réglage `choice`, selon `installed`.
/// `auto`, vide ou valeur inconnue : premier lot installé de `AUTO_ORDER`.
/// Lot nommé mais absent : erreur, sans repli silencieux sur un autre moteur.
pub fn resolve_transcription(choice: &str, installed: impl Fn(&str) -> bool) -> Result<&'static Pack> {
    let choice = choice.trim();
    let named = TRANSCRIPTIONS.iter().any(|&(v, ..)| v == choice && v != AUTO);
    if named {
        let p = pack(choice).context("lot de transcription inconnu")?;
        if !installed(p.id) {
            bail!("transcription « {} » non installée : installez-la dans les réglages, page Installation, ou choisissez Automatique", p.name);
        }
        return Ok(p);
    }
    match AUTO_ORDER.iter().find(|id| installed(id)) {
        Some(id) => Ok(pack(id).expect("lot du catalogue")),
        None => bail!("modèle de transcription absent : installez-le dans les réglages, page Installation"),
    }
}

/// Lot de transcription à charger pour le réglage courant (fichiers sur disque).
pub fn transcription_pack(choice: &str) -> Result<&'static Pack> {
    resolve_transcription(choice, installed)
}

/// Dossier d'un lot : `models/<id>`.
pub fn pack_dir(id: &str) -> PathBuf {
    dir().join(id)
}

/// Chemin local d'un fichier de lot.
pub fn local_path(f: &File) -> PathBuf {
    dir().join(f.path)
}

/// Tous les fichiers du lot sont là, à la bonne taille.
pub fn installed(id: &str) -> bool {
    pack(id).is_some_and(|p| p.files.iter().all(file_ok))
}

static PROGRESS: Mutex<Option<HashMap<&'static str, State>>> = Mutex::new(None);

fn set(id: &'static str, state: State) {
    PROGRESS.lock().expect("modèles").get_or_insert_with(HashMap::new).insert(id, state);
}

pub fn state(id: &str) -> State {
    match PROGRESS.lock().expect("modèles").as_ref().and_then(|m| m.get(id)).cloned() {
        Some(State::Downloading(done, total)) => State::Downloading(done, total),
        Some(State::Failed(e)) if !installed(id) => State::Failed(e),
        _ if installed(id) => State::Installed,
        _ => State::Missing,
    }
}

/// Lance le téléchargement d'un lot en arrière-plan ; `state` donne l'avancement.
/// À la fin, AlbertBot recharge ses réglages pour utiliser le nouveau modèle.
pub fn download(id: &str) {
    let Some(pack) = pack(id) else { return };
    if matches!(state(pack.id), State::Downloading(..) | State::Installed) {
        return;
    }
    set(pack.id, State::Downloading(0, pack.size()));
    crate::runtime().spawn(async move {
        match fetch(pack).await {
            Ok(()) => {
                set(pack.id, State::Installed);
                crate::note!("[modèles] {} installé", pack.id);
                crate::orchestrator::refresh();
            }
            Err(e) => {
                crate::note!("[modèles] {} : {e:#}", pack.id);
                set(pack.id, State::Failed(format!("{e:#}")));
            }
        }
    });
}

async fn fetch(pack: &'static Pack) -> Result<()> {
    let http = reqwest::Client::new();
    let total = pack.size();
    // Déjà là : fichiers complets, et début des fichiers en cours.
    let mut done: u64 = pack.files.iter().filter(|f| file_ok(f)).map(|f| f.size).sum();
    for f in pack.files.iter().filter(|f| !file_ok(f)) {
        let target = local_path(f);
        std::fs::create_dir_all(target.parent().context("chemin sans dossier")?)?;
        let part = PathBuf::from(format!("{}.part", target.display()));
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0).min(f.size);
        let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&part)?;
        let mut received = have;
        if have < f.size {
            let resp = http.get(f.url).header("Range", format!("bytes={have}-")).send().await?.error_for_status()?;
            // Le serveur ignore la reprise : on repart de zéro.
            if have > 0 && resp.status() != reqwest::StatusCode::PARTIAL_CONTENT {
                out.set_len(0)?;
                received = 0;
            }
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.context("téléchargement interrompu")?;
                out.write_all(&chunk)?;
                received += chunk.len() as u64;
                set(pack.id, State::Downloading(done + received, total));
            }
        }
        drop(out);
        if received != f.size {
            bail!("{} : {received} octets reçus sur {}", f.path, f.size);
        }
        if !f.sha256.is_empty() {
            let part_for_hash = part.clone();
            let sum = tokio::task::spawn_blocking(move || sha256(&part_for_hash)).await??;
            if sum != f.sha256 {
                let _ = std::fs::remove_file(&part);
                bail!("{} : fichier corrompu (somme de contrôle différente), relancez le téléchargement", f.path);
            }
        }
        std::fs::rename(&part, &target)?;
        done += f.size;
        set(pack.id, State::Downloading(done, total));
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
        about: "Transcription française. Accélération GPU avec la version CUDA (environ 4 Go de VRAM). Choix du moteur : page Transcription.",
        required: false,
        transcription: true,
        files: &[
            // ggerganov/whisper.cpp, fichier LFS : taille et SHA-256 publiés par l'API Hugging Face.
            File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3.bin", path: "whisper-large-v3/ggml-large-v3.bin", size: 3095033483, sha256: "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2" },
        ],
    },
    Pack {
        id: "whisper-large-v3-q5",
        name: "Transcription · Whisper Large-v3 Q5",
        about: "Large-v3 quantifié en 5 bits : fichier trois fois plus léger. Accélération GPU avec la version CUDA. Choix du moteur : page Transcription.",
        required: false,
        transcription: true,
        files: &[
            // ggerganov/whisper.cpp, fichier LFS : taille et SHA-256 publiés par l'API Hugging Face.
            File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-q5_0.bin", path: "whisper-large-v3-q5/ggml-large-v3-q5_0.bin", size: 1081140203, sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1" },
        ],
    },
    Pack {
        id: "whisper-large-v3-turbo-q5",
        name: "Transcription · Whisper Large-v3 Turbo Q5",
        about: "Large-v3 Turbo quantifié en 5 bits : le plus léger et le plus rapide des Large-v3. Accélération GPU avec la version CUDA. Choix du moteur : page Transcription.",
        required: false,
        transcription: true,
        files: &[
            // ggerganov/whisper.cpp, fichier LFS : taille et SHA-256 publiés par l'API Hugging Face.
            File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin", path: "whisper-large-v3-turbo-q5/ggml-large-v3-turbo-q5_0.bin", size: 574041195, sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2" },
        ],
    },
    Pack {
        id: "whisper-medium",
        name: "Transcription · Whisper Medium",
        about: "Transcription multilingue réglée sur le français, pour la dictée et les commandes vocales.",
        required: false,
        transcription: true,
        files: &[File {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium.bin",
            path: "whisper-medium/ggml-medium.bin",
            size: 1533763059,
            sha256: "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208",
        }],
    },
    Pack {
        id: "parakeet-int8",
        name: "Transcription · Parakeet TDT v3",
        about: "Transforme votre voix en texte, sur le processeur (CPU), sans mémoire vidéo. Version compressée : environ 700 Mo de mémoire.",
        required: true,
        transcription: true,
        files: &[
            File { url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/encoder-model.int8.onnx", path: "parakeet-int8/encoder-model.int8.onnx", size: 652183999, sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09" },
            File { url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/decoder_joint-model.int8.onnx", path: "parakeet-int8/decoder_joint-model.int8.onnx", size: 18202004, sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70" },
            File { url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/main/vocab.txt", path: "parakeet-int8/vocab.txt", size: 93939, sha256: "" },
        ],
    },
    Pack {
        id: "parakeet",
        name: "Transcription · version complète",
        about: "Même modèle en pleine précision : environ 2,4 Go de mémoire, sans gain de précision mesuré. Inutile si la version compressée est installée.",
        required: false,
        transcription: true,
        files: &[
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/main/parakeet-tdt-0.6b-v3/decoder_joint-model.onnx", path: "parakeet/decoder_joint-model.onnx", size: 72584074, sha256: "9ce45c12b84c88366e259d51701eb6061bb40a8f3caee486fb7c3fe52ac131ac" },
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/main/parakeet-tdt-0.6b-v3/encoder-model.onnx", path: "parakeet/encoder-model.onnx", size: 3437572, sha256: "8f72233edd8175da74950bbcec59f4fe8405455f6e038cdb2e530c54ab0d46ed" },
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/main/parakeet-tdt-0.6b-v3/encoder-model.onnx.data", path: "parakeet/encoder-model.onnx.data", size: 2476376064, sha256: "40c1f3a0455a376fe906eb6caab976231bf0420df1e4e70929b11fba1410ccbc" },
            File { url: "https://huggingface.co/altunenes/parakeet-rs/resolve/main/parakeet-tdt-0.6b-v3/vocab.txt", path: "parakeet/vocab.txt", size: 93939, sha256: "" },
        ],
    },
    Pack {
        id: "piper-siwis",
        name: "Voix Piper · Siwis",
        about: "Très rapide et légère. Timbre synthétique.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx", path: "piper/fr_FR-siwis-medium.onnx", size: 63221984, sha256: "b1d946fd68d0347155fa59bce0a018924abbef3c1561181db45ca463d83963ef" },
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR/siwis/medium/fr_FR-siwis-medium.onnx.json", path: "piper/fr_FR-siwis-medium.onnx.json", size: 6369, sha256: "" },
        ],
    },
    Pack {
        id: "piper-upmc",
        name: "Voix Piper · UPMC",
        about: "Très rapide et légère. Timbre synthétique.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR/upmc/medium/fr_FR-upmc-medium.onnx", path: "piper/fr_FR-upmc-medium.onnx", size: 76753841, sha256: "5fb1f33170653efe62f5d209d7c89743c5402e24e6010cb0b66cd39ec836e315" },
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR/upmc/medium/fr_FR-upmc-medium.onnx.json", path: "piper/fr_FR-upmc-medium.onnx.json", size: 6307, sha256: "" },
        ],
    },
    Pack {
        id: "piper-tom",
        name: "Voix Piper · Tom",
        about: "Très rapide et légère. Voix masculine, timbre synthétique.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR/tom/medium/fr_FR-tom-medium.onnx", path: "piper/fr_FR-tom-medium.onnx", size: 63511038, sha256: "bf65074ccdeeeeaa832e75edb1c0a513c01c9a972bdf085ff8a6e71ea234fd41" },
            File { url: "https://huggingface.co/rhasspy/piper-voices/resolve/main/fr/fr_FR/tom/medium/fr_FR-tom-medium.onnx.json", path: "piper/fr_FR-tom-medium.onnx.json", size: 4959, sha256: "" },
        ],
    },
    Pack {
        id: "kokoro",
        name: "Voix Kokoro · Siwis",
        about: "Plus naturelle que Piper. Une voix française, sur le processeur.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/main/onnx/model.onnx", path: "kokoro/model.onnx", size: 325532232, sha256: "8fbea51ea711f2af382e88c833d9e288c6dc82ce5e98421ea61c058ce21a34cb" },
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/main/voices/ff_siwis.bin", path: "kokoro/voices/ff_siwis.bin", size: 522240, sha256: "a35f5675ad08948e326ae75fd0ea16ba5d0042e4f76b5f3d1df77d0a48c54861" },
            File { url: "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/main/tokenizer.json", path: "kokoro/tokenizer.json", size: 3497, sha256: "" },
        ],
    },
    Pack {
        id: "supertonic",
        name: "Voix Supertonic 3",
        about: "Naturelle, dix voix (cinq féminines, cinq masculines), sur le processeur.",
        required: false,
        transcription: false,
        files: &[
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/onnx/duration_predictor.onnx", path: "supertonic/duration_predictor.onnx", size: 3700147, sha256: "c3eb91414d5ff8a7a239b7fe9e34e7e2bf8a8140d8375ffb14718b1c639325db" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/onnx/text_encoder.onnx", path: "supertonic/text_encoder.onnx", size: 36416150, sha256: "c7befd5ea8c3119769e8a6c1486c4edc6a3bc8365c67621c881bbb774b9902ff" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/onnx/tts.json", path: "supertonic/tts.json", size: 8253, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/onnx/unicode_indexer.json", path: "supertonic/unicode_indexer.json", size: 277676, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/onnx/vector_estimator.onnx", path: "supertonic/vector_estimator.onnx", size: 256534781, sha256: "883ac868ea0275ef0e991524dc64f16b3c0376efd7c320af6b53f5b780d7c61c" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/onnx/vocoder.onnx", path: "supertonic/vocoder.onnx", size: 101424195, sha256: "085de76dd8e8d5836d6ca66826601f615939218f90e519f70ee8a36ed2a4c4ba" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/F1.json", path: "supertonic/voice_styles/F1.json", size: 292046, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/F2.json", path: "supertonic/voice_styles/F2.json", size: 292423, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/F3.json", path: "supertonic/voice_styles/F3.json", size: 290794, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/F4.json", path: "supertonic/voice_styles/F4.json", size: 291808, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/F5.json", path: "supertonic/voice_styles/F5.json", size: 291479, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/M1.json", path: "supertonic/voice_styles/M1.json", size: 291748, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/M2.json", path: "supertonic/voice_styles/M2.json", size: 292055, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/M3.json", path: "supertonic/voice_styles/M3.json", size: 290198, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/M4.json", path: "supertonic/voice_styles/M4.json", size: 291522, sha256: "" },
            File { url: "https://huggingface.co/Supertone/supertonic-3/resolve/main/voice_styles/M5.json", path: "supertonic/voice_styles/M5.json", size: 291469, sha256: "" },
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
            assert!(f.sha256.is_empty() || f.sha256.len() == 64, "{}", f.path);
        }
        assert_eq!(state("inconnu"), State::Missing);
        // Chaque choix nommé est un lot de transcription ; l'ordre automatique aussi.
        for &(v, ..) in TRANSCRIPTIONS.iter().filter(|c| c.0 != AUTO) {
            assert!(pack(v).is_some_and(|p| p.transcription), "{v}");
        }
        assert!(AUTO_ORDER.iter().all(|id| pack(id).is_some_and(|p| p.transcription)));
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
            assert!(TRANSCRIPTIONS.iter().any(|t| t.0 == id) && AUTO_ORDER.contains(&id));
        }
        // Chaque lot de transcription est proposé page Transcription et dans l'ordre automatique.
        for p in PACKS.iter().filter(|p| p.transcription) {
            assert!(TRANSCRIPTIONS.iter().any(|t| t.0 == p.id) && AUTO_ORDER.contains(&p.id), "{}", p.id);
        }
    }

    #[test]
    fn auto_order_keeps_large_v3_first_then_q5_then_medium() {
        fn id(ids: &[&str]) -> Option<&'static str> {
            resolve_transcription("auto", |id| ids.iter().any(|x| *x == id)).map(|p| p.id).ok()
        }
        // Utilisateur existant avec large-v3 : rien ne change, même avec les Q5 installés.
        assert_eq!(id(&["whisper-large-v3", "whisper-large-v3-q5", "whisper-large-v3-turbo-q5", "whisper-medium"]), Some("whisper-large-v3"));
        assert_eq!(id(&["whisper-large-v3-turbo-q5", "whisper-large-v3-q5", "whisper-medium"]), Some("whisper-large-v3-q5"));
        assert_eq!(id(&["whisper-large-v3-turbo-q5", "whisper-medium", "parakeet-int8"]), Some("whisper-large-v3-turbo-q5"));
        assert_eq!(id(&["whisper-medium", "parakeet-int8"]), Some("whisper-medium"));
        assert_eq!(id(&["parakeet-int8"]), Some("parakeet-int8"));
        // Choix nommé : utilisé s'il est installé, sinon signalé.
        let only_turbo = |id: &str| id == "whisper-large-v3-turbo-q5";
        assert_eq!(resolve_transcription("whisper-large-v3-turbo-q5", only_turbo).unwrap().id, "whisper-large-v3-turbo-q5");
        assert!(resolve_transcription("whisper-large-v3-q5", only_turbo).is_err());
        assert_eq!(resolve_transcription("whisper-large-v3-q5", |_: &str| true).unwrap().id, "whisper-large-v3-q5");
    }

    #[test]
    fn auto_prefers_whisper_then_parakeet_like_before() {
        fn id(choice: &str, ids: &[&str]) -> Option<&'static str> {
            resolve_transcription(choice, |id| ids.iter().any(|x| *x == id)).map(|p| p.id).ok()
        }
        assert_eq!(id("auto", &AUTO_ORDER), Some("whisper-large-v3"));
        assert_eq!(id("auto", &["parakeet-int8", "whisper-medium"]), Some("whisper-medium"));
        assert_eq!(id("whisper-medium", &AUTO_ORDER), Some("whisper-medium"));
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
