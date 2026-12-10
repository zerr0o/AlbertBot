//! tts-sidecar — processus de voix piper pour AlbertBot (Phase 1).
//! Isole ort rc.12 (piper-rs) de ort rc.13+ (parakeet STT) : les deux ne cohabitent pas dans un processus,
//! d'où le sidecar (processus séparé, IPC stdin/stdout).
//! Protocole : stdin "<id>\t<texte>" par ligne ; stdout en-tête JSON
//! {"sr":N,"n":M,"id":I} suivi de M échantillons i16 LE bruts.
//! Démarrage : {"ready":true} après chargement + warmup espeak. "QUIT" -> sortie.
use anyhow::{Context, Result};
use piper_rs::Piper;
use std::io::Write;
use std::path::{Path, PathBuf};

fn main() -> Result<()> {
    // Même règle qu'albertbot : dossier de l'exécutable s'il contient `models`
    // (dossier de release), sinon la racine du dépôt.
    let exe = std::env::current_exe().context("current_exe")?;
    let root: PathBuf = match (std::env::var("ALBERTBOT_ROOT"), exe.parent()) {
        (Ok(v), _) => PathBuf::from(v),
        (_, Some(dir)) if dir.join("models").is_dir() => dir.to_path_buf(),
        _ => exe.ancestors().nth(3).context("racine du dépôt introuvable")?.to_path_buf(),
    };
    let model_dir = root.join("models").join("piper");
    let voice =
        std::env::var("ALBERTBOT_PIPER_VOICE").unwrap_or_else(|_| "fr_FR-siwis-medium".to_string());
    let onnx = model_dir.join(format!("{voice}.onnx"));
    let cfg_orig = model_dir.join(format!("{voice}.onnx.json"));
    anyhow::ensure!(
        onnx.exists() && cfg_orig.exists(),
        "modèle piper absent : {}",
        model_dir.display()
    );

    // piper-rs 0.2 : clés de phonèmes multi-codepoints cassent la désérialisation
    // -> config filtrée (défaut connu de piper-rs 0.2).
    let tmp_cfg = std::env::temp_dir().join(format!("albertbot_{voice}.filtered.json"));
    let dropped = strip_multi_char_phonemes(&cfg_orig, &tmp_cfg)?;
    eprintln!("[tts-sidecar] {dropped} clés multi-codepoints retirées");

    let t = std::time::Instant::now();
    let mut piper = Piper::new(&onnx, &tmp_cfg).context("chargement modèle piper")?;
    let _ = piper.create("bonjour", false, None, None, None, None); // warmup espeak-ng
    eprintln!("[tts-sidecar] piper prêt en {} ms", t.elapsed().as_millis());

    let mut out = std::io::stdout();
    writeln!(out, r#"{{"ready":true}}"#)?;
    out.flush()?;

    let stdin = std::io::stdin();
    let mut line = String::new();
    loop {
        line.clear();
        let n = stdin.read_line(&mut line)?;
        if n == 0 {
            break; // stdin fermé (parent mort)
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if line == "QUIT" {
            break;
        }
        let Some((id_s, text)) = line.split_once('\t') else {
            eprintln!("[tts-sidecar] ligne malformée ignorée");
            continue;
        };
        let Ok(id) = id_s.parse::<u64>() else { continue };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        match piper.create(text, false, None, None, None, None) {
            Ok((samples, sr)) => {
                let i16: Vec<i16> = samples.iter().map(|&s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect();
                let sr = if sr != 0 { sr } else { 22050 };
                writeln!(out, r#"{{"sr":{},"n":{},"id":{}}}"#, sr, i16.len(), id)?;
                for s in &i16 {
                    out.write_all(&s.to_le_bytes())?;
                }
                out.flush()?;
            }
            Err(e) => {
                writeln!(out, "{}", serde_json::json!({ "error": e.to_string(), "id": id }))?;
                out.flush()?;
            }
        }
    }
    eprintln!("[tts-sidecar] terminé");
    Ok(())
}

/// Piper (.onnx.json) phoneme_id_map keys are phoneme tokens. piper-rs 0.2 models
/// them as `HashMap<char, _>`, which fails to deserialize multi-codepoint keys
/// (e.g. English diphthongs "aɪ", "eɪ"). French espeak output does not use those,
/// so we drop multi-codepoint keys into a temp config (returns count dropped).
pub fn strip_multi_char_phonemes(config_path: &Path, out_path: &Path) -> std::io::Result<usize> {
    let raw = std::fs::read_to_string(config_path)?;
    let mut v: serde_json::Value = serde_json::from_str(&raw)?;
    let mut dropped = 0usize;
    if let Some(map) = v.get_mut("phoneme_id_map").and_then(|m| m.as_object()) {
        let keep: serde_json::Map<String, serde_json::Value> = map
            .iter()
            .filter(|(k, _)| {
                let multi = k.chars().count() > 1;
                if multi {
                    dropped += 1;
                }
                !multi
            })
            .map(|(k, val)| (k.clone(), val.clone()))
            .collect();
        v["phoneme_id_map"] = serde_json::Value::Object(keep);
    }
    std::fs::write(out_path, serde_json::to_string_pretty(&v)?)?;
    Ok(dropped)
}

