//! Audio : entrée micro (pré-roll + capture PTT) et sortie haut-parleur (file piper),
//! via cpal. Échantillonnage natif des périphériques ; rééchantillonnage maison
//! (moyenne mobile à la décimation, interpolation linéaire à l'interpolation).
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Une entrée de file de lecture : (numéro de requête sidecar, échantillons f32).
pub type PlaybackQueue = Arc<Mutex<VecDeque<(u64, VecDeque<f32>)>>>;

pub struct AudioState {
    pub recording: bool,
    /// Anneau du pré-roll (~0,48 s) : garde le début de l'énoncé avant l'appui PTT.
    pub preroll: VecDeque<f32>,
    pub capture: Vec<f32>,
    pub preroll_cap: usize,
}

pub struct Audio {
    pub state: Arc<Mutex<AudioState>>,
    pub queue: PlaybackQueue,
    pub native_rate: u32,
    pub device_rate: u32,
    _in_stream: cpal::Stream,
    _out_stream: cpal::Stream,
}

/// Rééchantillonnage : moyenne mobile (décimation, from > to) ou interpolation
/// linéaire (interpolation, from < to). ponytail: pas de filtre anti-repli avancé —
/// la moyenne mobile suffit pour la STT ; ajouter un vrai filtre si le WER micro se dégrade.
pub fn resample(src: &[f32], from: u32, to: u32) -> Vec<f32> {
    let n = src.len();
    if n <= 1 || from == to {
        return src.to_vec();
    }
    let r = from as f64 / to as f64; // échantillons source par échantillon de sortie
    let mut out = Vec::new();
    let mut pos = 0.0f64;
    if r >= 1.0 {
        while (pos as usize) < n {
            let s = pos as usize;
            let e = ((pos + r) as usize).min(n);
            let w = &src[s..e.max(s + 1).min(n)];
            out.push(w.iter().sum::<f32>() / w.len() as f32);
            pos += r;
        }
    } else {
        while pos < (n - 1) as f64 {
            let a = pos as usize;
            let b = (a + 1).min(n - 1);
            let f = (pos - a as f64) as f32;
            out.push(src[a] * (1.0 - f) + src[b] * f);
            pos += r;
        }
    }
    out
}

/// Démarre micro + haut-parleur. Erreur = bail (le MVP a besoin des deux).
pub fn start() -> Result<Audio> {
    let host = cpal::default_host();
    let in_dev = host
        .default_input_device()
        .context("aucun périphérique d'entrée (micro) détecté")?;
    let in_cfg = in_dev
        .default_input_config()
        .context("aucune config d'entrée supportée")?;
    anyhow::ensure!(
        in_cfg.sample_format() == cpal::SampleFormat::F32,
        "micro : format f32 attendu, obtenu {:?}",
        in_cfg.sample_format()
    );
    let native_rate = in_cfg.sample_rate().0;
    println!("[audio] micro : {} Hz, f32", native_rate);

    let out_dev = host
        .default_output_device()
        .context("aucun périphérique de sortie détecté")?;
    let out_cfg = out_dev
        .default_output_config()
        .context("aucune config de sortie supportée")?;
    anyhow::ensure!(
        out_cfg.sample_format() == cpal::SampleFormat::F32,
        "sortie : format f32 attendu, obtenu {:?}",
        out_cfg.sample_format()
    );
    let device_rate = out_cfg.sample_rate().0;
    println!("[audio] sortie : {} Hz, f32", device_rate);

    let state = Arc::new(Mutex::new(AudioState {
        recording: false,
        preroll: VecDeque::new(),
        capture: Vec::new(),
        preroll_cap: (crate::config::get().preroll_s * native_rate as f64) as usize,
    }));

    // Config appareil (peut être stéréo) ; déinterleave manuel dans le callback :
    // moyenne des canaux de chaque trame -> mono. Forcer channels:1 échoue sur ce
    // micro (« stream configuration not supported », mesuré 08/12/2026) et un flux
    // mono écrit dans un buffer stéréo entrelacé donne une voix chipmunk 2x rapide.
    let in_cfg_stream = in_cfg.config();
    let in_stride = in_cfg_stream.channels.max(1) as usize;
    println!("[audio] micro : {} Hz, {} canaux appareil -> mono par moyenne de trame", native_rate, in_cfg.channels());
    let in_stream = in_dev
        .build_input_stream(
            &in_cfg_stream,
            {
                let state = state.clone();
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let mut st = state.lock().expect("audio state mutex");
                    for chunk in data.chunks(in_stride) {
                        let m: f32 = chunk.iter().sum::<f32>() / in_stride as f32;
                        if st.recording {
                            st.capture.push(m);
                        } else {
                            st.preroll.push_back(m);
                            if st.preroll.len() > st.preroll_cap {
                                st.preroll.pop_front();
                            }
                        }
                    }
                }
            },
            |err| eprintln!("[audio] erreur micro : {err}"),
            None,
        )
        .context("build_input_stream")?;

    let queue: PlaybackQueue = Arc::new(Mutex::new(VecDeque::new()));
    // Config appareil ; le callback réplique chaque échantillon mono sur tous les
    // canaux de la trame (L/R identiques) -> vitesse et ton justes en stéréo.
    let out_cfg_stream = out_cfg.config();
    let out_stride = out_cfg_stream.channels.max(1) as usize;
    println!("[audio] sortie : {} Hz, {} canaux appareil -> mono répliqué sur chaque trame", device_rate, out_cfg.channels());
    let out_stream = out_dev
        .build_output_stream(
            &out_cfg_stream,
            {
                let queue = queue.clone();
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let mut q = queue.lock().expect("queue mutex");
                    for frame in data.chunks_mut(out_stride) {
                        let v = loop {
                            match q.front_mut() {
                                Some((_, samples)) if !samples.is_empty() => {
                                    break samples.pop_front().unwrap_or(0.0);
                                }
                                Some(_) => {
                                    q.pop_front();
                                }
                                None => break 0.0,
                            }
                        };
                        for slot in frame {
                            *slot = v;
                        }
                    }
                }
            },
            |err| eprintln!("[audio] erreur sortie : {err}"),
            None,
        )
        .context("build_output_stream")?;

    in_stream.play().context("play micro")?;
    out_stream.play().context("play sortie")?;

    Ok(Audio {
        state,
        queue,
        native_rate,
        device_rate,
        _in_stream: in_stream,
        _out_stream: out_stream,
    })
}
