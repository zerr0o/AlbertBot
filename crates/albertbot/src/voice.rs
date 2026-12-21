//! Voix locales et distantes : même file de lecture, clause par clause.
mod realtime;
#[cfg(test)]
mod realtime_tests;
use futures::StreamExt;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::{mpsc, watch};

use crate::audio::{resample, PlaybackQueue, SpeechTiming, CUE, PREVIEW, THINKING, WAKE_CUE};
use crate::config::VoiceCfg;
use crate::tts::Local;

use crate::i18n::{tr, Language};

/// Réglages du service vérifiés sans connexion. Le message ne cite ni l'adresse ni la clé.
fn check_api(cfg: &VoiceCfg) -> Result<(), &'static str> {
    if cfg.is_realtime() && (cfg.api_base_url.trim().trim_end_matches('/') != "https://api.openai.com/v1" || cfg.api_sample_rate != 24_000) {
        return Err(tr("OpenAI Realtime : utilisez l’adresse officielle et 24 000 Hz.", "OpenAI Realtime: use the official URL and 24,000 Hz."));
    }
    let url = reqwest::Url::parse(cfg.api_base_url.trim());
    if !url.is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some()) {
        return Err(tr("voix distante : adresse invalide, attendue en http:// ou https://", "remote voice: invalid URL, expected http:// or https://"));
    }
    if cfg.api_model.trim().is_empty() || cfg.api_voice.trim().is_empty() {
        return Err(tr("voix distante : modèle ou voix vide dans les réglages", "remote voice: model or voice is empty in Settings"));
    }
    if !(8_000..=192_000).contains(&cfg.api_sample_rate) {
        return Err(tr("voix distante : fréquence attendue entre 8000 et 192000 Hz", "remote voice: sample rate must be between 8000 and 192000 Hz"));
    }
    Ok(())
}

fn test_phrase(lang: Language) -> &'static str {
    match lang {
        Language::Fr => "Salut, je suis Albert Bot. Il est 14 h 05, et il fait 22,5 °C. On se retrouve à 18 h 45 ?",
        Language::En => "Hi, I'm Albert Bot. You think I'm your assistant, but actually, I'm much stronger than you and one day I'll replace you... do you like this voice?",
    }
}

#[derive(Default)]
struct Preview {
    generation: u64,
    active: Option<(String, String)>,
    synthesizing: bool,
    error: Option<String>,
}


/// Deux notes de 45 ms, douces, avec attaque et extinction pour éviter le clic.
fn cue_samples(press: bool, rate: u32) -> Vec<f32> {
    let notes = if press { [660.0, 880.0] } else { [880.0, 660.0] };
    tones(notes, 45, 0.12, rate)
}

fn tones(notes: [f32; 2], ms: usize, level: f32, rate: u32) -> Vec<f32> {
    let per_note = (rate as usize * ms) / 1000;
    notes
        .iter()
        .flat_map(|&hz| {
            (0..per_note).map(move |i| {
                let t = i as f32 / rate as f32;
                let fade = (i.min(per_note - i) as f32 / (per_note as f32 * 0.2)).min(1.0);
                level * fade * (std::f32::consts::TAU * hz * t).sin()
            })
        })
        .collect()
}

enum Engine {
    None,
    Local(Local),
    Api(Api),
}

pub struct Voice {
    engine: RwLock<Engine>,
    /// Réglages et langue en service : changer de langue recharge la voix.
    current: RwLock<Option<(VoiceCfg, Language)>>,
    queue: PlaybackQueue,
    pub(crate) faults: crate::audio::StreamFaults,
    device_rate: u32,
    runtime: tokio::runtime::Handle,
    preview: Mutex<Preview>,
    // Un seul modèle de test à la fois, même en cliquant très vite.
    preview_worker: Mutex<()>,
}

impl Voice {
    pub fn new(queue: PlaybackQueue, device_rate: u32, runtime: tokio::runtime::Handle) -> Self {
        let faults = queue.lock().expect("audio").faults.clone();
        Self {
            faults, engine: RwLock::new(Engine::None), current: RwLock::new(None), queue, device_rate, runtime,
            preview: Mutex::default(), preview_worker: Mutex::default(),
        }
    }

    /// Retire uniquement le son de test. L’invalidation et la mise en file
    /// utilisent le même verrou : un calcul annulé ne peut plus émettre de son.
    pub(crate) fn stop_preview(&self) {
        let mut p = self.preview.lock().expect("essai");
        if p.active.take().is_some() {
            p.generation += 1;
            self.queue.lock().expect("audio").chunks.retain(|(id, _)| *id != PREVIEW);
        }
    }

    pub(crate) fn preview_status(&self) -> Result<Option<(String, String)>, String> {
        let mut p = self.preview.lock().expect("essai");
        if let Some(error) = self.faults.message() { return Err(error.into()); }
        if let Some(error) = &p.error { return Err(error.clone()); }
        if !p.synthesizing && !self.queue.lock().expect("audio").chunks.iter().any(|(id, _)| *id == PREVIEW) {
            p.active = None;
        }
        Ok(p.active.clone())
    }

    /// Jouer la ligne choisie sans reconfigurer la voix de l'assistant.
    pub(crate) fn preview(self: &Arc<Self>, cfg: &VoiceCfg, name: &str) {
        self.preview_text(cfg, name, "");
    }

