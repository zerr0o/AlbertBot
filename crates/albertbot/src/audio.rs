//! Audio : entrée micro (pré-roll + capture PTT) et sortie haut-parleur (file piper),
//! via cpal. Échantillonnage natif des périphériques ; rééchantillonnage maison
//! (moyenne mobile à la décimation, interpolation linéaire à l'interpolation).
use anyhow::{Context, Result};
use crate::i18n::tr;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use std::time::Instant;

pub(crate) const CUE: u64 = u64::MAX;
pub(crate) const PREVIEW: u64 = u64::MAX - 1;
/// Même bip que l'appui PTT, mais ne retarde pas l'écoute de 650 ms après sa fin.
pub(crate) const WAKE_CUE: u64 = u64::MAX - 2;

pub(crate) enum Stream { Input = 1, Output = 2 }

/// WASAPI quitte la boucle du flux après l’erreur (CPAL 0.15). Les deux
/// indicateurs restent levés jusqu’à l’ouverture d’une nouvelle session.
#[derive(Clone, Default)]
pub(crate) struct StreamFaults(Arc<AtomicU8>);

impl StreamFaults {
    // Pas de verrou, de journalisation ni de texte du pilote dans ce callback.
    pub(crate) fn on_error(&self, stream: Stream, _: cpal::StreamError) {
        self.0.fetch_or(stream as u8, Ordering::Release);
    }

    pub(crate) fn failed(&self) -> bool { self.0.load(Ordering::Acquire) != 0 }

    pub(crate) fn message(&self) -> Option<&'static str> {
        Some(match self.0.load(Ordering::Acquire) {
            0 => return None,
            1 => tr("Micro indisponible. Vérifiez le micro, puis relancez AlbertBot.",
                    "Microphone unavailable. Check your microphone, then restart AlbertBot."),
            2 => tr("Sortie audio indisponible. Vérifiez la sortie, puis relancez AlbertBot.",
                    "Audio output unavailable. Check your output, then restart AlbertBot."),
            _ => tr("Micro et sortie audio indisponibles. Vérifiez les deux, puis relancez AlbertBot.",
                    "Microphone and audio output unavailable. Check both, then restart AlbertBot."),
        })
    }
}

/// Deux jalons logiciels. Aucun des deux ne mesure ce que le casque restitue.
#[derive(Clone, Copy, Default)]
pub(crate) struct SpeechTiming {
    pub queued: Option<Instant>,
    pub callback: Option<Instant>,
}

/// Les repères et les échantillons partagent le verrou existant. Le callback
/// audio ne fait aucune entrée-sortie et ne prend pas de deuxième verrou.
#[derive(Default)]
pub struct Playback {
    pub(crate) faults: StreamFaults,
    pub(crate) chunks: VecDeque<(u64, VecDeque<f32>)>,
    pub(crate) timing: SpeechTiming,
    // Y compris bips et aperçus, même s'ils tiennent entre deux ticks.
    pub(crate) last_output: Option<Instant>,
}

pub type PlaybackQueue = Arc<Mutex<Playback>>;

impl Playback {
    pub(crate) fn push(&mut self, id: u64, samples: VecDeque<f32>) {
        if self.faults.failed() || samples.is_empty() { return; }
        if !matches!(id, CUE | PREVIEW | WAKE_CUE) {
            self.timing.queued.get_or_insert_with(Instant::now);
        }
        self.chunks.push_back((id, samples));
    }

    /// Premier échantillon de voix à au moins -60 dBFS copié vers CPAL.
    /// Exclure les bips, les aperçus et les silences en tête de phrase.
    pub(crate) fn render(&mut self, data: &mut [f32], channels: usize) {
        if self.faults.failed() { data.fill(0.); return; }
        if self.chunks.iter().any(|(id, _)| *id != WAKE_CUE) { self.last_output = Some(Instant::now()); }
        for frame in data.chunks_mut(channels) {
            let sample = loop {
                let Some((id, samples)) = self.chunks.front_mut() else { break 0.0 };
                if let Some(value) = samples.pop_front() {
                    if self.timing.callback.is_none() && !matches!(*id, CUE | PREVIEW | WAKE_CUE)
                        && value.is_finite() && value.abs() >= 0.001
                    {
                        self.timing.callback = Some(Instant::now());
                    }
                    break value;
                }
                self.chunks.pop_front();
            };
            frame.fill(sample);
        }
    }
}

