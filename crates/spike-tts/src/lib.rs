//! Shared helpers for the TTS spike: test sentences, clause chunking, WAV
//! writing, timing and result serialisation. Engine-agnostic on purpose so the
//! same metrics apply across piper-rs, sherpa-onnx and the SAPI baseline.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

/// Repo-root test sentences (spikes/audio/sentences.json).
pub const SENTENCES_PATH: &str = "E:/Documents/GitHub/AlbertBot/spikes/audio/sentences.json";

/// Indices into sentences.json used for synthesis: 4 short + 1 long.
pub const TEST_INDICES: [usize; 5] = [0, 8, 16, 5, 18];

pub fn load_test_sentences() -> Vec<(usize, String)> {
    let raw = fs::read_to_string(SENTENCES_PATH).expect("read sentences.json");
    let all: Vec<String> = serde_json::from_str(&raw).expect("parse sentences.json");
    TEST_INDICES.iter().map(|&i| (i, all[i].clone())).collect()
}

/// First clause of a sentence: cut at the first comma/semicolon/colon that occurs
/// within the first 12 words, else at the end of the 10th word. Mirrors the PLAN
/// chunker (virgule ou 8-12 mots). Used as the first-chunk latency proxy.
pub fn first_clause(text: &str) -> String {
    let mut wc = 0usize;
    let mut end = text.len();
    let mut prev_was_space = true;
    for (ci, ch) in text.char_indices() {
        if ch.is_whitespace() {
            prev_was_space = true;
            continue;
        }
        if prev_was_space {
            wc += 1;
            prev_was_space = false;
        }
        if ch == ',' || ch == ';' || ch == ':' {
            end = ci + ch.len_utf8();
            break;
        }
        if wc >= 10 {
            // cut at the end of the current (10th) word, not mid-word
            let bytes = text.as_bytes();
            let mut e = ci + ch.len_utf8();
            while e < bytes.len() && !bytes[e].is_ascii_whitespace() {
                e += 1;
            }
            end = e;
            break;
        }
    }
    let mut out = text[..end].trim().to_string();
    while out.ends_with([',', ';', ':']) {
        out.pop();
    }
    out.trim().to_string()
}

/// Monotonic timer helper.
pub struct Timer {
    start: Instant,
}
impl Timer {
    pub fn start() -> Self {
        Self { start: Instant::now() }
    }
    pub fn elapsed_ms(&self) -> f64 {
        self.start.elapsed().as_secs_f64() * 1000.0
    }
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }
}

/// Write mono 16-bit PCM WAV.
pub fn write_wav_i16<P: AsRef<Path>>(path: P, samples: &[i16], sample_rate: u32) -> std::io::Result<u64> {
    let mut w = fs::File::create(path)?;
    let data_len = (samples.len() * 2) as u32;
    let byte_rate = sample_rate * 2; // mono * 16-bit
    w.write_all(b"RIFF")?;
    w.write_all(&(36 + data_len).to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // PCM
    w.write_all(&1u16.to_le_bytes())?; // mono
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&2u16.to_le_bytes())?; // block align
    w.write_all(&16u16.to_le_bytes())?; // bits
    w.write_all(b"data")?;
    w.write_all(&data_len.to_le_bytes())?;
    for &s in samples {
        w.write_all(&s.to_le_bytes())?;
    }
    w.flush()?;
    Ok(data_len as u64)
}

/// Convert f32 [-1,1] samples to i16 PCM.
pub fn f32_to_i16(samples: &[f32]) -> Vec<i16> {
    samples.iter().map(|&s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect()
}

/// Audio duration in seconds for i16 mono samples.
pub fn duration_s(samples: &[i16], sample_rate: u32) -> f64 {
    samples.len() as f64 / sample_rate as f64
}


/// Piper (.onnx.json) phoneme_id_map keys are phoneme tokens. piper-rs 0.2 models
/// them as `HashMap<char, _>`, which fails to deserialize multi-codepoint keys
/// (e.g. English diphthongs "aɪ", "eɪ"). French espeak output does not use those,
/// so we drop multi-codepoint keys into a temp config (returns count dropped).
pub fn strip_multi_char_phonemes(config_path: &Path, out_path: &Path) -> std::io::Result<usize> {
    let raw = fs::read_to_string(config_path)?;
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
    fs::write(out_path, serde_json::to_string_pretty(&v)?)?;
    Ok(dropped)
}

/// One measured synthesis result.
#[derive(serde::Serialize, Clone)]
pub struct SynthResult {
    pub engine: String,
    pub voice: String,
    pub idx: usize,
    pub text: String,
    pub first_clause: String,
    /// ms to synthesize the first clause (first-chunk latency proxy)
    pub first_chunk_ms: f64,
    /// ms to synthesize the full sentence
    pub full_ms: f64,
    /// audio duration of the full sentence (s)
    pub audio_s: f64,
    /// real-time factor = full_ms / (audio_s*1000); <1 means faster than real-time
    pub rtf: f64,
    pub sample_rate: u32,
    pub wav: String,
}

pub fn save_results<P: AsRef<Path>>(path: P, results: &[SynthResult], meta: serde_json::Value) -> std::io::Result<()> {
    let out = serde_json::json!({ "meta": meta, "results": results });
    fs::write(path, serde_json::to_string_pretty(&out)?)?;
    Ok(())
}
