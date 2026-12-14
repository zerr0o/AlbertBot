//! Segmentation locale d'énoncés pour le mode mains libres : reçoit des blocs
//! mono f32 natifs (~50 ms) et rend une phrase complète en 16 kHz après
//! 500 ms de silence (240 ms pour le mot de réveil seul). Une demande ou une
//! réponse peut durer 60 s ; chaque bloc ne relit que la fin du tampon.

use crate::audio::resample;
use crate::speech::{FRAME_MS, frame_peak, has_speech, phrase_ended, request_ended, voiced_ms};
use std::collections::VecDeque;

const END_SILENCE_MS: u64 = 500;
const WAKE_SILENCE_MS: u64 = 240;
/// Silence gardé en fin de segment (le reste du silence final est coupé).
const KEEP_TAIL_MS: usize = 200;
/// Pré-roll : sert aussi de fenêtre de détection du début de parole.
const PREROLL_MS: usize = 300;
/// En dessous, ce n'était qu'un bruit (clavier, choc) : rien à transcrire.
const MIN_VOICE_MS: usize = 250;
/// Le bip de 90 ms touche au plus 6 trames de 20 ms, même à cheval sur
/// deux blocs. Exiger 7 trames audibles, sans jeter le début d’un « oui ».
const MIN_AUDIBLE_MS: usize = 140;
/// Mot de réveil : « Albert » seul, court.
const WAKE_MAX_MS: usize = 2_000;
/// Demande ou réponse : ne pas décompter le pré-roll ni le silence final.
const MAX_MS: usize = 60_000 + PREROLL_MS + END_SILENCE_MS as usize;
/// Fenêtre glissante pour attendre le retour du silence après un dépassement.
const SKIP_WINDOW_MS: usize = 2_000;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind { Wake, Request, Reply }

pub(super) enum Segment {
    Waiting,
    /// Énoncé complet, mono 16 kHz.
    Speech(Vec<f32>),
    /// Abandon : bruit persistant, réveil trop long ou flux invalide.
    Discard,
    /// Demande ou réponse sans fin après `MAX_MS` : abandonnée, rien n'est
    /// transcrit ; la suite est ignorée jusqu'au retour du silence.
    TooLong,
}

#[derive(Default)]
pub(super) struct Utterance {
    rate: u32,
    /// Pré-roll au repos, fenêtre de retour au silence pendant `skipping`.
    window: VecDeque<f32>,
    /// Énoncé en cours (fréquence native).
    buf: Vec<f32>,
    speaking: bool,
    /// Dépassement de durée : on ignore tout jusqu'au retour du silence.
    skipping: bool,
    /// Dernier bloc reçu en mode réveil : rien à montrer en direct.
    wake: bool,
    /// Niveau de trame maximal de `buf[..scanned]` (trames complètes).
    peak: f32,
    scanned: usize,
}

fn ms(rate: u32, ms: usize) -> usize {
    rate as usize * ms / 1000
}

impl Utterance {
    /// Vrai dès que de la parole est en cours de capture.
    pub(super) fn active(&self) -> bool {
        self.speaking
    }

    /// Audio de la demande ou de la réponse en cours (fréquence native), pour
    /// une transcription provisoire. Vide au repos, pendant un dépassement et
    /// en attente du mot de réveil.
    pub(super) fn live_samples(&self) -> &[f32] {
        if self.speaking && !self.wake { &self.buf } else { &[] }
    }

