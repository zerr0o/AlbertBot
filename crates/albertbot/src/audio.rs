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

pub(crate) mod input;

pub(crate) const CUE: u64 = u64::MAX;
pub(crate) const PREVIEW: u64 = u64::MAX - 1;
/// Même bip que l'appui PTT, mais ne retarde pas l'écoute de 650 ms après sa fin.
pub(crate) const WAKE_CUE: u64 = u64::MAX - 2;
/// Annonce d'attente : de la parole, mais jamais un jalon de la vraie réponse.
pub(crate) const THINKING: u64 = u64::MAX - 3;

pub(crate) enum Stream { Input = 1, Output = 2 }

/// Une reconnexion bloque immédiatement les accords, comme une panne. Seule
/// une entrée de nouveau alimentée peut lever ce blocage, jamais une panne de sortie.
#[derive(Clone, Default)]
pub(crate) struct StreamFaults(Arc<AtomicU8>);

impl StreamFaults {
    // Pas de verrou, de journalisation ni de texte du pilote dans ce callback.
    pub(crate) fn on_error(&self, stream: Stream, _: cpal::StreamError) {
        self.0.fetch_or(stream as u8, Ordering::Release);
    }

    pub(crate) fn failed(&self) -> bool { self.0.load(Ordering::Acquire) != 0 }

    pub(crate) fn message(&self) -> Option<&'static str> {
        let flags = self.0.load(Ordering::Acquire);
        Some(match flags & (Stream::Input as u8 | Stream::Output as u8) {
            0 if flags == 0 => return None,
            0 => tr("Micro interrompu. Reconnexion automatique… Vérifiez l’entrée par défaut de Windows.",
                    "Microphone interrupted. Reconnecting… Check your default Windows input."),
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
    last_voice: Option<Instant>,
    // Garder le segment en tête pendant la marge de sortie : playing(), wake_pending()
    // et l’aperçu voient la fin réelle, même si le dernier échantillon a déjà été copié.
    tail_frames: usize,
    remaining: usize,
}

pub type PlaybackQueue = Arc<Mutex<Playback>>;

impl Playback {
    pub(crate) fn at_rate(rate: u32) -> Self {
        // 200 ms en trames mono ou stéréo, sans temporisation sur le thread audio.
        Self { tail_frames: (rate as usize).div_ceil(5), ..Self::default() }
    }

    pub(crate) fn push(&mut self, id: u64, samples: VecDeque<f32>) {
        if self.faults.failed() || samples.is_empty() { return; }
        if !matches!(id, CUE | PREVIEW | WAKE_CUE | THINKING) {
            self.timing.queued.get_or_insert_with(Instant::now);
        }
        if self.chunks.is_empty() { self.last_voice = None; }
        self.chunks.push_back((id, samples));
    }

    /// Seulement la parole déjà rendue, jamais la synthèse, le silence initial
    /// ou un bip. La marge de 200 ms couvre les fins de blocs de la même voix.
    pub(crate) fn speaking(&self) -> bool {
        !self.faults.failed() && self.chunks.front().is_some_and(|(id, _)| !matches!(*id, CUE | WAKE_CUE))
            && self.last_voice.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(250))
    }

    /// Premier échantillon de voix à au moins -60 dBFS copié vers CPAL.
    /// Exclure les bips, les aperçus et les silences en tête de phrase.
    pub(crate) fn render(&mut self, data: &mut [f32], channels: usize) {
        if self.faults.failed() { data.fill(0.); return; }
        let mut output = false;
        let mut voice = false;
        for frame in data.chunks_mut(channels) {
            let sample = loop {
                let Some((id, samples)) = self.chunks.front_mut() else { break 0.0 };
                if let Some(value) = samples.pop_front() {
                    output |= *id != WAKE_CUE;
                    if samples.is_empty() { self.remaining = self.tail_frames; }
                    if !matches!(*id, CUE | WAKE_CUE) && value.is_finite() && value.abs() >= 0.001 {
                        voice = true;
                        if self.timing.callback.is_none() && !matches!(*id, PREVIEW | THINKING) {
                            self.timing.callback = Some(Instant::now());
                        }
                    }
                    break value;
                }
                let id = *id;
                // Les blocs PCM successifs d’une même synthèse restent contigus, même
                // quand le bloc suivant arrive pendant les 200 ms. Chaque bip est distinct.
                let more = !matches!(id, CUE | WAKE_CUE) && self.chunks.get(1).is_some_and(|(next, _)| *next == id);
                if !more && self.remaining > 0 {
                    self.remaining -= 1;
                    if self.remaining == 0 { self.chunks.pop_front(); }
                    break 0.;
                }
                self.chunks.pop_front();
            };
            frame.fill(sample);
        }
        // La protection anti-écho court dès la fin du son, pas après le silence ajouté.
        if output { self.last_output = Some(Instant::now()); }
        if voice { self.last_voice = self.last_output; }
    }
}

#[derive(Default)]
pub struct AudioState {
    pub(crate) mic: Option<input::Mic>,
    pub recording: bool,
    /// Anneau du pré-roll (désactivé par défaut) : garde le début de l'énoncé avant l'appui PTT.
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
    #[cfg(not(test))]
    _duck: Option<crate::sysaudio::duck::Duck>,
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
    let output_error = tr(
        "Sortie audio indisponible. Choisissez des haut-parleurs ou un casque par défaut dans les paramètres Son de Windows.",
        "Audio output unavailable. Choose default speakers or headphones in Windows Sound settings."
    );
    let out_dev = host.default_output_device().context(tr(
        "Aucune sortie audio détectée. Branchez un casque ou des haut-parleurs et sélectionnez la sortie dans Windows.",
        "No audio output detected. Connect headphones or speakers and select the output in Windows."
    ))?;
    let out_cfg = out_dev.default_output_config().context(output_error)?;
    check_format(&out_cfg, false)?;
    let device_rate = out_cfg.sample_rate().0;