pub struct AudioState {
    pub recording: bool,
    /// Anneau du pré-roll (~0,48 s) : garde le début de l'énoncé avant l'appui PTT.
    pub preroll: VecDeque<f32>,
    pub capture: Vec<f32>,
    pub preroll_cap: usize,
    /// Tampon court, armé uniquement pendant une écoute mains libres affichée.
    pub(crate) hands_free: Option<Vec<f32>>,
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

fn check_format(cfg: &cpal::SupportedStreamConfig, input: bool) -> Result<()> {
    if cfg.sample_format() != cpal::SampleFormat::F32 || cfg.channels() == 0 || cfg.sample_rate().0 == 0 {
        let device = if input { tr("Micro", "Microphone") } else { tr("Sortie audio", "Audio output") };
        anyhow::bail!(crate::tr_fmt!(
            "{device} : format incompatible (f32 requis). Choisissez un autre périphérique par défaut dans les paramètres Son de Windows.",
            "{device}: unsupported format (f32 required). Choose another default device in Windows Sound settings."
        ));
    }
    Ok(())
}

/// Une tentative. En cas d'échec, les flux déjà ouverts sont relâchés avant la reprise.
pub fn start() -> Result<Audio> {
    let host = cpal::default_host();
    let input_error = tr(
        "Micro indisponible. Autorisez les applications de bureau à utiliser le micro et vérifiez l’entrée par défaut dans Windows.",
        "Microphone unavailable. Allow desktop apps to use the microphone and check the default Windows input."
    );
    let output_error = tr(
        "Sortie audio indisponible. Choisissez des haut-parleurs ou un casque par défaut dans les paramètres Son de Windows.",
        "Audio output unavailable. Choose default speakers or headphones in Windows Sound settings."
    );
    let in_dev = host.default_input_device().context(tr(
        "Aucun micro détecté. Branchez un micro et sélectionnez-le comme entrée par défaut dans Windows.",
        "No microphone detected. Connect one and select it as the default Windows input."
    ))?;
    let in_cfg = in_dev.default_input_config().context(input_error)?;
    check_format(&in_cfg, true)?;
    let native_rate = in_cfg.sample_rate().0;

    let out_dev = host.default_output_device().context(tr(
        "Aucune sortie audio détectée. Branchez un casque ou des haut-parleurs et sélectionnez la sortie dans Windows.",
        "No audio output detected. Connect headphones or speakers and select the output in Windows."
    ))?;
    let out_cfg = out_dev.default_output_config().context(output_error)?;
    check_format(&out_cfg, false)?;
    let device_rate = out_cfg.sample_rate().0;

    let state = Arc::new(Mutex::new(AudioState {
        recording: false,
        hands_free: None,
        preroll: VecDeque::new(),
        capture: Vec::new(),
        preroll_cap: (crate::config::get().audio.preroll_s * native_rate as f64) as usize,
    }));

    // Config appareil (peut être stéréo) ; déinterleave manuel dans le callback :
    // moyenne des canaux de chaque trame -> mono. Forcer channels:1 échoue sur ce
    // micro (« stream configuration not supported », mesuré 08/12/2026) et un flux
    // mono écrit dans un buffer stéréo entrelacé donne une voix chipmunk 2x rapide.
    let in_cfg_stream = in_cfg.config();
    let in_stride = in_cfg_stream.channels.max(1) as usize;
    let queue = PlaybackQueue::default();
    let faults = queue.lock().expect("audio").faults.clone();
    let in_stream = in_dev
        .build_input_stream(
            &in_cfg_stream,
            {
                let state = state.clone();
                let faults = faults.clone();
                move |data: &[f32], _: &cpal::InputCallbackInfo| {
                    let mut st = state.lock().expect("audio state mutex");
                    if faults.failed() { return; }
                    for chunk in data.chunks(in_stride) {
                        let m: f32 = chunk.iter().sum::<f32>() / in_stride as f32;
                        if st.recording {
                            st.capture.push(m);
                        } else {
                            if let Some(buf) = &mut st.hands_free {
                                if buf.len() < native_rate as usize / 2 { buf.push(m); }
                            }
                            st.preroll.push_back(m);
                            if st.preroll.len() > st.preroll_cap {
                                st.preroll.pop_front();
                            }
                        }
                    }
                }
            },
            {
                let faults = faults.clone();
                move |err| faults.on_error(Stream::Input, err)
            },
            None,
        )
        .context(input_error)?;

    // Config appareil ; le callback réplique chaque échantillon mono sur tous les
    // canaux de la trame (L/R identiques) -> vitesse et ton justes en stéréo.
    let out_cfg_stream = out_cfg.config();
    let out_stride = out_cfg_stream.channels.max(1) as usize;
    let out_stream = out_dev
        .build_output_stream(
            &out_cfg_stream,
            {
                let queue = queue.clone();
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    queue.lock().expect("queue mutex").render(data, out_stride);
                }
            },
            {
                let faults = faults.clone();
                move |err| faults.on_error(Stream::Output, err)
            },
            None,
        )
        .context(output_error)?;