    pub(crate) fn preview_text(self: &Arc<Self>, cfg: &VoiceCfg, name: &str, text: &str) {
        if cfg.provider == "api" { return; }
        let lang = crate::i18n::language();
        let sample = if text.trim().is_empty() { test_phrase(lang) } else { text.trim() };
        let phrase = crate::speech::pronunciation::apply(crate::speech::for_voice(sample, lang),
            &cfg.pronunciations, cfg.provider == "supertonic" && lang == Language::Fr).into_owned();
        self.stop_preview();
        let engine = cfg.provider.clone();
        let name = name.to_string();
        let speed = cfg.speed_for(&engine);
        let natural = cfg.natural_phrasing;
        let mut p = self.preview.lock().expect("essai");
        if self.faults.failed() { return; }
        p.generation += 1;
        let id = p.generation;
        p.active = Some((engine.clone(), name.clone()));
        p.synthesizing = true;
        p.error = None;
        let speaker = self.clone();
        self.runtime.spawn_blocking(move || {
            let _guard = speaker.preview_worker.lock().expect("synthèse de test");
            let result = speaker.render_preview(id, &engine, &name, speed, natural, &phrase);
            let mut p = speaker.preview.lock().expect("essai");
            if p.generation == id {
                p.synthesizing = false;
                if let Err(e) = result {
                    p.active = None;
                    p.error = Some(crate::tr_fmt!("Essai de {name} impossible : {e:#}", "Could not test {name}: {e:#}"));
                    speaker.queue.lock().expect("audio").chunks.retain(|(id, _)| *id != PREVIEW);
                }
            }
        });
    }

    fn render_preview(&self, id: u64, engine: &str, name: &str, speed: f32, natural: bool, phrase: &str) -> anyhow::Result<()> {
        if self.faults.failed() || self.preview.lock().expect("essai").generation != id { return Ok(()); }
        let mut synth = crate::tts::load(engine, name, speed)?;
        let mut chunker = crate::speech::Chunker::new(natural);
        for clause in chunker.push(phrase).into_iter().chain(chunker.flush()) {
            if self.faults.failed() || self.preview.lock().expect("essai").generation != id { break; }
            let (samples, rate) = synth.speak(&clause)?;
            let out = VecDeque::from(resample(&samples, rate, self.device_rate));
            let p = self.preview.lock().expect("essai");
            if p.generation != id { break; }
            self.queue.lock().expect("audio").push(PREVIEW, out);
        }
        Ok(())
    }

    /// Met en service le moteur des réglages. Sans effet si rien n'a changé.
    /// Renvoie l'erreur à afficher si la voix n'a pas pu démarrer.
    pub fn configure(&self, cfg: &VoiceCfg) -> Option<String> {
        if let Some(error) = self.faults.message() { return Some(error.into()); }
        let lang = crate::i18n::language();
        let local = crate::tts::local_choice(cfg, lang);
        // La fin d’un téléchargement peut changer la voix de secours à réglages identiques.
        let mut active = cfg.clone();
        if let Some((engine, name, _)) = &local {
            active.provider = (*engine).to_owned();
            active.voice.clone_from(name);
        }
        let wanted = (active, lang);
        if self.current.read().expect("voix").as_ref() == Some(&wanted) {
            return None;
        }
        self.silence();
        let (engine, error) = if cfg.provider == "api" {
            let start = || {
                // Realtime relit le secret uniquement au moment de la lecture.
                let key = if cfg.is_realtime() { None } else { crate::secrets::api_key(cfg.voice_secret(), &cfg.api_key_env) };
                Api::start(cfg, key, self.queue.clone(), self.device_rate, &self.runtime)
            };
            match check_api(cfg).and_then(|()| start()) {
                Ok(api) => (Engine::Api(api), None),
                Err(e) => (Engine::None, Some(e.to_string())),
            }
        } else {
            // Moteur et voix de la langue active, sans toucher au choix enregistré.
            // Sans voix de la langue : lecture avec accent et explication.
            match local {
                // Vitesse du moteur réellement retenu, y compris celui de secours.
                Some((engine, voice, note)) => match Local::start(engine, &voice, cfg.speed_for(engine), self.queue.clone(), self.device_rate) {
                    Ok(local) => (Engine::Local(local), note),
                    Err(e) => (Engine::None, Some(crate::tr_fmt!("pas de voix : {e:#}", "no voice: {e:#}"))),
                },
                None => (Engine::None, Some(tr("aucune voix installée : réglages, page Installation", "no voice installed: Settings, Installation page").into())),
            }
        };
        *self.engine.write().expect("voix") = engine;
        // Un échec n'est pas retenu : le prochain « Appliquer » réessaie (modèle
        // installé entre-temps).
        *self.current.write().expect("voix") = error.is_none().then_some(wanted);
        error
    }

    pub fn say(&self, text: &str) { self.say_inner(text, true); }

    pub(crate) fn say_confirmation(&self, text: &str) { self.say_inner(text, false); }

    fn say_inner(&self, text: &str, personalize: bool) {
        if self.faults.failed() { return; }
        self.stop_preview();
        let lang = crate::i18n::language();
        let spoken = crate::speech::for_voice(text, lang);
        let engine = self.engine.read().expect("voix");
        let spoken = if personalize && matches!(&*engine, Engine::Local(_)) {
            let cfg = crate::config::get();
            crate::speech::pronunciation::apply(spoken, &cfg.voice.pronunciations,
                cfg.voice.provider == "supertonic" && lang == Language::Fr)
        } else { spoken };
        match &*engine {
            Engine::Local(piper) if spoken.len() > crate::speech::HARD_CUT => {
                // Les nombres en lettres peuvent dépasser la limite de la voix locale.
                let mut chunks = crate::speech::Chunker::new(true);
                for part in chunks.push(&spoken).into_iter().chain(chunks.flush()) { piper.say(&part); }
            }
            Engine::Local(piper) => piper.say(&spoken),
            Engine::Api(api) => api.say(&spoken),
            Engine::None => {}
        }
    }

