use anyhow::{Context, Result};
use parakeet_rs::{ExecutionConfig, ParakeetTDT, TimestampMode, Transcriber};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn read_wav_f32(path: &Path) -> Result<(u32, u16, Vec<f32>)> {
    let mut reader = hound::WavReader::open(path).with_context(|| format!("ouverture {}", path.display()))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.channels == 1 && spec.sample_rate == 16000, "attendu 16 kHz mono");
    let samples: Vec<f32> = reader.samples::<i16>().map(|s| s.map(|v| v as f32 / 32768.0).unwrap_or(0.0)).collect();
    Ok((spec.sample_rate, spec.channels as u16, samples))
}

fn main() -> Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    let mut model_dir = None;
    let mut audio_dir = None;
    let mut out = None;
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--model" => { i += 1; model_dir = Some(PathBuf::from(&argv[i])); }
            "--audio" => { i += 1; audio_dir = Some(PathBuf::from(&argv[i])); }
            "--out" => { i += 1; out = Some(PathBuf::from(&argv[i])); }
            other => anyhow::bail!("argument inconnu: {other}"),
        }
        i += 1;
    }
    let model_dir = model_dir.context("--model requis")?;
    let audio_dir = audio_dir.context("--audio requis")?;

    let t_load = Instant::now();
    let config = ExecutionConfig::new().with_environment(parakeet_rs::ort::init().build()?);
    let mut parakeet = ParakeetTDT::from_pretrained(&model_dir, Some(config))?;
    let load_ms = t_load.elapsed().as_millis() as u64;
    eprintln!("chargement modèle parakeet: {load_ms} ms");

    let mut wavs: Vec<PathBuf> = std::fs::read_dir(&audio_dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "wav").unwrap_or(false))
        .collect();
    wavs.sort();

    let mut per_file = Vec::new();
    let mut total_ms = 0u128;
    for wav in &wavs {
        let (rate, ch, samples) = read_wav_f32(wav)?;
        let n_samples = samples.len();
        let t0 = Instant::now();
        let result = parakeet.transcribe_samples(samples, rate, ch, Some(TimestampMode::Sentences))?;
        let dt_ms = t0.elapsed().as_millis();
        total_ms += dt_ms;
        eprintln!("{} : {dt_ms} ms | {}", wav.file_name().unwrap().to_string_lossy(), result.text.trim());
        per_file.push(json!({
            "file": wav.file_name().unwrap().to_string_lossy(),
            "duration_s": n_samples as f64 / 16000.0,
            "ms": dt_ms,
            "text": result.text.trim(),
        }));
    }

    let report = json!({
        "model": "parakeet-tdt-0.6b-v3 (onnx cpu)",
        "gpu": false,
        "threads": 0,
        "lang": "auto (25 langues)",
        "single_segment": true,
        "load_ms": load_ms,
        "total_ms": total_ms,
        "n_files": per_file.len(),
        "per_file": per_file,
    });
    let s = serde_json::to_string_pretty(&report)?;
    match &out {
        Some(p) => { std::fs::write(p, &s)?; eprintln!("écrit {}", p.display()); }
        None => println!("{s}"),
    }
    Ok(())
}