    let state = Arc::new(Mutex::new(AudioState::default()));
    let queue = Arc::new(Mutex::new(Playback::at_rate(device_rate)));
    let faults = queue.lock().expect("audio").faults.clone();
    let native_rate = input::start(&state, faults.clone())?;
    state.lock().expect("audio").preroll_cap = (crate::config::get().audio.preroll_s * native_rate as f64) as usize;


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

    out_stream.play().context(output_error)?;
    if let Some(message) = faults.message() { anyhow::bail!(message); }

    Ok(Audio {
        #[cfg(not(test))]
        _duck: crate::sysaudio::duck::Duck::start(queue.clone()),
        state,
        queue,
        native_rate,
        device_rate,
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
    fn duck_only_rendered_voice_and_release_on_end_interrupt_or_fault() {
        for id in [CUE, WAKE_CUE, THINKING, PREVIEW, 1] {
            let mut queue = Playback::at_rate(16_000);
            queue.push(id, vec![0., 0.1, 0.2].into());
            assert!(!queue.speaking());
            queue.render(&mut [0.], 1);
            assert!(!queue.speaking());
            queue.render(&mut [0.; 2], 1);
            assert_eq!(queue.speaking(), !matches!(id, CUE | WAKE_CUE));
            queue.render(&mut [0.; 3200], 1);
            assert!(!queue.speaking());
        }
        let mut queue = Playback::at_rate(48_000);
        queue.push(1, vec![0.4; 32].into());
        queue.render(&mut [0.; 8], 1);
        assert!(queue.speaking());
        queue.chunks.clear();
        assert!(!queue.speaking());
        queue.push(2, vec![0.4; 32].into());
        queue.render(&mut [0.; 8], 1);
        queue.faults.on_error(Stream::Output, cpal::StreamError::DeviceNotAvailable);
        assert!(!queue.speaking());
    }

    #[test]
    fn final_200_ms_separate_outputs_but_not_streamed_speech() {
        for rate in [16_000, 44_100, 48_000] {
            for id in [CUE, WAKE_CUE, THINKING, PREVIEW, 3] {
                let mut q = Playback::at_rate(rate);
                q.push(id, vec![0.4, 0.6].into());
                q.push(7, vec![0.9].into());
                let mut stereo = vec![1.; (2 + rate as usize / 5) * 2];
                q.render(&mut stereo[..6], 2);
                let heard = q.last_output;
                q.render(&mut stereo[6..], 2);
                assert_eq!(&stereo[..4], &[0.4, 0.4, 0.6, 0.6]);
                assert!(stereo[4..].iter().all(|v| *v == 0.));
                assert_eq!(q.last_output, heard);
                assert_eq!(q.timing.callback.is_some(), id == 3);
                q.render(&mut stereo[..2], 2);
                assert_eq!(stereo[..2], [0.9, 0.9]);
                q.render(&mut stereo[4..], 2);
                assert!(q.chunks.is_empty());
            }
        }
        let mut q = Playback::at_rate(48_000);
        for value in [0.2, 0.3] { q.push(THINKING, vec![value].into()); }
        let mut data = [1.; 3];
        q.render(&mut data, 1);
        assert_eq!(data, [0.2, 0.3, 0.]);
        q.push(THINKING, vec![0.4].into());
        q.render(&mut data, 1);
        assert_eq!(data, [0.4, 0., 0.]);
    }

    #[test]
    fn an_announcement_plays_first_without_marking_the_answer() {
        let mut q = Playback::default();
        q.push(THINKING, vec![0.5].into());
        let mut out = [0.0; 2];
        q.render(&mut out, 1);
        assert_eq!(out, [0.5, 0.0]);
        assert!(q.timing.queued.is_none() && q.timing.callback.is_none() && q.last_output.is_some());
        q.push(CUE, vec![0.9].into());
        q.push(THINKING, vec![0.6].into());
        q.push(3, vec![0.7].into());
        let ids: Vec<u64> = q.chunks.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [CUE, THINKING, 3]);
        assert!(q.timing.queued.is_some());
        q.render(&mut out, 1);
        assert_eq!(out, [0.9, 0.6]);
        assert!(q.timing.callback.is_none());
        // Le bloc terminé est retiré à la demande d’échantillon suivante.
        q.render(&mut out, 1);
        assert_eq!(out, [0.7, 0.0]);
        assert!(q.timing.callback.is_some() && q.chunks.is_empty());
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