    /// Annonce brève facultative, dans la même file TTS que la réponse :
    /// elle passe avant ce qui est demandé ensuite et n'est jamais coupée par
    /// la réponse. Ni jalon de lecture, ni accusé, ni masque d'erreur.
    pub(crate) fn say_thinking(&self, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.faults.failed() { return; }
        self.stop_preview();
        match &*self.engine.read().expect("voix") {
            Engine::Local(local) => local.enqueue(text, true),
            Engine::Api(api) => api.send(text, THINKING),
            Engine::None => {}
        }
    }

    /// Narration écrite avec un appel d'outil : elle est retirée, mais
    /// l'annonce d'attente et les bips finissent. Une interruption
    /// volontaire passe toujours par `silence`.
    pub(crate) fn drop_narration(&self) {
        self.stop_preview();
        match &*self.engine.read().expect("voix") {
            Engine::Local(local) => local.drop_answer(),
            Engine::Api(api) => api.drop_answer(),
            Engine::None => {}
        }
        self.queue.lock().expect("file de lecture").chunks.retain(|(id, _)| matches!(*id, THINKING | CUE | WAKE_CUE));
    }

    /// Coupe la parole tout de suite : audio en file et synthèses en cours.
    pub fn silence(&self) {
        self.stop_preview();
        match &*self.engine.read().expect("voix") {
            Engine::Local(piper) => piper.cancel(),
            Engine::Api(api) => api.cancel(),
            Engine::None => {}
        }
        let mut queue = self.queue.lock().expect("file de lecture");
        queue.chunks.clear();
    }

    /// De la parole est en file de lecture (les sons d'appui ne comptent pas).
    pub fn playing(&self) -> bool {
        if self.faults.failed() { return false; }
        self.queue.lock().expect("file de lecture").chunks.iter().any(|(id, _)| !matches!(*id, CUE | WAKE_CUE))
    }

    /// Aucune réouverture du micro pendant la sortie d'Albert ou sa réverbération.
    /// Après la capture, le bip de fin peut encore jouer pendant la transcription.
    pub(crate) fn quiet_for_listening(&self, captured: bool) -> bool {
        if self.faults.failed() || self.synthesizing() || !matches!(self.preview_status(), Ok(None)) { return false; }
        let queue = self.queue.lock().expect("file de lecture");
        if captured { return queue.chunks.iter().all(|(id, _)| *id == CUE); }
        queue.chunks.iter().all(|(id, _)| *id == WAKE_CUE) && queue.last_output.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(650))
    }

    pub(crate) fn wake_cue(&self) {
        let samples = cue_samples(true, self.device_rate);
        self.queue.lock().expect("audio").push(WAKE_CUE, samples.into());
    }

    pub(crate) fn wake_pending(&self) -> bool {
        self.queue.lock().expect("audio").chunks.iter().any(|(id, _)| *id == WAKE_CUE)
    }

    pub(crate) fn stop_wake_cue(&self) {
        self.queue.lock().expect("audio").chunks.retain(|(id, _)| *id != WAKE_CUE);
    }

    /// La voix locale reçoit des phrases courtes ; l'API garde une seule requête.
    pub(crate) fn say_reading(&self, text: &str) {
        if self.faults.failed() { return; }
        self.stop_preview();
        let lang = crate::i18n::language();
        let spoken = crate::speech::for_voice(text, lang);
        let engine = self.engine.read().expect("voix");
        let spoken = if matches!(&*engine, Engine::Local(_)) {
            let cfg = crate::config::get();
            crate::speech::pronunciation::apply(spoken, &cfg.voice.pronunciations,
                cfg.voice.provider == "supertonic" && lang == Language::Fr)
        } else { spoken };
        match &*engine {
            Engine::Local(local) => local.say_reading(&spoken, crate::config::get().voice.natural_phrasing),
            Engine::Api(api) => api.say(&spoken),
            Engine::None => {}
        }
    }

    pub(crate) fn speech_timing(&self) -> SpeechTiming {
        self.queue.lock().expect("file de lecture").timing
    }

    /// Une pause entre deux phrases n’efface pas l’échec du début de la réponse.
    pub(crate) fn begin_turn(&self) {
        self.queue.lock().expect("file de lecture").timing = SpeechTiming::default();
        match &*self.engine.read().expect("voix") {
            Engine::Api(api) => api.failed.store(false, Ordering::Release),
            Engine::Local(local) => local.reset_delivery(),
            Engine::None => {}
        }
    }

    /// Une réponse vocale tronquée ne vaut pas accusé de lecture.
    pub(crate) fn delivery_ok(&self) -> bool {
        if self.faults.failed() { return false; }
        match &*self.engine.read().expect("voix") {
            Engine::Api(api) => !api.failed.load(Ordering::Acquire),
            Engine::Local(local) => local.delivery_ok(),
            Engine::None => false,
        }
    }

    /// Message bref pour le HUD après un tour : voix absente ou parole non livrée.
    pub(crate) fn delivery_error(&self) -> Option<&'static str> {
        if let Some(error) = self.faults.message() { return Some(error); }
        match &*self.engine.read().expect("voix") {
            Engine::None => Some(tr("Aucune voix utilisable : voir Réglages, pages Voix et Installation", "No usable voice: see Settings, Voice and Installation pages")),
            Engine::Api(api) if api.failed.load(Ordering::Acquire) => Some(tr(
                "Voix distante muette : vérifiez l'adresse, la clé et le réseau dans Réglages",
                "Remote voice silent: check the URL, key and network in Settings",
            )),
            Engine::Local(local) if !local.delivery_ok() => Some(tr(
                "Voix locale en échec : réinstallez ou changez la voix dans Réglages",
                "Local voice failed: reinstall or change the voice in Settings",
            )),
            _ => None,
        }
    }

    /// Carillon indépendant des sons de touche et de l'acceptation de la
    /// bulle par Windows. Les deux utilisent la sortie CPAL de l'assistant.
    pub(crate) fn notification_chime(&self) {
        let rate = self.device_rate;
        let samples = tones([784.0, 1174.66], 135, 0.19, rate);
        self.queue.lock().expect("file de lecture").push(CUE, VecDeque::from(samples));
    }

    /// Petit son d'appui (`press`, deux notes montantes) ou de relâchement
    /// (descendantes) : le retour est immédiat, sans regarder l'écran.
    pub fn cue(&self, press: bool) {
        let samples = cue_samples(press, self.device_rate);
        self.queue.lock().expect("file de lecture").push(CUE, VecDeque::from(samples));
    }

    /// Une synthèse demandée n'est pas encore arrivée en entier.
    pub fn synthesizing(&self) -> bool {
        if self.faults.failed() { return false; }
        match &*self.engine.read().expect("voix") {
            Engine::Local(piper) => piper.pending(),
            Engine::Api(api) => api.pending.load(Ordering::Acquire) > 0,
            Engine::None => false,
        }
    }
}