    pub(super) fn feed(&mut self, samples: &[f32], rate: u32, kind: Kind) -> Segment {
        let wake = kind == Kind::Wake;
        self.wake = wake;
        let silence = if wake { WAKE_SILENCE_MS } else { END_SILENCE_MS };
        if rate == 0 || samples.iter().any(|s| !s.is_finite()) {
            *self = Self::default();
            return Segment::Discard;
        }
        if rate != self.rate {
            let was = self.speaking || self.skipping;
            *self = Self { rate, wake, ..Self::default() };
            if was {
                return Segment::Discard;
            }
        }
        if self.speaking {
            self.buf.extend_from_slice(samples);
            let ended = if wake {
                phrase_ended(&self.buf, rate, silence)
            } else {
                // Ne mesurer que les nouvelles trames complètes et le silence final.
                let frame = ms(rate, FRAME_MS).max(1);
                let end = self.buf.len() / frame * frame;
                self.peak = self.peak.max(frame_peak(&self.buf[self.scanned..end], rate));
                self.scanned = end;
                request_ended(&self.buf, rate, silence, self.peak)
            };
            if self.buf.len() >= ms(rate, silence as usize) && ended {
                self.speaking = false;
                (self.peak, self.scanned) = (0.0, 0);
                let mut buf = std::mem::take(&mut self.buf);
                let voice = buf.len().saturating_sub(ms(rate, silence as usize));
                // Un « oui » immédiat, sans pré-roll, peut durer moins de 250 ms.
                let min_voice = if kind == Kind::Reply { 150 } else { MIN_VOICE_MS };
                let speech = &buf[..voice];
                let audible = if wake { has_speech(speech, rate) } else { voiced_ms(speech, rate) >= MIN_AUDIBLE_MS };
                if voice < ms(rate, min_voice) || !audible {
                    return Segment::Waiting;
                }
                buf.truncate(voice + ms(rate, KEEP_TAIL_MS));
                return Segment::Speech(resample(&buf, rate, 16_000));
            }
            if self.buf.len() > ms(rate, if wake { WAKE_MAX_MS } else { MAX_MS }) {
                self.speaking = false;
                self.skipping = true;
                self.buf = Vec::new();
                (self.peak, self.scanned) = (0.0, 0);
                return if wake { Segment::Discard } else { Segment::TooLong };
            }
            return Segment::Waiting;
        }
        // Repos ou dépassement : seule une fenêtre bornée est analysée.
        self.window.extend(samples);
        let cap = ms(rate, if self.skipping { SKIP_WINDOW_MS } else { PREROLL_MS });
        let excess = self.window.len().saturating_sub(cap);
        self.window.drain(..excess);
        let w = self.window.make_contiguous();
        if self.skipping {
            if phrase_ended(w, rate, END_SILENCE_MS) {
                self.skipping = false;
                self.window.clear();
            }
        } else if has_speech(w, rate) {
            self.speaking = true;
            self.buf = self.window.drain(..).collect();
        }
        Segment::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn voice(ms_: usize) -> Vec<f32> {
        (0..ms(RATE, ms_)).map(|i| 0.3 * (i as f32 * 0.03).sin()).collect()
    }

    fn silence(ms_: usize) -> Vec<f32> {
        vec![0.0; ms(RATE, ms_)]
    }

    /// Envoie le signal par blocs de 50 ms et collecte les résultats non vides.
    fn run(u: &mut Utterance, signal: &[f32]) -> Vec<Segment> {
        signal.chunks(ms(RATE, 50)).map(|b| u.feed(b, RATE, Kind::Request)).filter(|s| !matches!(s, Segment::Waiting)).collect()
    }

    #[test]
    fn phrase_after_silence_is_cut_and_resampled() {
        let mut u = Utterance::default();
        assert!(run(&mut u, &silence(2_000)).is_empty());
        assert!(!u.active());
        assert!(run(&mut u, &voice(1_000)).is_empty());
        assert!(u.active());
        let out = run(&mut u, &silence(1_000));
        assert!(!u.active());
        let [Segment::Speech(s)] = &out[..] else { panic!("une seule phrase attendue") };
        // ~1 s de voix + pré-roll + 200 ms de fin, en 16 kHz.
        assert!((16_000..=16_000 * 3 / 2).contains(&s.len()), "{}", s.len());
    }

    #[test]
    fn wake_is_short_and_request_stops_at_half_a_second_not_before() {
        let mut u = Utterance::default();
        for chunk in voice(500).chunks(ms(RATE, 50)) {
            assert!(matches!(u.feed(chunk, RATE, Kind::Wake), Segment::Waiting));
        }
        assert!(matches!(u.feed(&silence(200), RATE, Kind::Wake), Segment::Waiting));
        assert!(matches!(u.feed(&silence(50), RATE, Kind::Wake), Segment::Speech(_)));
        assert!(run(&mut u, &voice(600)).is_empty());
        assert!(run(&mut u, &silence(450)).is_empty());
        assert!(matches!(run(&mut u, &silence(50)).as_slice(), [Segment::Speech(_)]));
    }

    #[test]
    fn fast_reply_still_needs_half_a_second_of_silence_and_a_click_is_not_a_reply() {
        let mut u = Utterance::default();
        for block in voice(200).chunks(ms(RATE, 50)) {
            assert!(matches!(u.feed(block, RATE, Kind::Reply), Segment::Waiting));
        }
        assert!(matches!(u.feed(&silence(450), RATE, Kind::Reply), Segment::Waiting));
        assert!(matches!(u.feed(&silence(50), RATE, Kind::Reply), Segment::Speech(_)));
        assert!(matches!(u.feed(&voice(10), RATE, Kind::Reply), Segment::Waiting));
        assert!(matches!(u.feed(&silence(500), RATE, Kind::Reply), Segment::Waiting));
    }

    #[tokio::test]
    async fn delayed_wake_beep_alone_is_not_the_request_even_with_preroll() {
        let queue = crate::audio::PlaybackQueue::default();
        let speaker = crate::voice::Voice::new(queue.clone(), RATE, tokio::runtime::Handle::current());
        speaker.wake_cue();
        let mut echo = silence(950);
        queue.lock().unwrap().render(&mut echo[ms(RATE, 200)..], 1);
        assert!(has_speech(&echo, RATE)); // le seul test anti-clic ne suffit pas
        for kind in [Kind::Request, Kind::Reply] {
            let mut u = Utterance::default();
            for block in echo.chunks(ms(RATE, 50)) {
                assert!(matches!(u.feed(block, RATE, kind), Segment::Waiting), "bip pris pour une phrase");
            }
            assert!(!u.active());
            let mut real = voice(400);
            real.extend(silence(500));
            assert!(matches!(&run(&mut u, &real)[..], [Segment::Speech(_)]));
        }
    }

    #[test]
    fn softer_continuous_speech_after_a_loud_onset_is_not_silence() {
        let mut u = Utterance::default();
        let mut phrase = voice(400);
        let softer: Vec<_> = voice(800).into_iter().map(|s| s / 15.).collect();
        assert!(has_speech(&softer, RATE));
        phrase.extend(softer);
        assert!(run(&mut u, &phrase).is_empty(), "coupure au changement de niveau");
        assert!(run(&mut u, &silence(450)).is_empty());
        assert!(matches!(run(&mut u, &silence(50)).as_slice(), [Segment::Speech(_)]));
    }

    #[test]
    fn clicks_and_silence_give_nothing() {
        let mut u = Utterance::default();
        let mut sig = Vec::new();
        for _ in 0..5 {
            sig.extend(vec![0.5; ms(RATE, 5)]);
            sig.extend(silence(400));
        }
        assert!(run(&mut u, &sig).is_empty());
        assert!(!u.active());
    }

    /// Phrase longue entière : un seul segment, sans coupure ni plafond à 12 s.
    fn long_request(secs: usize, kind: Kind) {
        let mut u = Utterance::default();
        u.feed(&silence(500), RATE, kind);
        let mut out = Vec::new();
        for b in voice(secs * 1_000).chunks(ms(RATE, 50)) {
            out.push(u.feed(b, RATE, kind));
        }
        assert!(out.iter().all(|s| matches!(s, Segment::Waiting)));
        assert!(u.active() && u.live_samples().len() >= ms(RATE, secs * 1_000));
        for b in silence(500).chunks(ms(RATE, 50)) { out.push(u.feed(b, RATE, kind)); }
        let [Segment::Speech(s)] = &out[out.len() - 1..] else { panic!("fin non détectée à 500 ms") };
        // Voix + pré-roll (≤ 300 ms) + 200 ms gardés, en 16 kHz.
        assert!((16 * secs * 1_000..=16 * (secs * 1_000 + 500)).contains(&s.len()), "{}", s.len());
        assert!(!u.active() && u.live_samples().is_empty());
    }

    #[test]
    fn twenty_seconds_request_is_one_segment() {
        long_request(20, Kind::Request);
    }

    #[test]
    fn sixty_seconds_request_or_reply_is_one_segment() {
        long_request(60, Kind::Request);
        long_request(60, Kind::Reply);
    }

    #[test]
    fn long_request_softer_after_a_loud_onset_still_ends_on_silence_only() {
        let mut u = Utterance::default();
        let mut phrase = voice(1_000);
        phrase.extend(voice(40_000).into_iter().map(|s| s / 15.));
        assert!(run(&mut u, &phrase).is_empty(), "coupure dans la partie plus basse");
        assert!(run(&mut u, &silence(450)).is_empty());
        assert!(matches!(run(&mut u, &silence(50)).as_slice(), [Segment::Speech(_)]));
    }

    #[test]
    fn too_long_is_reported_then_skipped_until_silence() {
        let mut u = Utterance::default();
        let out = run(&mut u, &voice(MAX_MS + 1_000));
        assert!(matches!(&out[..], [Segment::TooLong]));
        assert!(!u.active() && u.live_samples().is_empty());
        // La fin isolée n'est jamais envoyée ; le retour du silence réarme.
        assert!(run(&mut u, &voice(3_000)).is_empty());
        assert!(u.live_samples().is_empty());
        assert!(run(&mut u, &silence(1_000)).is_empty());
        let mut next = voice(800);
        next.extend(silence(1_000));
        assert!(matches!(&run(&mut u, &next)[..], [Segment::Speech(_)]));
    }

    #[test]
    fn wake_stays_short_and_is_never_shown_live() {
        let mut u = Utterance::default();
        let out: Vec<_> = voice(2_500).chunks(ms(RATE, 50)).map(|b| u.feed(b, RATE, Kind::Wake))
            .filter(|s| !matches!(s, Segment::Waiting)).collect();
        assert!(matches!(&out[..], [Segment::Discard]));
        let mut u = Utterance::default();
        u.feed(&voice(500), RATE, Kind::Wake);
        assert!(u.active() && u.live_samples().is_empty());
        u.feed(&voice(50), RATE, Kind::Request);
        assert!(!u.live_samples().is_empty());
    }

    #[test]
    fn invalid_stream_is_discarded() {
        let mut u = Utterance::default();
        run(&mut u, &voice(500));
        assert!(u.active());
        assert!(matches!(u.feed(&[f32::NAN], RATE, Kind::Request), Segment::Discard));
        assert!(!u.active());
        assert!(matches!(u.feed(&[0.0; 10], 0, Kind::Request), Segment::Discard));
        run(&mut u, &voice(500));
        assert!(matches!(u.feed(&voice(50), 16_000, Kind::Request), Segment::Discard));
    }
}
