//! tts-sidecar — processus de voix piper pour AlbertBot (Phase 1).
//! Isole ort rc.12 (piper-rs) de ort rc.13+ (parakeet STT) : conflit Phase 0 confirmé,
//! d'où le sidecar (processus séparé, IPC stdin/stdout).
//! Protocole : stdin "<id>\t<texte>" par ligne ; stdout en-tête JSON
//! {"sr":N,"n":M,"id":I} suivi de M échantillons i16 LE bruts.
//! Démarrage : {"ready":true} après chargement + warmup espeak. "QUIT" -> sortie.
use anyhow::{Context, Result};
use piper_rs::Piper;
use spike_tts::{f32_to_i16, strip_multi_char_phonemes};
use std::io::{Read, Write};
use std::path::PathBuf;

fn main() -> Result<()> {
    let root: PathBuf = match std::env::var("ALBERTBOT_ROOT") {
        Ok(v) => PathBuf::from(v),
        Err(_) => {
            // exe : <root>/target/{debug,release}/tts-sidecar.exe
            let exe = std::env::current_exe().context("current_exe")?;
            exe.parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
                .context("racine du repo introuvable")?
                .to_path_buf()
        }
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
    // -> config filtrée (aide spike-tts, bug documenté Phase 0).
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

    let mut stdin = std::io::stdin();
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
                let i16 = f32_to_i16(&samples);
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