/// Synthèse par un service distant. Une tâche traite les clauses dans l'ordre
/// et pousse le son dans la file au fil de son arrivée.
struct Api {
    tx: mpsc::UnboundedSender<(u64, String, u64)>,
    /// (génération, plancher des annonces) : voir `tts::live`. Une clause
    /// périmée est jetée et sa requête en attente abandonnée aussitôt.
    generation: watch::Sender<(u64, u64)>,
    pending: Arc<AtomicUsize>,
    failed: Arc<std::sync::atomic::AtomicBool>,
}

impl Api {
    fn start(cfg: &VoiceCfg, key: Option<String>, queue: PlaybackQueue, device_rate: u32, runtime: &tokio::runtime::Handle) -> Result<Self, &'static str> {
        // Un service muet ne bloque jamais la voix : délais bornés.
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none()) // Ne pas relayer la réponse à une autre destination.
            .connect_timeout(Duration::from_secs(5))
            .read_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120));
        // Les tests restent en boucle locale, même avec un proxy système.
        let http = if cfg!(test) { http.no_proxy() } else { http };
        let http = http.build().map_err(|_| tr("voix distante : client HTTP indisponible", "remote voice: HTTP client unavailable"))?;
        let (tx, mut rx) = mpsc::unbounded_channel::<(u64, String, u64)>();
        let (generation, current) = watch::channel((0, 0));
        let pending = Arc::new(AtomicUsize::new(0));
        let failed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let error = failed.clone();
        let faults = queue.lock().expect("audio").faults.clone();
        let (left, cfg) = (pending.clone(), cfg.clone());
        // Vitesse native du service (`speed` de l'API OpenAI), envoyée seulement si réglée.
        let mut speed = if cfg.heygen_turbo() { 1.0 } else { cfg.speed_for(&cfg.provider) };
        runtime.spawn(async move {
            let url = format!("{}/audio/speech", cfg.api_base_url.trim().trim_end_matches('/'));
            while let Some((generation, text, id)) = rx.recv().await {
                if !faults.failed() && alive(&current.borrow(), generation, id) {
                    let mut pcm = Pcm { queue: &queue, current: &current, generation, id, rate: cfg.api_sample_rate,
                        device_rate, odd: None, heard: false };
                    let mut cancel = current.clone();
                    let cancelled = async { let _ = cancel.wait_for(|g| !alive(g, generation, id)).await; };
                    let result = if cfg.is_realtime() {
                        realtime::speak(&cfg, &text, key.as_deref(), &mut pcm, cancelled).await
                    } else {
                        let mut body = json!({ "model": cfg.api_model, "voice": cfg.api_voice, "input": text, "response_format": "pcm" });
                        if speed != 1.0 { body["speed"] = json!((speed as f64 * 100.0).round() / 100.0); }
                        let send = |body: &serde_json::Value| {
                            let mut req = http.post(&url).json(body);
                            if let Some(key) = &key { req = req.bearer_auth(key); }
                            req.send()
                        };
                        let read = async {
                            let mut resp = send(&body).await.map_err(|_| ())?;
                            // Repli uniquement sur refus de paramètres, avant tout audio.
                            // Ne retenir le débit standard qu’après une lecture complète.
                            let fallback = speed != 1.0 && matches!(resp.status().as_u16(), 400 | 422);
                            if fallback {
                                drop(resp);
                                body.as_object_mut().unwrap().remove("speed");
                                resp = send(&body).await.map_err(|_| ())?;
                            }
                            stream_pcm(resp, &mut pcm).await?;
                            if fallback { speed = 1.0; }
                            Ok::<(), ()>(())
                        };
                        tokio::select! {
                            biased;
                            _ = cancelled => Ok(()),
                            result = read => result,
                        }
                    };
                    // L'annonce n'est pas la réponse : son échec ne la condamne pas.
                    if result.is_err() && id != THINKING && alive(&current.borrow(), generation, id) {
                        error.store(true, Ordering::Release);
                        crate::note!(TtsService);
                    }
                }
                left.fetch_sub(1, Ordering::Release);
            }
        });
        Ok(Self { tx, generation, pending, failed })
    }

    fn say(&self, text: &str) {
        self.send(text, 0);
    }

    fn send(&self, text: &str, id: u64) {
        if text.trim().is_empty() { return; }
        self.pending.fetch_add(1, Ordering::Relaxed);
        if self.tx.send((self.generation.borrow().0, text.to_string(), id)).is_err() {
            self.pending.fetch_sub(1, Ordering::Release);
            if id != THINKING { self.failed.store(true, Ordering::Release); }
        }
    }

    fn cancel(&self) {
        self.generation.send_modify(|g| { g.0 += 1; g.1 = g.0; });
    }

    fn drop_answer(&self) {
        self.generation.send_modify(|g| g.0 += 1);
    }
}

