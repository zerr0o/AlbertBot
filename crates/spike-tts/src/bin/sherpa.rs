//! sherpa-onnx TTS bench (Pocket TTS FR/EN, Kokoro EN). First-chunk latency via the
//! generation progress callback (true first-PCM for streaming models), RTF, WAV samples.
//! Usage:
//!   bench-sherpa --type pocket --model-dir <dir with lm_flow/lm_main/...> --ref-wav <voice.wav> --out <samples> --tag fr
//!   bench-sherpa --type kokoro --model-dir <kokoro dir> --out <samples> --tag en --lang en
use anyhow::{Context, Result};
use sherpa_onnx::{
    GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsKokoroModelConfig,
    OfflineTtsModelConfig, OfflineTtsPocketModelConfig, Wave,
};
use spike_tts::{
    SynthResult, Timer, duration_s, f32_to_i16, first_clause, load_test_sentences,
    save_results, write_wav_i16,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

fn arg(flag: &str, default: &str) -> String {
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == flag {
            if let Some(v) = it.next() {
                return v;
            }
        }
    }
    default.to_string()
}

fn main() -> Result<()> {
    let kind = arg("--type", "pocket");
    let model_dir = PathBuf::from(arg("--model-dir", r"E:\Documents\GitHub\AlbertBot\models\pocket-tts\fr"));
    let ref_wav = arg("--ref-wav", "");
    let out_dir = PathBuf::from(arg("--out", r"E:\Documents\GitHub\AlbertBot\crates\spike-tts\samples"));
    let tag = arg("--tag", "fr");
    let threads: i32 = arg("--threads", "2").parse().unwrap_or(2);
    std::fs::create_dir_all(&out_dir)?;
    let p = |rel: &str| model_dir.join(rel).display().to_string();

    let t_load = Timer::start();
    let tts = match kind.as_str() {
        "pocket" => {
            let model = OfflineTtsModelConfig {
                vits: Default::default(),
                matcha: Default::default(),
                kokoro: Default::default(),
                kitten: Default::default(),
                zipvoice: Default::default(),
                pocket: OfflineTtsPocketModelConfig {
                    lm_flow: Some(p("lm_flow.int8.onnx")),
                    lm_main: Some(p("lm_main.int8.onnx")),
                    encoder: Some(p("encoder.onnx")),
                    decoder: Some(p("decoder.int8.onnx")),
                    text_conditioner: Some(p("text_conditioner.onnx")),
                    vocab_json: Some(p("vocab.json")),
                    token_scores_json: Some(p("token_scores.json")),
                    ..Default::default()
                },
                supertonic: Default::default(),
                num_threads: threads,
                debug: false,
                provider: None,
            };
            let cfg = OfflineTtsConfig {
                model,
                rule_fsts: None,
                max_num_sentences: 100,
                rule_fars: None,
                silence_scale: 0.2,
            };
            OfflineTts::create(&cfg).context("create sherpa pocket tts")
        }
        "kokoro" => {
            let model = OfflineTtsModelConfig {
                vits: Default::default(),
                matcha: Default::default(),
                kokoro: OfflineTtsKokoroModelConfig {
                    model: Some(p("model.onnx")),
                    voices: Some(p("voices.bin")),
                    tokens: Some(p("tokens.txt")),
                    lexicon: Some(p("lexicon.json")),
                    lang: Some(arg("--lang", "en")),
                    ..Default::default()
                },
                kitten: Default::default(),
                zipvoice: Default::default(),
                pocket: Default::default(),
                supertonic: Default::default(),
                num_threads: threads,
                debug: false,
                provider: None,
            };
            let cfg = OfflineTtsConfig {
                model,
                rule_fsts: None,
                max_num_sentences: 100,
                rule_fars: None,
                silence_scale: 0.2,
            };
            OfflineTts::create(&cfg).context("create sherpa kokoro tts")
        }
        other => anyhow::bail!("unknown --type {other}"),
    }?;
    let load_ms = t_load.elapsed_ms();
    let sr = tts.sample_rate() as u32;
    eprintln!("[sherpa/{kind}/{tag}] created in {load_ms:.1} ms, sample_rate={sr}, threads={threads}");

    // Reference audio for Pocket voice cloning.
    let reference: Option<(Vec<f32>, i32)> = if kind == "pocket" {
        if ref_wav.is_empty() {
            eprintln!("[sherpa] WARNING: no --ref-wav; Pocket needs a reference voice");
            None
        } else {
            let w = Wave::read(&ref_wav).ok_or_else(|| anyhow::anyhow!("read ref wav {ref_wav}"))?;
            Some((w.samples().to_vec(), w.sample_rate()))
        }
    } else {
        None
    };

    let sentences = load_test_sentences();
    let mut results: Vec<SynthResult> = Vec::new();

    for (idx, text) in &sentences {
        let fc = first_clause(text);
        for (is_first, inp) in [(true, fc.as_str()), (false, text.as_str())] {
            let gen_cfg = GenerationConfig {
                reference_audio: reference.as_ref().map(|(s, _)| s.clone()),
                reference_sample_rate: reference.as_ref().map(|(_, r)| *r).unwrap_or(0),
                ..Default::default()
            };
            let start = Instant::now();
            let first_cb = Rc::new(RefCell::new(None::<f64>));
            let fc_cell = first_cb.clone();
            let mut cb = move |chunk: &[f32], _progress: f32| -> bool {
                let mut b = fc_cell.borrow_mut();
                if b.is_none() {
                    *b = Some(start.elapsed().as_secs_f64() * 1000.0);
                }
                let _ = chunk;
                true
            };
            let audio = tts
                .generate_with_config(inp, &gen_cfg, Some(cb))
                .ok_or_else(|| anyhow::anyhow!("sherpa generate #{idx} '{inp}'"))?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let first_chunk_ms = *first_cb.borrow().as_ref().unwrap_or(&elapsed_ms);
            let samples = audio.samples();
            let asr = audio.sample_rate() as u32;

            if !is_first {
                let wav_name = format!("sherpa_{tag}_phrase{idx}.wav");
                let i16 = f32_to_i16(samples);
                write_wav_i16(out_dir.join(&wav_name), &i16, asr)?;
                let audio_s = duration_s(&i16, asr);
                results.push(SynthResult {
                    engine: format!("sherpa-onnx/{kind}/{tag}"),
                    voice: tag.clone(),
                    idx: *idx,
                    text: text.clone(),
                    first_clause: fc.clone(),
                    first_chunk_ms,
                    full_ms: elapsed_ms,
                    audio_s,
                    rtf: if audio_s > 0.0 { elapsed_ms / (audio_s * 1000.0) } else { f64::NAN },
                    sample_rate: asr,
                    wav: wav_name,
                });
                eprintln!(
                    "[sherpa/{tag}] #{idx} first_chunk={first_chunk_ms:.1}ms full={elapsed_ms:.1}ms audio={audio_s:.2}s rtf={:.3}",
                    results.last().unwrap().rtf
                );
            }
        }
    }

    let meta = serde_json::json!({
        "engine": format!("sherpa-onnx/{kind}"),
        "tag": tag,
        "model_load_ms": load_ms,
        "sample_rate": sr,
        "threads": threads,
        "reference_wav": ref_wav,
    });
    let res_path = out_dir.join(format!("sherpa_{kind}_{tag}.json"));
    save_results(&res_path, &results, meta)?;
    eprintln!("[sherpa] wrote {}", res_path.display());

    println!("engine,voice,idx,first_chunk_ms,full_ms,audio_s,rtf,wav");
    for r in &results {
        println!("{},{},{},{:.1},{:.1},{:.2},{:.3},{}", r.engine, r.voice, r.idx, r.first_chunk_ms, r.full_ms, r.audio_s, r.rtf, r.wav);
    }
    Ok(())
}
