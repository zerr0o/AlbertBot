use anyhow::{Context, Result};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

struct Args {
    model: PathBuf,
    audio: PathBuf,
    lang: String,
    gpu: bool,
    threads: usize,
    out: Option<PathBuf>,
    single_segment: bool,
}

fn parse_args() -> Result<Args> {
    let mut model = None;
    let mut audio = None;
    let mut lang = "fr".to_string();
    let mut gpu = false;
    let mut threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(8);
    let mut out = None;
    let mut single_segment = true;
    let argv: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < argv.len() {
        match argv[i].as_str() {
            "--model" => { i += 1; model = Some(PathBuf::from(&argv[i])); }
            "--audio" => { i += 1; audio = Some(PathBuf::from(&argv[i])); }
            "--lang" => { i += 1; lang = argv[i].clone(); }
            "--gpu" => gpu = true,
            "--threads" => { i += 1; threads = argv[i].parse()?; }
            "--out" => { i += 1; out = Some(PathBuf::from(&argv[i])); }
            "--multi-segment" => single_segment = false,
            other => anyhow::bail!("argument inconnu: {other}"),
        }
        i += 1;
    }
    Ok(Args {
        model: model.context("--model requis")?,
        audio: audio.context("--audio requis")?,
        lang, gpu, threads, out, single_segment,
    })
}

fn read_wav_f32(path: &Path) -> Result<(u32, Vec<f32>)> {
    let mut reader = hound::WavReader::open(path)
        .with_context(|| format!("ouverture {}", path.display()))?;
    let spec = reader.spec();
    anyhow::ensure!(spec.channels == 1, "attendu mono");
    anyhow::ensure!(spec.sample_format == hound::SampleFormat::Int, "attendu PCM int");
    anyhow::ensure!(spec.bits_per_sample == 16, "attendu 16 bits");
    let samples: Vec<f32> = reader
        .samples::<i16>()
        .map(|s| s.map(|v| v as f32 / 32768.0).unwrap_or(0.0))
        .collect();
    Ok((spec.sample_rate, samples))
}

fn main() -> Result<()> {
    let args = parse_args()?;
    eprintln!("modèle: {} | gpu: {} | threads: {} | lang: {}", args.model.display(), args.gpu, args.threads, args.lang);

    let t_load = Instant::now();
    let mut cparams = WhisperContextParameters::default();
    cparams.use_gpu(args.gpu);
    let ctx = WhisperContext::new_with_params(&args.model, cparams)
        .with_context(|| format!("chargement {}", args.model.display()))?;
    let mut state = ctx.create_state()?;
    let load_ms = t_load.elapsed().as_millis() as u64;
    eprintln!("chargement modèle: {load_ms} ms");

    // warmup sur un silence de 1s (premier appel = initialisation interne)
    let silence = vec![0.0f32; 16000];
    let mut wparams = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    wparams.set_language(Some(&args.lang));
    wparams.set_n_threads(args.threads as i32);
    wparams.set_no_timestamps(true);
    wparams.set_single_segment(true);
    wparams.set_print_progress(false);
    wparams.set_print_realtime(false);
    let _ = state.full(wparams, &silence);

    let mut wavs: Vec<PathBuf> = std::fs::read_dir(&args.audio)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().map(|x| x == "wav").unwrap_or(false))
        .collect();
    wavs.sort();

    let mut per_file = Vec::new();
    let mut total_ms = 0u128;
    for wav in &wavs {
        let (rate, samples) = read_wav_f32(wav)?;
        anyhow::ensure!(rate == 16000, "{} : {} Hz != 16000", wav.display(), rate);
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some(&args.lang));
        params.set_n_threads(args.threads as i32);
        params.set_no_timestamps(true);
        params.set_single_segment(args.single_segment);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        let t0 = Instant::now();
        state.full(params, &samples)?;
        let dt_ms = t0.elapsed().as_millis();
        total_ms += dt_ms;
        let n_seg = state.full_n_segments();
        let mut text = String::new();
        let mut nsp = 0.0f32;
        for idx in 0..n_seg {
            if let Some(seg) = state.get_segment(idx) {
                text.push_str(&seg.to_str_lossy().unwrap_or_default());
                text.push(' ');
                nsp = seg.no_speech_probability();
            }
        }
        eprintln!("{} : {dt_ms} ms | {}", wav.file_name().unwrap().to_string_lossy(), text.trim());
        per_file.push(json!({
            "file": wav.file_name().unwrap().to_string_lossy(),
            "duration_s": samples.len() as f64 / 16000.0,
            "ms": dt_ms,
            "n_segments": n_seg,
            "no_speech_prob": nsp,
            "text": text.trim(),
        }));
    }

    let report = json!({
        "model": args.model.file_name().unwrap().to_string_lossy(),
        "gpu": args.gpu,
        "threads": args.threads,
        "lang": args.lang,
        "single_segment": args.single_segment,
        "load_ms": load_ms,
        "total_ms": total_ms,
        "n_files": per_file.len(),
        "per_file": per_file,
    });
    let s = serde_json::to_string_pretty(&report)?;
    match &args.out {
        Some(p) => { std::fs::write(p, &s)?; eprintln!("écrit {}", p.display()); }
        None => println!("{s}"),
    }
    Ok(())
}