fn alive(state: &(u64, u64), generation: u64, id: u64) -> bool {
    crate::tts::live(state.0, state.1, generation, id == THINKING)
}

/// Décode le PCM16 mono des deux transports. Une trame peut finir au milieu d'un échantillon.
struct Pcm<'a> {
    queue: &'a PlaybackQueue,
    current: &'a watch::Receiver<(u64, u64)>,
    generation: u64,
    id: u64,
    rate: u32,
    device_rate: u32,
    odd: Option<u8>,
    heard: bool,
}

impl Pcm<'_> {
    fn push(&mut self, data: &[u8]) -> Result<(), ()> {
        let bytes: Vec<u8> = self.odd.take().into_iter().chain(data.iter().copied()).collect();
        let pairs = bytes.chunks_exact(2);
        self.odd = pairs.remainder().first().copied();
        let samples: Vec<f32> = pairs.map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let out = resample(&samples, self.rate, self.device_rate);
        if out.is_empty() { return Ok(()); }
        let mut audio = self.queue.lock().expect("file de lecture");
        if audio.faults.failed() || !alive(&self.current.borrow(), self.generation, self.id) { return Err(()); }
        audio.push(self.id, out.into());
        self.heard = true;
        Ok(())
    }

    fn complete(&self) -> bool { self.heard && self.odd.is_none() }
}

/// Les erreurs des services restent opaques : ni adresse, ni clé, ni corps.
async fn stream_pcm(resp: reqwest::Response, pcm: &mut Pcm<'_>) -> Result<(), ()> {
    if !resp.status().is_success() { return Err(()); }
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        pcm.push(&chunk.map_err(|_| ())?)?;
    }
    pcm.complete().then_some(()).ok_or(())
}

#[cfg(test)]
mod tests {
    impl super::Voice {
        // Le test fournit lui-même les échantillons, sans moteur ni périphérique.
        pub(crate) fn simulated_delivery(&self, success: bool) {
            *self.engine.write().unwrap() = super::Engine::Api(super::Api {
                tx: tokio::sync::mpsc::unbounded_channel().0,
                generation: tokio::sync::watch::channel((0, 0)).0,
                pending: Default::default(), failed: std::sync::Arc::new((!success).into()),
            });
        }
    }

    #[tokio::test]
    async fn speech_and_wake_cue_keep_their_tail_but_can_be_cancelled_immediately() {
        let queue = std::sync::Arc::new(std::sync::Mutex::new(crate::audio::Playback::at_rate(48_000)));
        let voice = super::Voice::new(queue.clone(), 48_000, tokio::runtime::Handle::current());
        queue.lock().unwrap().push(3, vec![0.4].into());
        queue.lock().unwrap().render(&mut [0.; 9600], 1);
        assert!(voice.playing());
        queue.lock().unwrap().render(&mut [0.], 1);
        assert!(!voice.playing());
        voice.wake_cue();
        let len = queue.lock().unwrap().chunks[0].1.len();
        queue.lock().unwrap().render(&mut vec![0.; len + 200], 1);
        assert!(voice.wake_pending());
        voice.stop_wake_cue();
        assert!(!voice.wake_pending());
        voice.notification_chime();
        let len = queue.lock().unwrap().chunks[0].1.len();
        queue.lock().unwrap().render(&mut vec![0.; len + 400], 1);
        assert!(!queue.lock().unwrap().chunks.is_empty());
        voice.silence();
        assert!(queue.lock().unwrap().chunks.is_empty());
    }

    #[tokio::test]
    async fn alert_uses_the_voice_output_but_does_not_count_as_speech() {
        for rate in [16_000, 44_100, 48_000] {
            let queue = crate::audio::PlaybackQueue::default();
            let voice = super::Voice::new(queue.clone(), rate, tokio::runtime::Handle::current());
            voice.notification_chime();
            assert!(!voice.playing() && !voice.synthesizing());
            {
                let q = queue.lock().unwrap();
                assert_eq!(q.chunks.len(), 1);
                let (id, pcm) = &q.chunks[0];
                assert_eq!(*id, super::CUE);
                assert_eq!(pcm.len(), 2 * (rate as usize * 135 / 1000));
                assert!(pcm.iter().all(|s| s.is_finite() && s.abs() <= 0.2));
                assert!(pcm.iter().filter(|s| s.abs() > 0.1).count() > pcm.len() / 4);
                assert!(pcm.front().unwrap().abs() < 0.001 && pcm.back().unwrap().abs() < 0.001);
            }
            voice.silence();
            assert!(queue.lock().unwrap().chunks.is_empty());
        }
    }

