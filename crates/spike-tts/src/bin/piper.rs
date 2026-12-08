//! Piper (piper-rs) TTS bench: first-chunk latency, RTF, WAV samples.
//! Usage: bench-piper --model-dir <dir> --voice <fr_FR-siwis-medium> [--speaker <id>] [--out <dir>]
use anyhow::{Context, Result};
use piper_rs::Piper;
use spike_tts::{
    SynthResult, Timer, duration_s, f32_to_i16, first_clause, load_test_sentences,
    save_results, strip_multi_char_phonemes, write_wav_i16,
};
use std::path::PathBuf;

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
    let model_dir = PathBuf::from(arg("--model-dir", r"E:\Documents\GitHub\AlbertBot\models\piper"));
    let voice = arg("--voice", "fr_FR-siwis-medium");
    let speaker: Option<i64> = arg("--speaker", "").parse().ok();
    // short voice tag for file naming, e.g. fr_FR-siwis-medium -> siwis
    let vshort: Vec<&str> = voice.split('-').collect();
    let vtag = if vshort.len() >= 2 { vshort[1] } else { &voice };
    let out_dir = PathBuf::from(arg("--out", r"E:\Documents\GitHub\AlbertBot\crates\spike-tts\samples"));
    std::fs::create_dir_all(&out_dir)?;

    let onnx = model_dir.join(format!("{voice}.onnx"));
    let config_orig = model_dir.join(format!("{voice}.onnx.json"));
    if !onnx.exists() || !config_orig.exists() {
        anyhow::bail!("missing model/config: {} / {}", onnx.display(), config_orig.display());
    }

    // piper-rs 0.2 cannot deserialize multi-codepoint phoneme keys; strip them
    // into a temp config (French espeak output does not use English diphthongs).
    let config_tmp = out_dir.join(format!("{voice}.onnx.filtered.json"));
    let dropped = strip_multi_char_phonemes(&config_orig, &config_tmp)?;
    if dropped > 0 {
        eprintln!("[piper] stripped {dropped} multi-codepoint phoneme keys -> {}", config_tmp.display());
    }

    // Model load time (one-time cost, relevant for cold-start).
    let t_load = Timer::start();
    let mut piper = Piper::new(&onnx, &config_tmp).context("load piper model")?;
    let load_ms = t_load.elapsed_ms();
    eprintln!("[piper] model loaded in {load_ms:.1} ms ({})", onnx.display());

    // Warmup: triggers lazy espeak-ng init (first phonemization is slow). Not measured.
    let t_warm = Timer::start();
    let _ = piper.create("bonjour", false, speaker, None, None, None);
    let espeak_init_ms = t_warm.elapsed_ms();
    eprintln!("[piper] espeak warmup (incl. lazy init) in {espeak_init_ms:.1} ms");

    let sentences = load_test_sentences();
    let mut results: Vec<SynthResult> = Vec::new();

    for (idx, text) in &sentences {
        let fc = first_clause(text);

        // First-chunk latency: synthesize just the first clause.
        let t1 = Timer::start();
        let (fc_samples, sr_fc) = piper
            .create(&fc, false, speaker, None, None, None)
            .with_context(|| format!("piper create first_clause #{idx}"))?;
        let first_chunk_ms = t1.elapsed_ms();
        let fc_dur = duration_s(&f32_to_i16(&fc_samples), sr_fc);

        // Full sentence synthesis + WAV.
        let t2 = Timer::start();
        let (samples, sr2) = piper
            .create(text, false, speaker, None, None, None)
            .with_context(|| format!("piper create full #{idx}"))?;
        let full_ms = t2.elapsed_ms();
        let sr = if sr2 != 0 { sr2 } else { sr_fc };

        let wav_name = format!("piper_{vtag}_phrase{idx}.wav");
        let wav_path = out_dir.join(&wav_name);
        let i16 = f32_to_i16(&samples);
        write_wav_i16(&wav_path, &i16, sr)?;
        let audio_s = duration_s(&i16, sr);

        results.push(SynthResult {
            engine: format!("piper-rs/{vtag}"),
            voice: voice.clone(),
            idx: *idx,
            text: text.clone(),
            first_clause: fc,
            first_chunk_ms,
            full_ms,
            audio_s,
            rtf: if audio_s > 0.0 { full_ms / (audio_s * 1000.0) } else { f64::NAN },
            sample_rate: sr,
            wav: wav_name,
        });
        eprintln!(
            "[piper] #{idx} first_chunk={first_chunk_ms:.1}ms (fc_audio={fc_dur:.2}s) full={full_ms:.1}ms audio={audio_s:.2}s rtf={:.3}",
            results.last().unwrap().rtf
        );
    }

    let meta = serde_json::json!({
        "engine": "piper-rs",
        "voice": voice,
        "speaker": speaker,
        "model_load_ms": load_ms,
        "espeak_init_ms": espeak_init_ms,
        "phoneme_keys_stripped": dropped,
        "sample_rate": results.first().map(|r| r.sample_rate),
    });
    let res_path = out_dir.join(format!("piper_{voice}.json"));
    save_results(&res_path, &results, meta)?;
    eprintln!("[piper] wrote {}", res_path.display());

    println!("engine,voice,idx,first_chunk_ms,full_ms,audio_s,rtf,wav");
    for r in &results {
        println!("{},{},{},{:.1},{:.1},{:.2},{:.3},{}", r.engine, r.voice, r.idx, r.first_chunk_ms, r.full_ms, r.audio_s, r.rtf, r.wav);
    }
    Ok(())
}