    in_stream.play().context(input_error)?;
    out_stream.play().context(output_error)?;
    if let Some(message) = faults.message() { anyhow::bail!(message); }

    Ok(Audio {
        state,
        queue,
        native_rate,
        device_rate,
        _in_stream: in_stream,
        _out_stream: out_stream,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::{SampleFormat, SampleRate, SupportedBufferSize, SupportedStreamConfig};

    #[test]
    fn queue_and_callback_are_distinct_even_if_a_short_clip_finishes_between_ticks() {
        let mut q = Playback::default();
        q.push(CUE, vec![0.9].into());
        q.push(PREVIEW, vec![0.7].into());
        q.push(0, VecDeque::new());
        assert!(q.timing.queued.is_none());
        q.push(0, vec![0.0, 0.0001, -0.003].into());
        let queued = q.timing.queued.unwrap();
        q.push(4, vec![0.8].into());
        let mut stereo = [0.0; 8];
        q.render(&mut stereo, 2);
        assert_eq!(stereo, [0.9, 0.9, 0.7, 0.7, 0.0, 0.0, 0.0001, 0.0001]);
        assert!(q.timing.callback.is_none());
        q.render(&mut stereo[..2], 2);
        assert_eq!(stereo[..2], [-0.003, -0.003]);
        let first = q.timing.callback.unwrap();
        q.render(&mut stereo, 2);
        assert_eq!(stereo, [0.8, 0.8, 0., 0., 0., 0., 0., 0.]);
        assert!(q.chunks.is_empty() && first >= queued);
        assert_eq!(q.timing.queued, Some(queued));
        assert_eq!(q.timing.callback, Some(first));
    }

    #[test]
    fn silent_or_cancelled_audio_cannot_create_a_callback_mark() {
        let mut q = Playback::default();
        q.push(0, vec![0., -0.0001].into());
        q.render(&mut [0.; 4], 1);
        assert!(q.timing.queued.is_some() && q.timing.callback.is_none());
        q.push(1, vec![1.].into());
        q.chunks.clear();
        q.render(&mut [0.; 4], 1);
        assert!(q.timing.callback.is_none());
    }

    #[test]
    fn stream_loss_mutes_queued_sound_and_rejects_late_chunks() {
        let mut q = Playback::default();
        q.push(1, vec![0.4].into());
        q.faults.on_error(Stream::Input, cpal::StreamError::DeviceNotAvailable);
        let mut stereo = [1.; 4];
        q.render(&mut stereo, 2);
        assert_eq!(stereo, [0.; 4], "speech still playing after input failure");
        assert!(q.timing.callback.is_none());
        q.chunks.clear();
        for id in [2, PREVIEW, CUE] { q.push(id, vec![0.2].into()); }
        assert!(q.chunks.is_empty(), "late producer refilled a dead queue");
    }

    #[tokio::test]
    async fn stream_loss_is_session_local_and_follows_the_language() {
        use crate::config::{Config, TEST_CONFIG};
        use crate::i18n::Language;
        let faults = StreamFaults::default();
        let other = StreamFaults::default();
        faults.clone().on_error(Stream::Output, cpal::StreamError::DeviceNotAvailable);
        assert_eq!(faults.message().unwrap(), tr(
            "Sortie audio indisponible. Vérifiez la sortie, puis relancez AlbertBot.",
            "Audio output unavailable. Check your output, then restart AlbertBot."));
        faults.on_error(Stream::Input, cpal::StreamError::DeviceNotAvailable);
        faults.on_error(Stream::Input, cpal::StreamError::DeviceNotAvailable);
        for (language, start) in [(Language::Fr, "Micro et sortie audio"), (Language::En, "Microphone and audio output")] {
            TEST_CONFIG.scope(Arc::new(Config { language, ..Default::default() }), async {
                let diag = faults.message().unwrap();
                assert!(diag.starts_with(start) && diag.ends_with("AlbertBot."));
                assert!(diag.chars().count() <= crate::hud::DETAIL_LIMIT);
                assert!(!other.failed() && other.message().is_none());
            }).await;
        }
    }

    #[test]
    fn reject_bad_streams_before_opening_devices() {
        let cfg = |ch, hz, fmt| SupportedStreamConfig::new(ch, SampleRate(hz), SupportedBufferSize::Unknown, fmt);
        for input in [true, false] {
            assert!(check_format(&cfg(2, 48000, SampleFormat::F32), input).is_ok());
            assert!(check_format(&cfg(0, 48000, SampleFormat::F32), input).is_err());
            assert!(check_format(&cfg(1, 0, SampleFormat::F32), input).is_err());
            let err = check_format(&cfg(1, 44100, SampleFormat::I16), input).unwrap_err();
            assert!(err.to_string().contains("Windows") && err.to_string().contains("f32"));
        }
    }
}