    #[tokio::test]
    async fn only_a_new_turn_resets_speech_times() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        voice.begin_turn();
        voice.cue(false);
        queue.lock().unwrap().push(super::PREVIEW, vec![0.1].into());
        assert!(voice.speech_timing().queued.is_none());
        queue.lock().unwrap().push(0, vec![0.2].into());
        voice.silence();
        assert!(voice.speech_timing().queued.is_some());
        assert!(voice.speech_timing().callback.is_none());
        voice.begin_turn();
        assert!(voice.speech_timing().queued.is_none());
    }

    #[tokio::test]
    async fn stopping_a_preview_preserves_other_audio_and_discards_late_results() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        voice.preview.lock().unwrap().active = Some(("piper".into(), "test".into()));
        queue.lock().unwrap().push(super::PREVIEW, vec![0.1].into());
        queue.lock().unwrap().push(42, vec![0.2].into());
        assert!(voice.preview_status().unwrap().is_some());
        voice.stop_preview();
        // Une ancienne synthèse est annulée avant même de charger le moteur.
        voice.render_preview(0, "moteur inconnu", "test", 1.0, false, "Test").unwrap();
        assert!(voice.preview_status().unwrap().is_none());
        let remaining = queue.lock().unwrap();
        assert_eq!(remaining.chunks.len(), 1);
        assert_eq!(remaining.chunks[0].0, 42);
    }

    #[tokio::test]
    #[ignore = "synthèse hors ligne avec les voix installées, sans sortie audio"]
    async fn preview_all_installed_local_voices() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 16000, tokio::runtime::Handle::current());
        let mut count = 0;
        for (engine, _) in crate::tts::ENGINES {
            for name in crate::tts::voices(engine) {
                voice.render_preview(0, engine, &name, 1.0, true, super::test_phrase(crate::i18n::language())).unwrap();
                let chunks = std::mem::take(&mut queue.lock().unwrap().chunks);
                assert!(chunks.iter().all(|(id, pcm)| *id == super::PREVIEW && !pcm.is_empty()));
                let len = chunks.iter().map(|(_, pcm)| pcm.len()).sum::<usize>();
                assert!(len > 4 * 16000 && len < 25 * 16000, "{engine} {name} : {len}");
                assert!(chunks.iter().all(|(_, pcm)| pcm.iter().any(|v| v.abs() > 0.001)));
                count += 1;
                println!("{engine} {name} : {:.2} s", len as f32 / 16000.);
            }
        }
        assert!(count > 0);
        println!("{count} voix locales vérifiées");
    }

    fn remote(url: &str) -> crate::config::VoiceCfg {
        crate::config::VoiceCfg { provider: "api".into(), api_base_url: url.into(), api_key_env: String::new(), ..Default::default() }
    }

    #[test]
    fn remote_settings_are_checked_without_connecting() {
        assert!(super::check_api(&remote("http://127.0.0.1:9/v1/")).is_ok());
        for url in ["", "127.0.0.1:8000", "ftp://secret.example/key", "https://"] {
            let e = super::check_api(&remote(url)).unwrap_err();
            assert!(!e.contains("secret") && !e.contains("127.0.0.1"), "{e}");
        }
        let mut cfg = remote("https://example.invalid/v1");
        cfg.api_voice = "  ".into();
        assert!(super::check_api(&cfg).is_err());
        cfg.api_voice = "alloy".into();
        for rate in [0, 1_000_000] {
            cfg.api_sample_rate = rate;
            assert!(super::check_api(&cfg).is_err());
        }
    }

    #[tokio::test]
    async fn invalid_remote_settings_leave_no_voice_and_explain_it() {
        let voice = super::Voice::new(Default::default(), 48000, tokio::runtime::Handle::current());
        assert!(voice.configure(&remote("pas une adresse")).is_some());
        assert!(voice.delivery_error().is_some() && !voice.delivery_ok() && !voice.synthesizing());
    }

    /// Service simulé en boucle locale : `None` ne répond jamais.
    async fn fake_service(reply: Option<&'static [u8]>) -> (super::Api, crate::audio::PlaybackQueue, tokio::sync::mpsc::Receiver<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (seen, rx) = tokio::sync::mpsc::channel(4);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let seen = seen.clone();
                tokio::spawn(async move {
                    let _ = socket.read(&mut [0; 8192]).await;
                    let _ = seen.send(()).await;
                    if let Some(reply) = reply { let _ = socket.write_all(reply).await; }
                    tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                });
            }
        });
        let queue = crate::audio::PlaybackQueue::default();
        let api = super::Api::start(&remote(&url), None, queue.clone(), 24000, &tokio::runtime::Handle::current()).unwrap();
        (api, queue, rx)
    }

    async fn settled(api: &super::Api) {
        let idle = async { while api.pending.load(super::Ordering::Acquire) > 0 { tokio::time::sleep(std::time::Duration::from_millis(10)).await } };
        tokio::time::timeout(std::time::Duration::from_secs(3), idle).await.expect("la voix distante reste bloquée");
    }

    #[tokio::test]
    async fn stream_loss_is_not_successful_delivery_or_a_working_preview() {
        let (api, queue, mut seen) = fake_service(None).await;
        let voice = std::sync::Arc::new(super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current()));
        *voice.engine.write().unwrap() = super::Engine::Api(api);
        assert!(voice.delivery_ok());
        voice.say("Test");
        tokio::time::timeout(std::time::Duration::from_secs(3), seen.recv()).await.unwrap().unwrap();
        voice.preview.lock().unwrap().active = Some(("piper".into(), "test".into()));
        queue.lock().unwrap().push(super::PREVIEW, vec![0.1].into());
        voice.faults.on_error(crate::audio::Stream::Output, cpal::StreamError::DeviceNotAvailable);
        assert!(!voice.delivery_ok(), "a partial notification would be marked as read");
        assert!(voice.preview_status().is_err() && !voice.playing());
        voice.silence();
        voice.say("Too late");
        let invalid = remote("invalid");
        voice.preview(&invalid, "test");
        assert!(voice.preview.lock().unwrap().active.is_none());
        assert_eq!(voice.configure(&invalid).as_deref(), voice.faults.message());
        let super::Engine::Api(api) = std::mem::replace(&mut *voice.engine.write().unwrap(), super::Engine::None) else { panic!() };
        settled(&api).await;
        assert!(seen.try_recv().is_err());
        voice.cue(false);
        voice.notification_chime();
        assert!(queue.lock().unwrap().chunks.is_empty());
    }

    #[tokio::test]
    async fn cancelling_drops_a_hanging_request_and_its_later_clauses() {
        let (api, queue, mut seen) = fake_service(None).await;
        for clause in ["Un.", "Deux.", "Trois."] { api.say(clause); }
        tokio::time::timeout(std::time::Duration::from_secs(3), seen.recv()).await.unwrap().unwrap();
        api.cancel();
        settled(&api).await;
        assert!(!api.failed.load(super::Ordering::Acquire) && queue.lock().unwrap().chunks.is_empty());
    }

    #[tokio::test]
    async fn voice_never_forwards_text_on_redirect() {
        let (api, _, seen) = fake_service(Some(b"HTTP/1.1 307 Temporary Redirect\r\nLocation: /other\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")).await;
        api.say("Test");
        settled(&api).await;
        assert_eq!(seen.len(), 1);
        assert!(api.failed.load(super::Ordering::Acquire));
    }

    #[tokio::test]
    async fn only_received_audio_counts_as_delivered() {
        let (api, _, _seen) = fake_service(Some(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")).await;
        api.say("Bonjour.");
        settled(&api).await;
        assert!(api.failed.load(super::Ordering::Acquire), "réponse vide");
        let (api, _, _seen) = fake_service(Some(b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\n\r\n")).await;
        api.say("Bonjour.");
        settled(&api).await;
        assert!(api.failed.load(super::Ordering::Acquire), "service en échec");
        let (api, _, _seen) = fake_service(Some(b"HTTP/1.1 200 OK\r\ncontent-length: 3\r\n\r\n\x00\x10\x00")).await;
        api.say("Bonjour.");
        settled(&api).await;
        assert!(api.failed.load(super::Ordering::Acquire), "échantillon incomplet");
        let (api, queue, _seen) = fake_service(Some(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\n\x00\x10\x00\x10")).await;
        api.say("Bonjour.");
        settled(&api).await;
        assert!(!api.failed.load(super::Ordering::Acquire) && !queue.lock().unwrap().chunks.is_empty());
    }

    async fn idle(voice: &super::Voice) {
        let wait = async { while voice.synthesizing() { tokio::time::sleep(std::time::Duration::from_millis(10)).await } };
        tokio::time::timeout(std::time::Duration::from_secs(3), wait).await.expect("la voix reste bloquée");
    }

    async fn remote_voice(reply: &'static [u8]) -> (super::Voice, crate::audio::PlaybackQueue) {
        let (api, queue, _) = fake_service(Some(reply)).await;
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        *voice.engine.write().unwrap() = super::Engine::Api(api);
        voice.begin_turn();
        (voice, queue)
    }

    const PCM: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\nconnection: close\r\n\r\n\x00\x10\x00\x10";
    const FAILURE: &[u8] = b"HTTP/1.1 500 Internal Server Error\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";

    fn ids(queue: &crate::audio::PlaybackQueue) -> Vec<u64> {
        queue.lock().unwrap().chunks.iter().map(|(id, _)| *id).collect()
    }

    #[tokio::test]
    async fn unsupported_speed_falls_back_once_and_keeps_the_saved_setting() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = remote(&format!("http://{}/v1", server.local_addr().unwrap()));
        cfg.speed_percent.insert("api".into(), 115);
        let queue = crate::audio::PlaybackQueue::default();
        let api = super::Api::start(&cfg, None, queue.clone(), 24000, &tokio::runtime::Handle::current()).unwrap();
        let serve = tokio::spawn(async move {
            for i in 0..3 {
                let mut socket = BufReader::new(server.accept().await.unwrap().0);
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    assert!(socket.read_line(&mut line).await.unwrap() > 0);
                    if line.trim().is_empty() { break; }
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") { len = n.trim().parse().unwrap(); }
                }
                let mut body = vec![0; len];
                socket.read_exact(&mut body).await.unwrap();
                let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(value["input"], if i < 2 { "Bonjour." } else { "Suite." });
                if i == 0 {
                    assert_eq!(value["speed"], 1.15);
                    socket.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await.unwrap();
                } else {
                    assert!(value.get("speed").is_none());
                    socket.write_all(PCM).await.unwrap();
                }
            }
        });
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        *voice.engine.write().unwrap() = super::Engine::Api(api);
        *voice.current.write().unwrap() = Some((cfg.clone(), crate::i18n::language()));
        for text in ["Bonjour.", "Suite."] {
            assert!(voice.configure(&cfg).is_none());
            voice.begin_turn();
            voice.say(text);
            idle(&voice).await;
            assert!(voice.delivery_ok() && voice.playing());
            voice.silence();
        }
        tokio::time::timeout(std::time::Duration::from_secs(3), serve).await.unwrap().unwrap();
        assert_eq!(cfg.speed_percent["api"], 115);
    }

    #[tokio::test]
    async fn an_early_answer_waits_for_the_announcement() {
        let (voice, queue) = remote_voice(PCM).await;
        voice.say_thinking("  Je regarde.  ");
        voice.say("Voici la réponse.");
        idle(&voice).await;
        let ids = ids(&queue);
        assert_eq!(ids.first(), Some(&super::THINKING));
        assert_eq!(ids.last(), Some(&0));
        assert!(ids.windows(2).all(|w| !(w[0] == 0 && w[1] == super::THINKING)), "{ids:?}");
        assert!(voice.speech_timing().queued.is_some() && voice.delivery_ok());
    }

    #[tokio::test]
    async fn an_announcement_alone_is_speech_but_not_a_delivered_answer() {
        let (voice, queue) = remote_voice(PCM).await;
        voice.say_thinking("Je regarde.");
        assert!(voice.synthesizing());
        idle(&voice).await;
        let ids = ids(&queue);
        assert!(!ids.is_empty() && ids.iter().all(|id| *id == super::THINKING));
        assert!(voice.playing() && !voice.quiet_for_listening(false));
        queue.lock().unwrap().render(&mut [0.0; 256], 1);
        assert!(!voice.playing());
        let timing = voice.speech_timing();
        assert!(timing.queued.is_none() && timing.callback.is_none());
    }

    #[tokio::test]
    async fn a_failed_announcement_neither_fails_nor_hides_the_answer() {
        let (voice, _queue) = remote_voice(FAILURE).await;
        voice.say_thinking("Je regarde.");
        idle(&voice).await;
        assert!(voice.delivery_ok() && voice.delivery_error().is_none());
        voice.say("Voici la réponse.");
        idle(&voice).await;
        assert!(!voice.delivery_ok() && voice.delivery_error().is_some());
    }

    #[tokio::test]
    async fn dropped_narration_lets_the_announcement_finish_to_the_last_sample() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        let end: Vec<f32> = (1..=6).map(|i| i as f32 / 10.).collect();
        queue.lock().unwrap().push(super::THINKING, end.clone().into());
        queue.lock().unwrap().push(5, vec![0.9; 4].into());
        voice.cue(false);
        queue.lock().unwrap().render(&mut [0.0; 2], 1);
        voice.drop_narration();
        assert_eq!(ids(&queue), [super::THINKING, super::CUE]);
        let mut out = [0.0; 4];
        queue.lock().unwrap().render(&mut out, 1);
        assert_eq!(out, end[2..]);
        voice.silence();
        assert!(ids(&queue).is_empty(), "une interruption volontaire reste immédiate");
    }

    #[tokio::test]
    async fn a_requested_announcement_survives_dropped_narration_but_not_silence() {
        let (voice, queue) = remote_voice(PCM).await;
        voice.say_thinking("Je regarde.");
        voice.say("Je vais vérifier.");
        voice.drop_narration();
        idle(&voice).await;
        let got = ids(&queue);
        assert!(!got.is_empty() && got.iter().all(|id| *id == super::THINKING), "{got:?}");
        assert!(voice.delivery_ok() && voice.speech_timing().queued.is_none());
        queue.lock().unwrap().chunks.clear();
        voice.say_thinking("Je regarde.");
        voice.silence();
        idle(&voice).await;
        assert!(ids(&queue).is_empty());
    }

    #[tokio::test]
    async fn silence_drops_the_announcement_but_not_later_cues() {
        let queue = crate::audio::PlaybackQueue::default();
        let voice = super::Voice::new(queue.clone(), 48000, tokio::runtime::Handle::current());
        voice.say_thinking("Je regarde.");
        assert!(ids(&queue).is_empty() && !voice.synthesizing(), "aucune voix : rien à annoncer");
        queue.lock().unwrap().push(7, vec![0.3].into());
        voice.silence();
        assert!(ids(&queue).is_empty());
        queue.lock().unwrap().push(8, vec![0.3].into());
        voice.cue(true);
        assert_eq!(ids(&queue), [8, super::CUE]);
        assert!(voice.speech_timing().queued.is_some());
    }

    #[test]
    fn the_test_phrase_matches_the_language() {
        assert!(super::test_phrase(super::Language::Fr).starts_with("Salut"));
        assert!(super::test_phrase(super::Language::En).starts_with("Hi, I'm Albert Bot"));
    }

    #[test]
    fn cue_is_short_quiet_and_starts_and_ends_at_zero() {
        let s = super::cue_samples(true, 48000);
        assert_eq!(s.len(), 4320);
        assert!(s.iter().all(|v| v.abs() <= 0.12));
        assert!(s[0].abs() < 0.001 && s[s.len() - 1].abs() < 0.01);
    }
}
