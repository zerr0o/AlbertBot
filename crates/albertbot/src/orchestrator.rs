//! Orchestrateur : relie les touches de déclenchement, le micro, la
//! transcription, l'agent, la dictée et la voix.
//!
//! Mode agent : Prêt → Écoute (touche tenue) → Travail (transcription, agent,
//! parole) → Prêt. Appuyer pendant le travail coupe le tour en cours et écoute
//! la nouvelle demande. Si l'agent attend un oui ou un non, l'appui enregistre
//! la réponse sans couper le tour.
//! Mode dictée : tant que la touche est tenue, chaque phrase terminée est
//! transcrite et tapée au clavier, sans passer par le modèle.
//! Échap interrompt l’action en cours sans suspendre la veille mains libres.
mod hands_free;
mod utterance;
use crate::rawinput::{self, MouseButton, PtEvent, PttConfig};
use anyhow::Result;
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::agent::{Agent, Dialogue, TurnReply};
use crate::audio::{self, AudioState};
use crate::config::{self, Config};
use crate::confirm::Confirm;
use crate::desktop::Desktop;
use crate::hud;
use crate::keys::{self, Trigger};
use crate::latency::LatencyLog;
use crate::speech;
use crate::stt::{self, Load};
use crate::voice::Voice;
use crate::i18n::tr;

const VK_ESCAPE: u16 = 0x1B;
const TAP: Duration = Duration::from_millis(250);
/// Erreur de fin de tour lisible avant le retour de la veille « Albert ».
const ERROR_HOLD: Duration = Duration::from_secs(4);

pub(super) fn spoken_words(text: &str) -> String {
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Demande directe sans ponctuation, mot de réveil ni formule de politesse.
fn plain_request(text: &str) -> String {
    let words = spoken_words(text);
    let wake = spoken_words(&config::get().audio.wake_word);
    let request = words.strip_prefix(&wake).and_then(|tail| tail.strip_prefix(' ')).unwrap_or(&words);
    let request = request.strip_prefix("please ").unwrap_or(request);
    let request = request.strip_suffix(" please").unwrap_or(request);
    request.strip_suffix(" s il te plaît").or_else(||request.strip_suffix(" s il te plait")).unwrap_or(request).to_string()
}

/// Le choix ne porte que sur la dernière question entendue jusqu’au bout.
/// Une autre demande reste une commande normale, jamais une réponse implicite.
fn question_answer(text: &str) -> Option<&str> {
    let (word, answer) = text.trim().split_once(|c: char| c.is_whitespace() || matches!(c, ':' | ','))?;
    matches!(word.to_lowercase().as_str(), "réponse" | "reponse" | "answer")
        .then(|| answer.trim_start_matches([' ', ':', ',']))
}

fn choose_question(mut list: Vec<crate::subagents::Question>, previous: Option<&crate::subagents::Question>, next: bool) -> Option<crate::subagents::Question> {
    if list.is_empty() { return None; }
    let index = previous.and_then(|q| list.iter().position(|v| v == q))
        .map_or(0, |i| (i + usize::from(next)) % list.len());
    Some(list.swap_remove(index))
}

fn mission_questions(text: &str) -> (bool, bool) {
    let request = plain_request(text);
    let next = matches!(request.as_str(), "question suivante" | "next question");
    let ask = next || matches!(request.as_str(), "questions" | "mes questions" | "lis les questions" | "lis mes questions" | "my questions" | "read questions" | "read my questions");
    (ask, next)
}

/// Les raccourcis locaux et les réponses aux missions ne partent pas vers Decisions.
fn can_check_fragment(text: &str) -> bool {
    !mission_questions(text).0 && question_answer(text).is_none() && !asks_for_notifications(text)
        && asks_for_clock(text).is_none() && !hands_free::ends_exchange(text, &config::get().audio.end_phrases)
}

fn asks_for_notifications(text: &str) -> bool {
    matches!(plain_request(text).as_str(), "notifications" | "mes notifications" | "lis mes notifications" | "lis les notifications" |
        "lis moi les notifications" | "lis moi mes notifications" | "quelles sont mes notifications" |
        "quelles sont les notifications" | "donne moi mes notifications" | "j ai des notifications" |
        "est ce que j ai des notifications" | "ai je des notifications" | "peux tu lire mes notifications" |
        "my notifications" | "read my notifications" | "read the notifications" | "read notifications" |
        "read me my notifications" | "what are my notifications" | "do i have any notifications" |
        "can you read my notifications")
}

/// Heure (`true`) ou date (`false`) locale, seulement pour une question isolée.
fn asks_for_clock(text: &str) -> Option<bool> {
    match plain_request(text).as_str() {
        "quelle heure est il" | "quelle heure il est" | "il est quelle heure" | "tu as l heure" | "t as l heure"
        | "dis moi l heure" | "donne moi l heure" | "what time is it" | "what time is it now" | "what s the time"
        | "what is the time" | "tell me the time" => Some(true),
        "on est quel jour" | "on est quel jour aujourd hui" | "quel jour on est" | "quel jour sommes nous"
        | "quel jour est on" | "quel jour est il" | "nous sommes quel jour" | "quelle est la date"
        | "quelle est la date d aujourd hui" | "quelle date sommes nous" | "on est le combien"
        | "what day is it" | "what day is it today" | "what is today s date" | "what s today s date"
        | "what is the date" | "what s the date" | "what is the date today" | "what s the date today"
        | "what date is it" => Some(false),
        _ => None,
    }
}

fn clock_reply(time: bool, now: chrono::NaiveDateTime, lang: crate::i18n::Language) -> String {
    use chrono::{Datelike, Timelike};
    use crate::i18n::Language::{En, Fr};
    let (h, m) = (now.hour(), now.minute());
    let (d, wd, mo) = (now.day(), now.weekday().num_days_from_monday() as usize, now.month0() as usize);
    match (time, lang) {
        (true, Fr) if m == 0 => format!("Il est {h} h."),
        (true, Fr) => format!("Il est {h} h {m:02}."),
        (true, En) => {
            let (h12, ampm) = ((h + 11) % 12 + 1, if h < 12 { "AM" } else { "PM" });
            if m == 0 { format!("It's {h12} {ampm}.") } else { format!("It's {h12}:{m:02} {ampm}.") }
        }
        (false, Fr) => format!("Nous sommes le {} {}{} {} {}.",
            ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"][wd], d, if d == 1 { "er" } else { "" },
            ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"][mo],
            now.year()),
        (false, En) => format!("Today is {}, {} {d}, {}.",
            ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][wd],
            ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][mo],
            now.year()),
    }
}

/// Durée minimale du segment à transcrire (pré-roll compris).
const MIN_SPEECH_S: f64 = 0.25;
pub struct Deps {
    pub audio_state: Arc<Mutex<AudioState>>,
    pub native_rate: u32,
    pub agent: Arc<Agent>,
    pub voice: Arc<Voice>,
    pub confirm: Arc<Confirm>,
    pub desktop: Arc<Desktop>,
    pub hud: hud::Handle,
    pub lat: Arc<LatencyLog>,
}

struct Injection {
    tx: mpsc::UnboundedSender<Input>,
    faults: audio::StreamFaults,
}

impl Injection {
    fn submit(&self, request: Input) -> bool {
        !self.faults.failed() && self.tx.send(request).is_ok()
    }
}

static INJECT: OnceLock<Injection> = OnceLock::new();

/// La boucle qui lit les touches n’existe pas encore si le démarrage attend
/// la correction du fournisseur. Ne pas lancer une capture qui ne finirait pas.
pub(crate) fn shortcuts_ready() -> bool {
    INJECT.get().is_some_and(|input| !input.tx.is_closed())
}

/// Soumet une demande écrite, comme si elle avait été dite. Sert au champ
/// « Envoyer une demande » des réglages.
pub fn inject(text: String) -> bool {
    INJECT.get().is_some_and(|input| input.submit(Input::Text(text)))
}

pub(crate) fn resume_mission(id: &str) -> bool {
    INJECT.get().is_some_and(|input| input.submit(Input::Resume(id.to_owned())))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Erase { Diagnostics, History }

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Erased { Done, Busy, Failed, Unavailable }

pub enum Reload {
    Now, AfterTurn, Language, Models, Refresh,
    Erase(Erase, tokio::sync::oneshot::Sender<Erased>),
}

/// Uniquement depuis la confirmation des Réglages, jamais depuis un outil.
pub(crate) async fn erase(kind: Erase) -> Erased {
    let (reply, result) = tokio::sync::oneshot::channel();
    let Some(tx) = RELOAD.get() else { return Erased::Unavailable };
    if tx.send(((*config::get()).clone(), Reload::Erase(kind, reply))).is_err() {
        return Erased::Unavailable;
    }
    result.await.unwrap_or(Erased::Unavailable)
}

/// Sérialisé avec le démarrage des tours, y compris si le fournisseur manque.
/// Aucun chemin fourni par la fenêtre ou par le modèle n'est accepté ici.
pub fn erase_idle(kind: Erase, lat: &LatencyLog, conversation: Option<&crate::conversation::Conversation>) -> Erased {
    if crate::subagents::history_busy() || !crate::hud::session_unlocked() { return Erased::Busy; }
    let result = match kind {
        Erase::Diagnostics => lat.clear(),
        Erase::History => {
            let conversation = match conversation {
                Some(c) => c.clear(),
                None => crate::conversation::Conversation::clear_offline(),
            };
            // `and` évalue chaque opération même après une erreur. Signaler
            // l’effacement incomplet, sans abandonner les autres catégories.
            conversation.and(crate::journal::clear())
                .and(crate::inbox::clear_missions())
                .and(crate::subagents::clear_history())
                .and(crate::tools::process::clear_history())
        }
    };
    if result.is_ok() { Erased::Done } else { Erased::Failed }
}

static RELOAD: OnceLock<mpsc::UnboundedSender<(Config, Reload)>> = OnceLock::new();
static APPLY_WAITING: AtomicBool = AtomicBool::new(false);

pub(crate) fn apply_waiting() -> bool { APPLY_WAITING.load(Ordering::Acquire) }


/// Écouter avant la première construction de l'agent : même si elle échoue,
/// le bouton Appliquer doit permettre de corriger un fournisseur manquant.
pub fn listen_settings() -> mpsc::UnboundedReceiver<(Config, Reload)> {
    let (tx, rx) = mpsc::unbounded_channel();
    RELOAD.set(tx).expect("écoute des réglages déjà initialisée");
    rx
}

/// Applique de nouveaux réglages tout de suite, sans redémarrer ; le tour en
/// cours est coupé. Appelé par la fenêtre de réglages.
pub fn apply_config(cfg: Config) {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send((cfg, Reload::Now));
    }
}

/// Le choix de langue est déjà enregistré. Les autres réglages ne changent pas.
pub(crate) fn apply_language(cfg: Config) {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send((cfg, Reload::Language));
    }
}

/// Applique de nouveaux réglages dès que le tour en cours est fini. Appelé par
/// l'agent lui-même : il ne doit pas couper sa propre réponse.
pub fn apply_config_after_turn(cfg: Config) {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send((cfg, Reload::AfterTurn));
    }
}

/// Un téléchargement peut finir en plein tour. Signaler seulement la
/// disponibilité des fichiers, sans appliquer la copie de Config du message.
pub(crate) fn models_changed() {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send(((*config::get()).clone(), Reload::Models));
    }
}

/// Reconstruit l'agent avec les réglages courants : reconnecte les serveurs
/// MCP et relit leurs listes d'outils.
pub fn refresh() {
    if let Some(tx) = RELOAD.get() {
        let _ = tx.send(((*config::get()).clone(), Reload::Refresh));
    }
}

#[derive(PartialEq, Clone, Copy)]
enum State {
    Ready,
    Listening,
    /// Un tour est en cours ; `speaking` dès que le premier son est sorti.
    Working { speaking: bool },
}

enum Input {
    Speech(Vec<f32>, Instant),
    HandsFree(String, Dialogue),
    Text(String),
    Resume(String),
    Notifications,
}

impl Input {
    // La touche de parole exprime déjà l’intention. La relance, elle, reste mains libres.
    fn needs_voice_filter(&self) -> bool { matches!(self, Self::HandsFree(..)) }
}

/// Un aperçu appartient à une seule prise de parole. Aucune file d'attente :
/// si le moteur tarde, le prochain extrait repart des mots les plus récents.
#[derive(Default)]
struct LiveText {
    skip: usize, // pré-roll de la touche : ne pas afficher ce qui précède l'appui
    sampled: usize,
    pending: Option<oneshot::Receiver<String>>,
    hidden: bool,
}

impl LiveText {
    /// Ignorer l’hypothèse entière plutôt que corriger ou couper des mots.
    /// Certains décodeurs espacent la même lettre répétée (« p p p p p »).
    fn repeats_letter(text: &str) -> bool {
        let (mut last, mut count) = (' ', 0);
        for c in text.chars().filter(|c| !c.is_whitespace()) {
            let c = c.to_ascii_lowercase();
            count = if c == last { count + 1 } else { 1 };
            if count >= 5 && c.is_alphabetic() { return true; }
            last = c;
        }
        false
    }

    fn snapshot(&mut self, samples: &[f32], rate: usize) -> Option<Vec<f32>> {
        let speech = samples.get(self.skip..)?;
        if rate == 0 || speech.len().saturating_sub(self.sampled) < rate * 7 / 10 { return None; }
        self.sampled = speech.len();
        Some(speech[speech.len().saturating_sub(rate * 6)..].to_vec())
    }

    fn tick(&mut self, d: &Deps, request: Option<(&[f32], &Arc<AtomicBool>)>) {
        if self.hidden { return; }
        if let Some(rx) = &mut self.pending {
            match rx.try_recv() {
                Err(oneshot::error::TryRecvError::Empty) => return,
                Ok(text) if !text.trim().is_empty() => {
                    // Vérifier avant toute coupe d’affichage. Si un secret est
                    // détecté, ne pas en montrer la suite au prochain extrait.
                    self.hidden = !crate::confirm::safe_text(&text);
                    if self.hidden || !Self::repeats_letter(&text) {
                        d.hud.live_text(if self.hidden { "" } else { &text }, request.map(|(_, flag)| flag));
                    }
                }
                _ => (),
            }
            self.pending = None;
        }
        if self.hidden || stt::loaded().is_none() { return; }
        let rate = d.native_rate;
        let recent = match request {
            Some((samples, _)) => self.snapshot(samples, rate as usize),
            None => self.snapshot(&d.audio_state.lock().expect("audio").capture, rate as usize),
        };
        let Some(samples) = recent else { return };
        let (tx, rx) = oneshot::channel();
        self.pending = Some(rx);
        tokio::task::spawn_blocking(move || {
            // Ne pas décoder le silence de fin juste avant le traitement final.
            let tail = &samples[samples.len().saturating_sub(rate as usize * 2 / 5)..];
            if tx.is_closed() || !speech::has_speech(tail, rate) { return; }
            let audio = audio::resample(&samples, rate, 16_000);
            if let Some(text) = stt::try_preview(&audio, &tx) { let _ = tx.send(text); }
        });
    }
}

struct Turn {
    /// Relâchement du PTT, ou lancement d'une demande non vocale. Une dictée
    /// ou un nouvel appui peuvent commencer avant la fin de ce tour.
    started: Instant,
    ptt: bool,
    task: JoinHandle<()>,
    cancel: Arc<AtomicBool>,
    reading: Arc<Mutex<Option<crate::inbox::Reading>>>,
    // Propre au tour : aucun résultat tardif ne peut relancer une autre écoute.
    reply: Option<tokio::sync::oneshot::Receiver<(TurnReply, Dialogue)>>,
}

/// Durées depuis le même repère. Une absence n'est jamais un zéro mesuré.
fn turn_stats(started: Instant, ptt: bool, timing: audio::SpeechTiming) -> serde_json::Value {
    let delay = |t: Instant| t.checked_duration_since(started).map(|d| d.as_millis());
    let callback = timing.callback.and_then(delay);
    json!({
        "ms": started.elapsed().as_millis(), "ptt": ptt, "silent": callback.is_none(),
        "queued_ms": timing.queued.and_then(delay), "callback_ms": callback,
    })
}

struct Orchestrator {
    deps: Deps,
    state: State,
    turn: Option<Turn>,
    /// Début de l'appui en cours, indépendant du tour précédent.
    pressed: Instant,
    look_target: Option<crate::agent::LookTarget>,
    ptt_live: Option<LiveText>,
    /// Touches et boutons actuellement enfoncés.
    down: HashSet<Trigger>,
    /// Phrases dictées à transcrire et taper, dans l'ordre.
    dictation: mpsc::UnboundedSender<Dictation>,
    dictation_stop: Arc<AtomicBool>,
    /// La touche de dictée est tenue. Indépendant de `state` : dicter ne coupe
    /// pas un tour de l'agent en cours.
    dictating: Option<i64>,
    /// Réglages à appliquer quand le tour en cours sera fini.
    pending_reload: Option<Config>,
    connecting: Option<oneshot::Receiver<(Arc<crate::tools::Registry>, usize)>>,
    // Un échec de rechargement ne doit jamais envoyer un nouveau tour à l’ancien fournisseur.
    agent_ready: bool,
    /// La réponse reste attachée à la question affichée lors de l'appui.
    answering: Option<u64>,
    interrupted: bool,
    agenda: Option<JoinHandle<()>>,
    last_check: i64,
    mute: crate::sysaudio::CaptureMute,
    audio_stopped: bool,
    listener: Option<hands_free::Session>,
    question: Option<crate::subagents::Question>,
    follow_up_until: Option<(Instant, Dialogue)>,
    /// Erreur affichée à la fin d’un tour : la veille la remplace à cette échéance.
    error_until: Option<Instant>,
    free_paused: bool,
    cancel_press: bool,
}

fn ready_hint(cfg: &Config) -> String {
    let list = |names: &[String]| {
        if names.is_empty() { return tr("aucune touche", "no key").to_string(); }
        names.iter().map(|name| keys::label(name)).collect::<Vec<_>>().join(tr(" ou ", " or "))
    };
    let Ok(pack) = crate::models::transcription_pack(&cfg.audio.transcription) else {
        return tr("Transcription à installer ou à choisir dans les réglages.", "Install or select speech recognition in Settings.").into();
    };
    if let Some(state) = stt::status(pack.id) {
        match state {
            Load::Preparing => return crate::tr_fmt!("Préparation de la transcription · {}", "Preparing speech recognition · {}", crate::models::hardware(pack.id)),
            Load::Slow => return tr("Chargement long. Vous pouvez choisir Parakeet dans Transcription, puis cliquer sur Appliquer.",
                                    "Loading is taking a while. You can select Parakeet in Transcription, then click Apply.").into(),
            Load::Failed => return stt::load_error().into(),
            Load::Loaded => (),
        }
    }
    crate::tr_fmt!("{} : parler · {} : dicter · Échap : arrêter", "{}: talk · {}: dictate · Esc: stop", list(&cfg.keys.agent), list(&cfg.keys.dictation))
}

impl Orchestrator {
    fn new(deps: Deps, dictation: mpsc::UnboundedSender<Dictation>) -> Self {
        Self {
            deps,
            state: State::Ready,
            turn: None,
            pressed: Instant::now(),
            look_target: None,
            ptt_live: None,
            down: HashSet::new(),
            dictation,
            dictating: None,
            dictation_stop: Arc::new(AtomicBool::new(false)),
            pending_reload: None,
            connecting: None,
            agent_ready: true,
            answering: None,
            interrupted: false,
            agenda: None,
            last_check: chrono::Utc::now().timestamp(),
            mute: Default::default(),
            audio_stopped: false,
            listener: None,
            question: None,
            follow_up_until: None,
            error_until: None,
            free_paused: false,
            cancel_press: false,
        }
    }

    fn idle(&self) -> bool {
        self.state == State::Ready && self.turn.is_none() && self.dictating.is_none() && !self.deps.confirm.is_pending()
    }

    fn set_ready(&mut self, detail: &str) {
        self.state = State::Ready;
        if let Some(message) = self.deps.voice.faults.message() {
            self.deps.hud.status(hud::State::Error, message);
        } else {
            self.deps.hud.status(hud::State::Ready, detail);
        }
    }

    /// Coupe le tour en cours : parole, outils, question de confirmation.
    fn cancel_turn(&mut self, why: &str, key_at: Option<Instant>) {
        let Some(turn) = self.turn.take() else { return };
        turn.cancel.store(true, Ordering::Release);
        turn.task.abort();
        turn.reading.lock().expect("notification").take();
        self.deps.voice.silence();
        // Vidage de la file logicielle, pas arrêt du son dans le périphérique.
        let clear_ms = key_at.map(|t| t.elapsed().as_millis());
        self.deps.confirm.clear();
        self.deps.desktop.release();
        self.deps.lat.event(why, json!({ "ms": turn.started.elapsed().as_millis(), "clear_ms": clear_ms }));
    }

    /// Démarre l'enregistrement. Le pré-roll (ce que le micro a capté juste
    /// avant l'appui) garde le début du premier mot ; il n'est repris qu'au
    /// repos, car pendant un tour le micro a pu capter la voix de l'assistant.
    /// Renvoie le nombre d’échantillons à exclure de l’aperçu.
    fn start_recording(&mut self, pressed: Instant) -> usize {
        self.drop_listener();
        if let Some(turn) = &mut self.turn { turn.reply = None; }
        let keep_preroll = self.state == State::Ready && !self.deps.voice.playing();
        self.deps.voice.stop_preview();
        self.pressed = pressed;
        let mut audio = self.deps.audio_state.lock().expect("audio");
        let preroll: Vec<f32> = audio.preroll.drain(..).collect();
        audio.capture = if keep_preroll { preroll } else { Vec::new() };
        audio.recording = true;
        audio.capture.len()
    }

    /// Retire de l'enregistrement tout ce qui a été capté, rééchantillonné en 16 kHz.
    /// `None` s'il n'y a pas assez de parole.
    fn take_recording(&self) -> Option<Vec<f32>> {
        let samples = {
            let mut audio = self.deps.audio_state.lock().expect("audio");
            let samples = std::mem::take(&mut audio.capture);
            // Un pré-roll seul ne constitue jamais une demande, même sur appui bref.
            if audio.mic.as_ref().is_some_and(|mic| !mic.fresh_since(self.pressed)) { return None; }
            samples
        };
        let rate = self.deps.native_rate;
        let long_enough = samples.len() as f64 / rate as f64 >= MIN_SPEECH_S;
        (long_enough && speech::has_speech(&samples, rate)).then(|| audio::resample(&samples, rate, 16000))
    }

    fn press_feedback(&mut self) {
        let cfg = config::get();
        if cfg.audio.cues { self.deps.voice.cue(true); }
        if cfg.dictation.mute_output {
            self.mute = crate::sysaudio::CaptureMute::prepare();
        }
    }

    fn release_feedback(&mut self, tap: bool) {
        self.mute.update(None);
        if !tap && config::get().audio.cues { self.deps.voice.cue(false); }
    }

    fn start_listening(&mut self, pressed: Instant) {
        // L’appui peut précéder le tick qui constate la fin de la lecture.
        // Une lecture encore en cours sera, elle, annulée sans reçu.
        if let State::Working { speaking } = self.state {
            if self.turn.as_ref().is_some_and(|t| t.task.is_finished() && t.reading.lock().expect("notification").is_some()) {
                self.follow_turn(speaking);
            }
        }
        self.answering = self.deps.confirm.begin_answer();
        self.interrupted = self.turn.is_some() || self.deps.voice.playing();
        let skip = self.start_recording(pressed);
        if self.answering.is_some() {
            // L'utilisateur répond à une question : le tour continue.
            self.deps.voice.silence();
        } else {
            self.cancel_turn("barge_in", Some(pressed));
        }
        self.state = State::Listening;
        // Même retour immédiat qu'en dictée. Seul le relâchement distingue
        // la lecture des notifications d'une demande vocale.
        self.press_feedback();
        self.deps.lat.event("ptt_down", json!({}));
        if self.answering.is_none() {
            self.look_target = crate::agent::LookTarget::pin(&self.deps.agent);
            if self.look_target.is_none() {
                self.ptt_live = Some(LiveText { skip, ..Default::default() });
                self.deps.hud.status(hud::State::Listening, tr("enregistrement", "recording"));
            }
        }
    }

    fn stop_listening(&mut self, released: Instant) {
        self.ptt_live = None;
        if self.audio_lost() { return; }
        self.deps.audio_state.lock().expect("audio").recording = false;
        crate::keyblock::clear();
        let held = released.saturating_duration_since(self.pressed);
        let answering = self.answering.take();
        let tap = held < TAP && answering.is_none();
        self.release_feedback(tap);
        if tap {
            // Le pré-roll contient parfois la fin de la phrase précédente. Ce
            // raccourci dépend uniquement de l'appui et ne lance jamais Whisper.
            self.deps.audio_state.lock().expect("audio").capture.clear();
            self.deps.lat.event("ptt_up", json!({"ms":held.as_millis(), "tap":true}));
            if !self.interrupted && (crate::inbox::visible_count() > 0 || crate::subagents::waiting() > 0) {
                self.start_turn(Input::Notifications);
            } else {
                self.set_ready(&ready_hint(&config::get()));
            }
            return;
        }
        let samples = self.take_recording();
        self.deps.lat.event("ptt_up", json!({ "ms": held.as_millis(), "speech": samples.is_some() }));
        if let Some(id) = answering {
            // La question a pu expirer pendant l’appui. Ce son ne devient jamais
            // une nouvelle demande et ne peut pas répondre à la question suivante.
            self.state = State::Working { speaking: false };
            if self.deps.confirm.ticket() == Some(id) {
                match samples {
                    Some(samples) => self.answer_confirmation(id, samples),
                    None => self.deps.confirm.answer(id, None),
                }
            }
        } else if let Some(samples) = samples {
            if stt::loaded().is_some() {
                self.start_turn(Input::Speech(samples, released));
            } else {
                self.set_ready(&ready_hint(&config::get()));
            }
        } else {
            self.set_ready(&ready_hint(&config::get()));
        }
    }

    /// Transcrit la réponse à une question de confirmation et la transmet.
    fn answer_confirmation(&self, id: u64, samples: Vec<f32>) {
        let (confirm, lat) = (self.deps.confirm.clone(), self.deps.lat.clone());
        tokio::spawn(async move {
            let pending = confirm.clone();
            let text = tokio::task::spawn_blocking(move || stt::transcribe_loaded(&samples, || pending.ticket() != Some(id))).await;
            let text = text.ok().and_then(Result::ok).unwrap_or_default();
            let answer = speech::yes_no(&text);
            lat.event("confirm_answer", json!({}));
            confirm.answer(id, answer);
        });
    }

    fn start_dictation(&mut self, pressed: Instant, target: i64) {
        self.start_recording(pressed);
        if self.dictation_stop.load(Ordering::Acquire) {
            self.dictation_stop = Arc::new(AtomicBool::new(false));
        }
        self.dictating = Some(target);
        self.press_feedback();
        self.deps.lat.event("dictation_down", json!({}));
        self.deps.hud.status(hud::State::Dictation, tr("parlez, le texte est tapé à chaque pause", "speak, text is typed when you pause"));
    }

    /// Envoie à la frappe ce qui a été dit depuis la dernière phrase.
    fn flush_dictation(&mut self) {
        if self.audio_lost() { return; }
        if let (Some(target), Some(samples)) = (self.dictating, self.take_recording()) {
            let _ = self.dictation.send(Dictation {
                samples, target, cancelled: self.dictation_stop.clone(), faults: self.deps.voice.faults.clone(),
            });
        }
    }

    fn stop_dictation(&mut self) {
        if self.audio_lost() { return; }
        self.deps.audio_state.lock().expect("audio").recording = false;
        self.flush_dictation();
        if self.audio_stopped { return; }
        self.dictating = None;
        crate::keyblock::clear();
        self.release_feedback(false);
        match self.state {
            State::Ready => self.deps.hud.status(hud::State::Ready, &ready_hint(&config::get())),
            _ => self.deps.hud.status(hud::State::Thinking, ""),
        }
    }

    fn start_turn(&mut self, input: Input) {
        self.drop_listener();
        self.error_until = None;
        if self.audio_lost() { return; }
        self.deps.voice.stop_preview();
        self.cancel_turn("barge_in", None);
        if !self.agent_ready {
            self.state = State::Ready;
            self.deps.hud.status(hud::State::Error, tr(
                "Modèle indisponible. Corrigez la page Modèle et cliquez sur Appliquer.",
                "Model unavailable. Check the Model page and click Apply."
            ));
            return;
        }
        let (t0, ptt) = match &input {
            Input::Speech(_, released) => (*released, true),
            _ => (Instant::now(), false),
        };
        self.deps.voice.begin_turn();
        self.state = State::Working { speaking: false };
        self.deps.hud.status(hud::State::Thinking, "");
        let cancel = Arc::new(AtomicBool::new(false));
        let (agent, hud, lat) = (self.deps.agent.clone(), self.deps.hud.clone(), self.deps.lat.clone());
        let turn_cancel = cancel.clone();
        let reading = Arc::new(Mutex::new(None));
        let receipt = reading.clone();
        let focus = self.question.take();
        let (mut replied, reply) = tokio::sync::oneshot::channel();
        let voice_request = matches!(input, Input::HandsFree(..) | Input::Speech(..));
        let reply = (voice_request && !self.free_paused && hands_free::enabled(&config::get())).then_some(reply);
        let check_intent = input.needs_voice_filter();
        let look = self.look_target.take().filter(|_| ptt);
        let desktop = self.deps.desktop.clone();
        let voice = self.deps.voice.clone();
        let task = tokio::spawn(async move {
            let tap = matches!(input, Input::Notifications);
            let mut dialogue = Dialogue::default();
            let text = match input {
                Input::Notifications => String::new(),
                Input::Resume(id) => return agent.resume_mission(&id, &turn_cancel),
                Input::HandsFree(text, previous) => {
                    dialogue = previous;
                    if !hands_free::enabled(&config::get()) || !hud::session_unlocked() || !hud::visible() { return; }
                    text
                }
                Input::Text(text) => {
                    lat.event("inject", json!({ "chars": text.chars().count() }));
                    text
                }
                Input::Speech(samples, _) => {
                    let stopped = turn_cancel.clone();
                    match tokio::task::spawn_blocking(move || stt::transcribe_loaded(&samples, || stopped.load(Ordering::Acquire))).await {
                        Ok(Ok(text)) => {
                            lat.event("stt_end", json!({ "ms": t0.elapsed().as_millis(), "chars": text.chars().count() }));
                            // Uniquement après transcription finale de la touche agent.
                            // Ni les réponses de confirmation ni la dictée ne passent ici.
                            if hands_free::ends_exchange(&text, &config::get().audio.end_phrases) { return; }
                            text
                        }
                        Ok(Err(_)) | Err(_) => {
                            lat.event("stt_error", json!({"code":"stt_run"}));
                            return hud.status(hud::State::Error, stt::load_error());
                        }
                    }
                }
            };
            if voice.faults.failed() || turn_cancel.load(Ordering::Acquire) { return; }
            let (ask, next) = mission_questions(&text);
            if ask || (tap && crate::inbox::visible_count() == 0) {
                let mut receipt = receipt.lock().expect("question");
                if turn_cancel.load(Ordering::Acquire) || !hud::session_unlocked() { return; }
                if let Some(q) = choose_question(crate::subagents::questions(), focus.as_ref(), next) {
                    let prompt = crate::inbox::Reading::question(q);
                    hud.status(hud::State::Thinking, tr("question de mission", "mission question"));
                    voice.say_reading(&prompt.text);
                    *receipt = Some(prompt);
                } else if ask { voice.say(tr("Aucune question en attente.", "No pending questions.")); }
                return;
            }
            if let Some(answer) = question_answer(&text).filter(|_| focus.is_some() || crate::subagents::waiting() > 0) {
                let _order = receipt.lock().expect("question");
                if turn_cancel.load(Ordering::Acquire) || !hud::session_unlocked() { return; }
                let response = match focus {
                    Some(q) => match crate::subagents::answer(&q, answer, agent.tools.clone()) {
                        Ok(()) => crate::tr_fmt!("Mission {} reprise.", "Mission {} resumed.", q.id),
                        Err(e) => e.to_string(),
                    },
                    None => tr("Dites d’abord « Questions » pour choisir la mission.", "First say “Questions” to select a mission.").into(),
                };
                if !turn_cancel.load(Ordering::Acquire) { voice.say(&response); }
                return;
            }
            if tap || asks_for_notifications(&text) {
                let batch = crate::inbox::read();
                // Ce verrou ordonne la mise en file audio et l'annulation.
                let mut receipt = receipt.lock().expect("notification");
                if turn_cancel.load(Ordering::Acquire) { return; }
                if let Some(batch) = batch {
                    hud.status(hud::State::Thinking, tr("lecture des notifications", "reading notifications"));
                    voice.say_reading(&batch.text);
                    *receipt = Some(batch);
                } else if !text.is_empty() {
                    voice.say(tr("Aucune notification disponible.", "No notifications available."));
                }
                return;
            }
            // Le pré-roll ou le bip peut franchir le seuil audio sans contenir
            // de mots. Laisser follow_turn revenir au repos et réarmer « Albert ».
            if text.trim().is_empty() { return; }
            hud.status(hud::State::Thinking, &format!("« {text} »"));
            if let Some(time) = asks_for_clock(&text) {
                // Même verrou que les notifications : l'annulation suit toujours la mise en file.
                let _order = receipt.lock().expect("notification");
                if turn_cancel.load(Ordering::Acquire) { return; }
                voice.say(&clock_reply(time, chrono::Local::now().naive_local(), crate::i18n::language()));
                let _ = replied.send((TurnReply::Spoken, Dialogue::default()));
                return;
            }
            if agent.look(&text, look, desktop, turn_cancel.clone()).await { return; }
            if let Some(outcome) = agent.turn_from(text, turn_cancel.clone(), check_intent, &mut dialogue).await {
                // Pendant la synthèse, seulement si le tour peut encore relancer l'écoute.
                // Fermer le récepteur (appui, dictée, confirmation) annule aussi la requête.
                if replied.is_closed() || turn_cancel.load(Ordering::Acquire) { return; }
                if outcome == TurnReply::Spoken && config::get().decision.filter_follow_up {
                    if !hands_free::enabled(&config::get()) || !hud::session_unlocked() || !hud::visible() { return; }
                    tokio::select! {
                        biased;
                        _ = replied.closed() => return,
                        keep = agent.keep_listening(&dialogue, &turn_cancel) => if !keep { return; },
                    }
                }
                let _ = replied.send((outcome, dialogue));
            }
        });
        self.turn = Some(Turn { started: t0, ptt, task, cancel, reading, reply });
    }

    fn start_agenda(&mut self) {
        if let Some(job) = self.agenda.take() { job.abort(); }
        let cfg = config::get();
        if self.agent_ready && cfg.notifications.enabled && cfg.notifications.agenda {
            self.agenda = Some(tokio::spawn(crate::agenda_watch::run(self.deps.agent.tools.clone())));
        }
    }

    fn check_alerts(&mut self) {
        if self.question.is_some() && !crate::hud::session_unlocked() { self.question = None; }
        if self.deps.confirm.is_pending() && !crate::hud::session_unlocked() {
            self.escape(None);
            return;
        }
        let time = chrono::Utc::now().timestamp();
        let jumped = !(0..=3).contains(&(time - self.last_check));
        self.last_check = time;
        let busy = self.state != State::Ready || self.dictating.is_some() || self.deps.confirm.is_pending()
            || self.listener.as_ref().is_some_and(hands_free::Session::busy)
            || self.deps.voice.playing() || self.deps.voice.synthesizing();
        if crate::inbox::tick(busy, jumped, &self.deps.voice) { self.start_agenda(); }
        let interrupted = self.turn.as_ref().is_some_and(|t| t.reading.lock().expect("notification").as_ref().is_some_and(|reading| {
            !crate::hud::session_unlocked() || match &reading.question {
                Some(q) => !crate::subagents::questions().contains(q),
                None => crate::inbox::visible_count() == 0,
            }
        }));
        if interrupted {
            self.cancel_turn("notification_interrompue", None);
            self.set_ready(&ready_hint(&config::get()));
        }
    }

    /// Ne jamais remplacer une confirmation, une erreur précédente ou un tour
    /// en cours par le résultat tardif de la préparation en arrière-plan.
    fn follow_transcription(&self) {
        let Some((id, progress, ms)) = stt::advance() else { return };
        let code = match progress {
            Load::Preparing => return,
            Load::Loaded => "stt_loaded",
            Load::Slow => "stt_slow",
            Load::Failed => "stt_init",
        };
        let failed = progress == Load::Failed;
        let event = if failed { "stt_error" } else { "stt_load" };
        self.deps.lat.event(event, json!({"code":code, "ms":ms, "whisper":id.starts_with("whisper-"), "cuda_kit":crate::cuda::available()}));
        if !self.agent_ready || self.state != State::Ready || self.dictating.is_some() || self.deps.hud.state() != hud::State::Ready { return; }
        let cfg = config::get();
        if crate::models::transcription_pack(&cfg.audio.transcription).is_ok_and(|pack| pack.id == id) {
            self.deps.hud.status(if failed { hud::State::Error } else { hud::State::Ready }, &ready_hint(&cfg));
        }
    }

    /// Un transfert ne reconnecte pas les outils et ne remplace jamais la configuration.
    fn use_downloads(&mut self) {
        self.drop_listener();
        if self.audio_lost() { return; }
        let cfg = config::get();
        stt::prepare(crate::models::transcription_pack(&cfg.audio.transcription).ok());
        let warning = self.deps.voice.configure(&cfg.voice);
        self.error_until = None;
        if !self.agent_ready { return; }
        match warning {
            Some(e) => self.deps.hud.status(hud::State::Error, &e),
            None => self.set_ready(&ready_hint(&cfg)),
        }
    }

    fn tick(&mut self) {
        self.finish_mcp();
        if self.audio_lost() { return; }
        self.follow_transcription();
        if let Some(live) = &mut self.ptt_live {
            if self.deps.hud.state() == hud::State::Listening
                && !self.deps.confirm.is_pending() && self.deps.confirm.available() {
                live.tick(&self.deps, None);
            } else {
                self.ptt_live = None;
                self.deps.hud.live_text("", None);
            }
        }
        // Une pression brève lit les notifications : ne pas couper le son pour elle.
        let held = self.pressed.elapsed();
        if self.dictating.is_some() || (self.state == State::Listening && held >= TAP) {
            self.mute.update(Some(held));
        }
        if self.dictating.is_some() {
            let ended = {
                let audio = self.deps.audio_state.lock().expect("audio");
                speech::phrase_ended(&audio.capture, self.deps.native_rate, config::get().dictation.silence_ms)
            };
            if ended {
                self.flush_dictation();
            }
        }
        if let State::Working { speaking } = self.state {
            self.follow_turn(speaking);
        }
        self.listen_idle();
    }

    /// Suit l'avancement du tour : file non vide, puis fin (tâche finie, plus rien
    /// à synthétiser ni à jouer).
    fn follow_turn(&mut self, speaking: bool) {
        self.follow_turn_with(speaking, crate::inbox::finish);
    }

    fn follow_turn_with(&mut self, speaking: bool, acknowledge: impl FnOnce(crate::inbox::Reading)) {
        if let Some(turn) = &mut self.turn {
            if turn.reply.is_some() && (self.dictating.is_some() || self.deps.confirm.is_pending()
                || !self.deps.confirm.available() || self.deps.hud.state() == hud::State::Error) {
                turn.reply = None;
            }
        }
        let playing = self.deps.voice.playing();
        if !speaking && playing {
            self.state = State::Working { speaking: true };
            if !matches!(self.deps.hud.state(), hud::State::Confirm | hud::State::Error) {
                self.deps.hud.status(hud::State::Speaking, "");
            }
        }
        let finished = self.turn.as_ref().is_none_or(|t| t.task.is_finished());
        if finished && !playing && !self.deps.voice.synthesizing() && !self.deps.voice.playing() {
            if self.audio_lost() { return; }
            if let Some(mut turn) = self.turn.take() {
                let timing = self.deps.voice.speech_timing();
                self.deps.lat.event("turn_done", turn_stats(turn.started, turn.ptt, timing));
                if self.deps.voice.delivery_ok() && !turn.cancel.load(Ordering::Acquire) {
                    let reading = turn.reading.lock().expect("notification").take();
                    if let Some(mut batch) = reading {
                        // Une lecture de notifications exige toujours un son effectivement joué.
                        if timing.callback.is_some() {
                            if let Some(q) = batch.question.take() {
                                if crate::hud::session_unlocked() && crate::subagents::questions().contains(&q) {
                                    self.question = Some(q);
                                    if turn.reply.is_some() { self.follow_up_until = Some((Instant::now() + Duration::from_secs(2), Dialogue::default())); }
                                }
                            } else {
                                let context = std::mem::take(&mut batch.context);
                                acknowledge(batch);
                                self.deps.agent.conversation.record_reading(context);
                            }
                        }
                    } else {
                        // Seule une action explicitement terminée sans voix dispense du reçu audio.
                        if let Some((outcome, dialogue)) = turn.reply.as_mut().and_then(|q| q.try_recv().ok()) {
                            if outcome == TurnReply::SilentAction || timing.callback.is_some() {
                                self.follow_up_until = Some((Instant::now() + Duration::from_secs(2), dialogue));
                            }
                        }
                    }
                }
            }
            self.deps.desktop.release();
            self.state = State::Ready;
            // Une erreur reste affichée jusqu'à la demande suivante, ou
            // `ERROR_HOLD` avant la veille. Relance permise : pas de Prêt
            // intermédiaire, l’écoute affiche son témoin.
            if self.deps.hud.state() == hud::State::Error {
                self.error_until = Some(Instant::now() + ERROR_HOLD);
            } else {
                match self.deps.voice.delivery_error() {
                    Some(message) => self.deps.hud.status(hud::State::Error, message),
                    None if self.follow_up_until.is_some()
                        && matches!(self.deps.hud.state(), hud::State::Speaking | hud::State::Thinking) => (),
                    None => self.deps.hud.status(hud::State::Ready, &ready_hint(&config::get())),
                }
            }
        }
    }

    fn on_ptt(&mut self, ev: PtEvent, received: Instant) {
        let (trigger, down) = match ev {
            PtEvent::KeyDown { vkey } => (Trigger::Key(vkey), true),
            PtEvent::KeyUp { vkey } => (Trigger::Key(vkey), false),
            PtEvent::MouseDown { button } => (button.into(), true),
            PtEvent::MouseUp { button } => (button.into(), false),
        };
        // Une touche tenue se répète : seul le premier appui change l'état.
        let changed = if down { self.down.insert(trigger) } else { self.down.remove(&trigger) };
        if trigger == Trigger::Key(VK_ESCAPE) {
            if down {
                self.escape(Some(received));
            }
            return;
        }
        // Un appui après le bip est une annulation, pas une capture PTT :
        // consommer aussi répétitions et relâchement, même pour un clic très bref.
        if self.cancel_press {
            if !keys::active(&config::get().keys.agent, &self.down) {
                self.cancel_press = false;
                crate::keyblock::clear();
            }
            return;
        }
        // La fenêtre de réglages enregistre une combinaison : rien ne se déclenche.
        if !changed || keys::capture_feed(&self.down) || self.audio_lost() {
            return;
        }
        if down && !self.deps.confirm.is_pending() && self.listener.as_ref().is_some_and(hands_free::Session::awake) {
            if let Some(chord) = keys::active_chord(&config::get().keys.agent, &self.down) {
                self.hold_chord(&chord, false);
                self.cancel_press = true;
                if let Some(s) = &self.listener { s.trace(&self.deps, received, "hf_cancel"); }
                self.drop_listener();
                self.deps.audio_state.lock().expect("audio").preroll.clear();
                self.set_ready(tr("Écoute annulée", "Listening cancelled"));
                return;
            }
        }
        // Au repos, écarte une touche dont le relâchement n'a pas été vu. Pas
        // pendant un enregistrement : les touches de la combinaison sont alors
        // retenues ou relâchées pour Windows, alors que les doigts y sont encore.
        let recording = self.state == State::Listening || self.dictating.is_some();
        if !recording {
            self.down.retain(|t| keys::is_pressed(*t));
        }
        let cfg = config::get();
        let agent = keys::active_chord(&cfg.keys.agent, &self.down);
        let dictation = if self.dictating.is_none() && self.deps.confirm.is_pending() { None }
            else { keys::active_chord(&cfg.keys.dictation, &self.down) };
        // Un seul enregistrement à la fois : écoute ou dictée.
        if self.dictating.is_some() && dictation.is_none() {
            self.stop_dictation();
        } else if self.state == State::Listening && agent.is_none() {
            self.stop_listening(received);
        } else if let (false, Some(chord)) = (recording, dictation) {
            if stt::loaded().is_none() {
                if self.state == State::Ready { self.deps.hud.status(hud::State::Ready, &ready_hint(&cfg)); }
                return;
            }
            let Some(target) = crate::desktop::windows::foreground_hwnd().filter(|_| hud::session_unlocked()) else { return };
            if self.hold_chord(&chord, true) { self.start_dictation(received, target); }
        } else if let (false, Some(chord)) = (recording, agent) {
            self.hold_chord(&chord, false);
            self.start_listening(received);
        }
    }

    /// La combinaison vient d'être reconnue. Ses touches sont retenues tant
    /// qu'elle dure : un clavier répète la dernière touche tenue, ce qui
    /// taperait des lettres ou ré-enfoncerait un modificateur. Pour la dictée
    /// (`lift`), elles sont aussi relâchées pour Windows, sinon chaque lettre
    /// tapée deviendrait un raccourci (Ctrl+A, Ctrl+T…).
    fn hold_chord(&self, chord: &[Trigger], lift: bool) -> bool {
        let vks: Vec<u16> = chord.iter().filter_map(|t| if let Trigger::Key(vk) = t { Some(*vk) } else { None }).collect();
        crate::keyblock::block(&vks);
        if lift && !self.deps.desktop.lift_keys(&vks) {
            // Une frappe ou un lot occupe le clavier. Ne pas mettre la dictée
            // en attente sur une cible qui peut changer, ni retarder Échap.
            crate::keyblock::clear();
            return false;
        }
        true
    }

    /// Échap reste disponible pour la capture d’une combinaison, même sans audio.
    fn escape(&mut self, key_at: Option<Instant>) {
        self.question = None;
        self.cancel_press = false;
        keys::capture_cancel();
        crate::keyblock::clear();
        self.dictation_stop.store(true, Ordering::Release);
        self.deps.voice.stop_preview();
        if self.idle() {
            // Échap est global : ne pas couper la veille « Albert » dans une autre application.
            // Annuler en revanche une relance imminente, le bip ou la demande déjà ouverte.
            if key_at.is_none() || self.listener.as_ref().is_none_or(hands_free::Session::awake) {
                self.drop_listener();
            }
            return;
        }
        self.interrupt("escape_stop", key_at);
        self.set_ready(tr("arrêté", "stopped"));
    }

    fn interrupt(&mut self, why: &str, key_at: Option<Instant>) {
        self.drop_listener();
        self.dictating = None;
        self.ptt_live = None;
        self.answering = None;
        self.cancel_turn(why, key_at);
        self.deps.confirm.clear();
        self.mute.update(None);
        let mut audio = self.deps.audio_state.lock().expect("audio");
        audio.recording = false;
        audio.capture.clear();
        audio.preroll.clear();
        self.state = State::Ready;
    }

    /// Vérifier le flux avant le relâchement aussi, sans attendre le tick suivant.
    fn audio_lost(&mut self) -> bool {
        self.audio_lost_at(Instant::now())
    }

    fn audio_lost_at(&mut self, now: Instant) -> bool {
        use audio::input::Change;
        let change = {
            let mut audio = self.deps.audio_state.lock().expect("audio");
            let recording = audio.recording;
            let change = audio.mic.as_mut().and_then(|mic| mic.poll(now, recording, &self.deps.voice.faults));
            if let Some(Change::Restored(rate)) = change {
                // Aucune prise ni pré-roll ne traverse un changement de fréquence.
                self.deps.native_rate = rate;
                audio.preroll_cap = (config::get().audio.preroll_s * rate as f64) as usize;
                audio.preroll.clear();
            }
            change
        };
        if let Some(event) = change {
            let code = match event {
                Change::Lost => "mic_reconnecting",
                Change::Failed => "mic_unavailable",
                Change::Restored(_) => "mic_restored",
            };
            self.deps.lat.event("microphone", json!({"code":code}));
            if matches!(event, Change::Restored(_)) {
                self.audio_stopped = false;
                if self.agent_ready {
                    self.set_ready(tr("Micro reconnecté. Vous pouvez reparler.", "Microphone reconnected. Speak again."));
                }
            }
        }
        let Some(message) = self.deps.voice.faults.message() else { return false };
        if !self.audio_stopped {
            self.audio_stopped = true;
            self.dictation_stop.store(true, Ordering::Release);
            crate::keyblock::clear();
            if self.turn.is_none() { self.deps.voice.silence(); }
            self.interrupt("audio_stop", None);
            self.deps.hud.status(hud::State::Error, message);
        }
        true
    }

    /// Fermer toute demande d'accord en cours ; conserver modèle, outils et conversation.
    fn relanguage(&mut self, lang: crate::i18n::Language) {
        self.escape(None);
        if let Some(pending) = &mut self.pending_reload { pending.language = lang; }
        let cfg = config::set_language(lang);
        Arc::make_mut(&mut self.deps.agent).relanguage(&cfg);
        self.error_until = None;
        match self.deps.voice.configure(&cfg.voice) {
            Some(e) => self.deps.hud.status(hud::State::Error, &e),
            None => self.set_ready(&ready_hint(&cfg)),
        }
    }

    /// Applique de nouveaux réglages : reconstruit l'agent (modèle, outils,
    /// serveurs MCP) en gardant la conversation.
    // Fermer le récepteur annule aussi les connexions devenues obsolètes.
    fn connect_mcp(&mut self, cfg: Arc<Config>) {
        self.connecting = None;
        if !cfg.mcp.values().any(|server| server.enabled) { return; }
        let desktop = self.deps.desktop.clone();
        let path = self.deps.lat.path();
        let (mut tx, rx) = oneshot::channel();
        self.connecting = Some(rx);
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = tx.closed() => (),
                (tools, errors) = crate::tools::Registry::new(&cfg, desktop, path) => {
                    let _ = tx.send((Arc::new(tools), errors.len()));
                }
            }
        });
    }

    fn finish_mcp(&mut self) {
        if self.connecting.is_none() || !self.idle() { return; }
        let result = self.connecting.as_mut().unwrap().try_recv();
        if matches!(result, Err(oneshot::error::TryRecvError::Empty)) { return; }
        self.connecting = None;
        let Ok((tools, errors)) = result else {
            self.deps.lat.event("mcp_error", json!({}));
            return;
        };
        for _ in 0..errors { self.deps.lat.event("mcp_error", json!({})); }
        let agent = Arc::make_mut(&mut self.deps.agent);
        agent.tools = tools;
        agent.relanguage(&config::get());
        crate::inbox::set_readers(Some(&agent.tools));
        self.start_agenda();
    }

    fn defer_for_mission(&self, cfg: &Config) -> bool {
        self.deps.confirm.mission_pending() && !config::get().interrupts_missions(cfg)
    }

    fn reload(&mut self, cfg: Config, refresh: bool) {
        let previous = config::get();
        let reconnect = refresh || !self.agent_ready || previous.mcp != cfg.mcp
            || previous.files != cfg.files || previous.agent.computer_use != cfg.agent.computer_use;
        if reconnect { self.connecting = None; }
        self.escape(None);
        self.error_until = None;
        self.agent_ready = false;
        if let Some(job) = self.agenda.take() { job.abort(); }
        if previous.agent.keep_history != cfg.agent.keep_history || previous.agent.keep_images != cfg.agent.keep_images {
            crate::journal::invalidate();
        }
        if !cfg.agent.keep_history { crate::subagents::pause_history(); }
        if previous.interrupts_missions(&cfg) { crate::subagents::permissions_changed(); }
        self.deps.agent.conversation.set_retention(cfg.agent.keep_history);
        self.deps.hud.status(hud::State::Boot, tr("application des réglages", "applying settings"));
        // Même si la reconnexion échoue, aucune surveillance n'utilise l'ancien registre.
        crate::inbox::set_readers(None);
        let cfg = config::set(cfg);
        crate::inbox::configure(&cfg);
        {
            let mut audio = self.deps.audio_state.lock().expect("audio");
            audio.preroll_cap = (cfg.audio.preroll_s * self.deps.native_rate as f64) as usize;
        }
        self.deps.hud.place();
        let voice_error = self.deps.voice.configure(&cfg.voice);
        stt::prepare(crate::models::transcription_pack(&cfg.audio.transcription).ok());
        let d = &self.deps;
        let tools = if reconnect {
            Arc::new(crate::tools::Registry::local(&cfg, d.desktop.clone(), d.lat.path()))
        } else { d.agent.tools.clone() };
        let built = Agent::build(
            &cfg,
            tools,
            d.voice.clone(),
            d.confirm.clone(),
            d.hud.clone(),
            d.lat.clone(),
            Some(d.agent.conversation.clone()),
        );
        match built {
            Ok(agent) => {
                self.deps.agent = Arc::new(agent);
                crate::inbox::set_readers(Some(&self.deps.agent.tools));
                self.agent_ready = true;
                if reconnect { self.connect_mcp(cfg.clone()); }
                self.start_agenda();
                match voice_error {
                    Some(e) => self.deps.hud.status(hud::State::Error, &e),
                    None => self.set_ready(&crate::tr_fmt!("réglages appliqués · {}", "settings applied · {}", ready_hint(&cfg))),
                }
                self.state = State::Ready;
            }
            Err(e) => {
                self.connecting = None;
                self.state = State::Ready;
                self.deps.lat.event("reload_error", json!({}));
                self.deps.hud.status(hud::State::Error, &crate::tr_fmt!("réglages : {e:#}", "settings: {e:#}"));
            }
        }
    }
}

/// L’autorisation de dicter vaut pour la fenêtre de départ. Le relâchement
/// envoie la dernière phrase, Échap invalide aussi celles déjà dans la file.
struct Dictation {
    samples: Vec<f32>,
    target: i64,
    cancelled: Arc<AtomicBool>,
    faults: audio::StreamFaults,
}

impl Dictation {
    fn stopped(&self, current: Option<i64>, unlocked: bool) -> bool {
        self.faults.failed() || !unlocked || current != Some(self.target) || self.cancelled.load(Ordering::Acquire)
    }
}

fn spawn_dictation_worker(desktop: Arc<Desktop>, lat: Arc<LatencyLog>) -> mpsc::UnboundedSender<Dictation> {
    let (tx, mut rx) = mpsc::unbounded_channel::<Dictation>();
    std::thread::spawn(move || {
        while let Some(phrase) = rx.blocking_recv() {
            let stopped = || phrase.stopped(crate::desktop::windows::foreground_hwnd(), hud::session_unlocked());
            if stopped() { continue; }
            let started = Instant::now();
            let text = match stt::transcribe_loaded(&phrase.samples, stopped) {
                Ok(text) => text,
                Err(_) => {
                    lat.event("stt_error", json!({"code":"stt_run"}));
                    continue;
                }
            };
            if text.is_empty() || stopped() { continue; }
            let typed = desktop.type_dictation(&format!("{text} "), config::get().dictation.type_delay_ms, &stopped);
            lat.event(
                "dictation",
                json!({ "ms": started.elapsed().as_millis(), "chars": text.chars().count(), "ok": typed.is_ok() }),
            );
        }
    });
    tx
}

pub async fn run(deps: Deps, mut reload_rx: mpsc::UnboundedReceiver<(Config, Reload)>) -> Result<()> {
    // Toutes les touches sont surveillées : une combinaison peut contenir
    // n'importe laquelle, et les réglages changent sans redémarrer. Les clics
    // gauche et droit ne le sont pas.
    let (ptt_std_rx, mut ptt_handle) = rawinput::start(PttConfig {
        mouse_buttons: vec![MouseButton::Middle, MouseButton::X1, MouseButton::X2],
        // Les entrées injectées par l'agent ne déclenchent rien.
        injection_tag: crate::desktop::input::INPUT_TAG,
    })?;
    let (ptt_tx, mut ptt_rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for ev in ptt_std_rx {
            // Inclure l'attente de l'orchestrateur, pas celle du pilote Windows.
            if ptt_tx.send((ev, Instant::now())).is_err() {
                break;
            }
        }
    });
    let (inject_tx, mut inject_rx) = mpsc::unbounded_channel();
    let _ = INJECT.set(Injection { tx: inject_tx, faults: deps.voice.faults.clone() });
    crate::inbox::configure(&config::get());
    crate::inbox::set_readers(Some(&deps.agent.tools));
    let watches = tokio::spawn(crate::inbox::watch::run());
    let mut alerts = tokio::time::interval(Duration::from_millis(500));
    alerts.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut tick = tokio::time::interval(Duration::from_millis(50));

    let dictation = spawn_dictation_worker(deps.desktop.clone(), deps.lat.clone());
    let mut orch = Orchestrator::new(deps, dictation);
    orch.connect_mcp(config::get());
    orch.start_agenda();
    let mut downloads = false;
    let mut deferred_apply: Option<Config> = None;
    let mut deferred_refresh = false;
    stt::prepare(crate::models::transcription_pack(&config::get().audio.transcription).ok());
    if !orch.audio_lost() {
        orch.set_ready(&ready_hint(&config::get()));
        orch.deps.lat.event("app_ready", json!({}));
    }

    loop {
        tokio::select! {
            // Une touche déjà en file prime sur une transcription terminée au même tick.
            biased;
            ev = ptt_rx.recv() => match ev {
                Some((ev, received)) => orch.on_ptt(ev, received),
                None => break,
            },
            _ = tick.tick() => orch.tick(),
            Some(request) = inject_rx.recv(), if orch.idle() => orch.start_turn(request),
            _ = alerts.tick() => orch.check_alerts(),
            Some((cfg, mode)) = reload_rx.recv() => match mode {
                Reload::Erase(kind, reply) => {
                    if !reply.is_closed() {
                        let status = if !orch.idle() {
                            Erased::Busy
                        } else {
                            erase_idle(kind, &orch.deps.lat, Some(&orch.deps.agent.conversation))
                        };
                        let _ = reply.send(status);
                    }
                }
                Reload::Language => {
                    if let Some(pending) = &mut deferred_apply { pending.language = cfg.language; }
                    orch.relanguage(cfg.language);
                }
                Reload::Models => downloads = true,
                // Reconnexion et rechargement par outil ne doivent jamais
                // rétablir les permissions d'une copie placée dans la file.
                Reload::Now if orch.defer_for_mission(&cfg) => {
                    // Seul le dernier Appliquer explicite compte. Un rechargement
                    // demandé par outil ne doit jamais pouvoir le remplacer.
                    orch.pending_reload = None;
                    deferred_apply = Some(cfg);
                    APPLY_WAITING.store(true, Ordering::Release);
                }
                Reload::Refresh if orch.deps.confirm.mission_pending() => {
                    deferred_refresh = true;
                    deferred_apply.get_or_insert_with(|| (*config::get()).clone());
                    APPLY_WAITING.store(true, Ordering::Release);
                }
                Reload::AfterTurn if deferred_apply.is_some() => (),
                Reload::Refresh => orch.reload((*config::get()).clone(), true),
                Reload::AfterTurn if !cfg.same_protected_settings(&config::get()) => (),
                Reload::AfterTurn if !orch.idle() => orch.pending_reload = Some(cfg),
                _ => {
                    // Appliquer réarme aussi une écoute suspendue à la voix.
                    if matches!(mode, Reload::Now) {
                        deferred_apply = None;
                        deferred_refresh = false;
                        APPLY_WAITING.store(false, Ordering::Release);
                        orch.free_paused = false;
                    }
                    orch.pending_reload = None;
                    downloads = false;
                    orch.reload(cfg, matches!(mode, Reload::AfterTurn));
                }
            },
        }
        orch.audio_lost();
        if orch.idle() {
            if let Some(cfg) = deferred_apply.take() {
                orch.free_paused = false;
                orch.reload(cfg, deferred_refresh);
                deferred_refresh = false;
                APPLY_WAITING.store(false, Ordering::Release);
            } else if let Some(cfg) = orch.pending_reload.take() {
                if cfg.same_protected_settings(&config::get()) { orch.reload(cfg, true); }
            } else if downloads {
                orch.use_downloads();
            }
            downloads = false;
        }
    }
    orch.drop_listener();
    watches.abort();
    if let Some(job) = orch.agenda.take() { job.abort(); }
    orch.dictation_stop.store(true, Ordering::Release);
    orch.mute.update(None);
    ptt_handle.stop();
    orch.cancel_turn("orch_stop", None);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_bypasses_the_decider_but_a_hands_free_reply_does_not() {
        assert!(!Input::Speech(vec![0.1], Instant::now()).needs_voice_filter());
        assert!(Input::HandsFree("Continue".into(), Dialogue::default()).needs_voice_filter());
        assert!(!Input::Text("Continue".into()).needs_voice_filter());
        assert!(!Input::Notifications.needs_voice_filter());
        assert!(!Input::Resume("s1".into()).needs_voice_filter());
    }

    #[test]
    fn live_audio_skips_preroll_and_copies_only_recent_speech_at_most_every_700_ms() {
        let mut live = LiveText { skip: 300, ..Default::default() };
        let mut audio = vec![0.9; 300];
        audio.extend([0.3; 699]);
        assert!(live.snapshot(&audio, 1000).is_none());
        audio.push(0.3);
        assert_eq!(live.snapshot(&audio, 1000).unwrap(), vec![0.3; 700]);
        audio.extend([0.4; 699]);
        assert!(live.snapshot(&audio, 1000).is_none());
        audio.extend([0.5; 20_000]);
        assert_eq!(live.snapshot(&audio, 1000).unwrap(), vec![0.5; 6000]);
        assert_eq!(audio.len(), 21_699, "la passe finale garde tout l’audio");
    }

    #[tokio::test]
    async fn repeated_letters_never_replace_the_last_readable_preview() {
        Deps::simulated(async |d, _, messages| {
            d.hud.status(hud::State::Listening, "");
            let mut live = LiveText::default();
            for hypothesis in ["Je voudrais", "pppppppppp", "Je voudrais PPPpppp", "p p p p p p", "appeler Paul à 10 000 000"] {
                let (tx, rx) = oneshot::channel();
                live.pending = Some(rx);
                tx.send(hypothesis.into()).unwrap();
                live.tick(&d, None);
            }
            let seen: Vec<_> = messages.try_iter().filter_map(|m| match m {
                hud::AppMsg::Live { text, .. } => Some(text), _ => None,
            }).collect();
            assert_eq!(seen, ["Je voudrais", "appeler Paul à 10 000 000"]);
            assert!(!live.hidden);
        }).await;
    }

    #[tokio::test]
    async fn ptt_preview_is_local_and_expires_on_release_escape_or_sensitive_text() {
        Deps::simulated(async |deps, _, messages| {
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let start = Instant::now();
            for escape in [false, true] {
                orch.start_listening(start);
                messages.try_iter().for_each(drop);
                let (tx, rx) = oneshot::channel();
                orch.ptt_live.as_mut().unwrap().pending = Some(rx);
                orch.tick();
                assert!(messages.try_recv().is_err());
                tx.send("provisoire f4-private".into()).unwrap();
                orch.tick();
                assert!(matches!(messages.try_recv(), Ok(hud::AppMsg::Live { text, presented: None }) if text == "provisoire f4-private"));
                assert!(orch.turn.is_none());
                let (late, rx) = oneshot::channel();
                orch.ptt_live.as_mut().unwrap().pending = Some(rx);
                if escape { orch.escape(Some(start)); } else { orch.stop_listening(start + Duration::from_secs(2)); }
                assert!(orch.idle() && orch.ptt_live.is_none() && late.is_closed());
                assert!(!messages.try_iter().any(|m| matches!(m, hud::AppMsg::Live { .. })));
            }
            orch.start_listening(start);
            let (tx, rx) = oneshot::channel();
            orch.ptt_live.as_mut().unwrap().pending = Some(rx);
            tx.send("password=f4-private-123".into()).unwrap();
            orch.tick();
            assert!(orch.ptt_live.as_ref().unwrap().hidden);
            assert!(matches!(messages.try_iter().last(), Some(hud::AppMsg::Live { text, .. }) if text.is_empty()));
            orch.escape(Some(start));
        }).await;
    }

    #[tokio::test]
    async fn talk_key_mutes_a_hold_not_a_tap_and_restores_on_release_or_cancel() {
        use crate::sysaudio::simulated_calls as calls;
        Deps::simulated(async |deps, _, _| {
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let mut cfg = (*config::get()).clone();
            cfg.dictation.mute_output = true;
            cfg.audio.cues = false;
            calls();
            config::TEST_CONFIG.sync_scope(cfg.clone().into(), || {
                // Appui bref : aucune coupure, même au tick suivant le relâchement.
                let now = Instant::now();
                orch.start_listening(now - Duration::from_millis(150));
                orch.tick();
                orch.stop_listening(now);
                orch.tick();
                assert!(calls().is_empty());
                for cancel in [false, true] {
                    orch.start_listening(Instant::now() - Duration::from_secs(1));
                    orch.tick();
                    orch.tick();
                    assert_eq!(calls(), [true]);
                    if cancel { orch.escape(Some(Instant::now())); }
                    else { orch.stop_listening(Instant::now()); }
                    assert_eq!(calls(), [false]);
                    orch.tick();
                    assert!(orch.idle() && calls().is_empty());
                }
                orch.start_dictation(Instant::now() - Duration::from_secs(1), 42);
                orch.tick();
                assert_eq!(calls(), [true]);
                orch.stop_dictation();
                assert_eq!(calls(), [false]);
            });
            cfg.dictation.mute_output = false;
            config::TEST_CONFIG.sync_scope(cfg.into(), || {
                orch.start_listening(Instant::now() - Duration::from_secs(1));
                orch.tick();
                orch.stop_listening(Instant::now());
                assert!(calls().is_empty());
            });
        }).await;
    }

    #[tokio::test]
    async fn dictation_and_confirmation_never_start_a_preview() {
        Deps::simulated(async |deps, _, messages| {
            let mut cfg = (*config::get()).clone();
            cfg.dictation.mute_output = false;
            config::TEST_CONFIG.scope(cfg.into(), async {
                let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
                let now = Instant::now();
                orch.start_dictation(now, 42);
                orch.tick();
                assert!(orch.ptt_live.is_none());
                orch.escape(Some(now));
                let confirm = orch.deps.confirm.clone();
                let mut prompt = Box::pin(confirm.ask("Lire ?", "Lire A ?"));
                assert!(futures::poll!(&mut prompt).is_pending());
                orch.start_listening(now);
                orch.tick();
                assert!(orch.answering.is_some() && orch.ptt_live.is_none());
                orch.escape(Some(now));
                assert!(!prompt.await);
                assert!(!messages.try_iter().any(|m| matches!(m, hud::AppMsg::Live { .. })));
            }).await;
        }).await;
    }

    #[tokio::test]
    async fn missing_input_cancels_the_take_and_rearms_after_real_packets_only() {
        Deps::simulated(async |deps, _, messages| {
            let start = Instant::now();
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let state = orch.deps.audio_state.clone();
            state.lock().unwrap().mic = Some(audio::input::Mic::new(tx, start));
            state.lock().unwrap().preroll.extend([0.3; 8000]);
            orch.start_listening(start);
            assert!(orch.take_recording().is_none(), "aucun paquet depuis l’appui");
            {
                // Même une prise partielle exploitable doit être jetée.
                let mut audio = state.lock().unwrap();
                audio.capture = vec![0.4; 8000];
                audio.preroll.push_back(0.1);
            }
            messages.try_iter().for_each(drop);
            let lost = start + Duration::from_millis(550);
            assert!(orch.audio_lost_at(lost));
            let id = rx.try_recv().unwrap();
            assert!(orch.idle() && orch.ptt_live.is_none() && !orch.deps.confirm.available());
            assert_eq!(orch.deps.hud.state(), hud::State::Error);
            {
                let audio = state.lock().unwrap();
                assert!(!audio.recording && audio.capture.is_empty() && audio.preroll.is_empty());
            }
            let status = messages.try_iter().filter(|m| matches!(m, hud::AppMsg::Status {state: hud::State::Error, ..})).count();
            assert_eq!(status, 1);
            for i in 1..=15 {
                assert!(orch.audio_lost_at(lost + Duration::from_millis(i * 50)));
            }
            assert!(messages.try_recv().is_err() && rx.try_recv().is_err());
            let back = lost + Duration::from_secs(1);
            state.lock().unwrap().mic.as_mut().unwrap().simulate_packet(id, back, 48_000);
            assert!(orch.audio_lost_at(back));
            let stable = back + Duration::from_millis(250);
            state.lock().unwrap().mic.as_mut().unwrap().simulate_packet(id, stable, 48_000);
            assert!(!orch.audio_lost_at(stable));
            assert!(orch.idle() && !orch.audio_stopped && orch.deps.confirm.available());
            assert_eq!(orch.deps.native_rate, 48_000);
            assert_eq!(orch.deps.hud.state(), hud::State::Ready);
            orch.start_listening(stable);
            assert!(state.lock().unwrap().recording && orch.turn.is_none());
            orch.escape(Some(stable));
            let log = std::fs::read_to_string(orch.deps.lat.path()).unwrap();
            assert_eq!(log.matches("mic_reconnecting").count(), 1);
            assert_eq!(log.matches("mic_restored").count(), 1);
            assert!(!log.contains("llm_request"));
        }).await;
    }

    #[tokio::test]
    async fn mic_stall_rejects_pending_approval_and_never_resurrects_it() {
        Deps::simulated(async |deps, _, _| {
            let confirm = deps.confirm.clone();
            let mut asking = Box::pin(confirm.ask("Read?", "Read A?"));
            assert!(futures::poll!(&mut asking).is_pending());
            let id = confirm.simulated_press();
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let now = Instant::now();
            orch.deps.audio_state.lock().unwrap().mic = Some(audio::input::Mic::new(tx, now));
            assert!(orch.audio_lost_at(now + Duration::from_secs(2)));
            assert!(rx.try_recv().is_ok() && !confirm.available() && !confirm.is_pending());
            confirm.answer(id, Some(true));
            assert!(!asking.await);
        }).await;
    }

    #[tokio::test]
    async fn stream_loss_interrupts_capture_without_reporting_silence() {
        Deps::simulated(async |deps, _, messages| {
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            orch.start_listening(Instant::now() - Duration::from_secs(1));
            orch.deps.voice.faults.on_error(audio::Stream::Input, cpal::StreamError::DeviceNotAvailable);
            orch.tick();
            assert!(orch.state == State::Ready, "lost microphone left the PTT recording");
            assert!(!orch.deps.audio_state.lock().unwrap().recording);
            assert_eq!(orch.deps.hud.state(), hud::State::Error);
            let Some(hud::AppMsg::Status { detail, .. }) = messages.try_iter().last() else { panic!() };
            assert!(detail.contains(tr("Micro", "Microphone")) && detail.contains(tr("relancez", "restart")));
        }).await;
    }

    #[tokio::test]
    async fn stream_loss_unblocks_work_and_cancels_pending_dictation() {
        Deps::simulated(async |deps, queue, messages| {
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let cancel = Arc::new(AtomicBool::new(false));
            orch.state = State::Working { speaking: true };
            orch.turn = Some(Turn {
                started: Instant::now(), ptt: true, cancel: cancel.clone(),
                task: tokio::spawn(std::future::pending()), reading: Arc::default(), reply: None,
            });
            orch.dictating = Some(42);
            orch.pending_reload = Some((*config::get()).clone());
            queue.lock().unwrap().push(0, vec![0.4].into());
            assert!(orch.deps.voice.playing());
            orch.deps.voice.faults.on_error(audio::Stream::Output, cpal::StreamError::BackendSpecific {
                err: cpal::BackendSpecificError { description: "f4-private".into() },
            });
            orch.tick();
            assert!(orch.state == State::Ready && orch.turn.is_none(), "dead output blocked the turn");
            assert!(cancel.load(Ordering::Acquire) && queue.lock().unwrap().chunks.is_empty());
            assert!(orch.dictating.is_none() && orch.dictation_stop.load(Ordering::Acquire));
            assert!(orch.idle() && orch.pending_reload.is_some());
            let Some(hud::AppMsg::Status { state, detail, .. }) = messages.try_iter().last() else { panic!() };
            assert_eq!(state, hud::State::Error);
            assert!(detail.contains(tr("Sortie audio", "Audio output")) && !detail.contains("f4-private"));
        }).await;
    }

    #[test]
    fn stream_loss_rejects_written_requests_without_closing_shortcuts() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let input = Injection { tx, faults: Default::default() };
        assert!(input.submit(Input::Text("before".into())));
        assert!(matches!(rx.try_recv(), Ok(Input::Text(s)) if s == "before"));
        input.faults.on_error(audio::Stream::Output, cpal::StreamError::DeviceNotAvailable);
        assert!(!input.submit(Input::Resume("s1".into())));
        assert!(rx.is_empty() && !input.tx.is_closed());
    }

    #[tokio::test]
    async fn pending_mcp_keeps_local_tools_and_stale_results_cannot_replace_them() {
        Deps::simulated(async |deps, _, _| {
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let local = orch.deps.agent.tools.clone();
            let (stale, rx) = oneshot::channel();
            orch.connecting = Some(rx);
            orch.finish_mcp();
            assert!(orch.idle() && orch.agent_ready && orch.connecting.is_some());
            orch.connect_mcp(Arc::new(Config::default()));
            assert!(stale.send((local.clone(), 0)).is_err());
            assert!(orch.connecting.is_none());
            assert!(Arc::ptr_eq(&orch.deps.agent.tools, &local));
        }).await;
    }

    #[tokio::test]
    async fn apply_preserves_pending_mission_question_until_answer() {
        Deps::simulated(async |deps, _, _| {
            let confirm = deps.confirm.clone();
            let mut asking = Box::pin(confirm.ask_for("Read?", "Read A?", true));
            assert!(futures::poll!(&mut asking).is_pending());
            let orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            let mut cfg = (*config::get()).clone();
            assert!(orch.defer_for_mission(&cfg));
            cfg.voice.natural_phrasing = !cfg.voice.natural_phrasing;
            assert!(orch.defer_for_mission(&cfg));
            cfg.files.ask_powershell = !cfg.files.ask_powershell;
            assert!(!orch.defer_for_mission(&cfg));
            let id = confirm.simulated_press();
            confirm.answer(id, Some(true));
            assert!(asking.await);
            assert!(!confirm.mission_pending());
        }).await;
    }

    #[tokio::test]
    async fn stream_loss_before_release_cancels_the_prompt_and_allows_idle_settings() {
        Deps::simulated(async |deps, _, messages| {
            let confirm = deps.confirm.clone();
            let mut asking = Box::pin(confirm.ask("Read?", "Read A?"));
            assert!(futures::poll!(&mut asking).is_pending());
            let id = confirm.simulated_press();
            let mut orch = Orchestrator::new(deps, mpsc::unbounded_channel().0);
            orch.answering = Some(id);
            orch.state = State::Listening;
            {
                let mut audio = orch.deps.audio_state.lock().unwrap();
                audio.recording = true;
                audio.preroll.push_back(0.1);
                audio.capture = vec![0.1; 16_000];
            }
            assert!(!orch.idle());
            orch.deps.voice.faults.on_error(audio::Stream::Input, cpal::StreamError::DeviceNotAvailable);
            orch.stop_listening(Instant::now()); // avant le tick de 50 ms
            assert!(orch.idle() && orch.answering.is_none() && !confirm.is_pending());
            confirm.answer(id, Some(true));
            assert!(!asking.await);
            orch.start_turn(Input::Text("f4-private".into()));
            orch.use_downloads();
            orch.tick();
            assert!(orch.idle() && orch.agent_ready);
            assert_eq!(orch.deps.hud.state(), hud::State::Error);
            let audio = orch.deps.audio_state.lock().unwrap();
            assert!(!audio.recording && audio.preroll.is_empty() && audio.capture.is_empty());
            assert!(!messages.try_iter().any(|status| matches!(status,
                hud::AppMsg::Status { state: hud::State::Ready, .. })));
        }).await;
    }

    #[test]
    fn a_late_dictation_cannot_follow_focus_or_survive_escape() {
        let cancelled = Arc::new(AtomicBool::new(false));
        let phrase = Dictation { target: 34, samples: vec![], cancelled: cancelled.clone(), faults: Default::default() };
        assert!(!phrase.stopped(Some(34), true));
        assert!(phrase.stopped(None, true));
        assert!(phrase.stopped(Some(34), false));
        assert!(phrase.stopped(Some(35), true));
        cancelled.store(true, Ordering::Release);
        assert!(phrase.stopped(Some(34), true));
        let next = Dictation { target: 34, samples: vec![], cancelled: Arc::new(AtomicBool::new(false)), faults: Default::default() };
        assert!(!next.stopped(Some(34), true));
        next.faults.on_error(audio::Stream::Input, cpal::StreamError::DeviceNotAvailable);
        assert!(next.stopped(Some(34), true));
        assert!(phrase.stopped(Some(34), true));
    }

    #[test]
    fn speech_measurements_start_at_release_and_keep_missing_values_distinct() {
        let released = Instant::now() - Duration::from_secs(3);
        let at = |ms| Some(released + Duration::from_millis(ms));
        let voice = audio::SpeechTiming { queued: at(0), callback: at(104) };
        let stats = turn_stats(released, true, voice);
        assert_eq!(stats["ptt"], true);
        assert_eq!(stats["queued_ms"], 0);
        assert_eq!(stats["callback_ms"], 104);
        assert_eq!(stats["silent"], false);
        assert!(stats.get("audible_ms").is_none());
        let partial = audio::SpeechTiming { queued: at(42), callback: None };
        let stats = turn_stats(released, true, partial);
        assert_eq!(stats["queued_ms"], 42);
        assert!(stats["callback_ms"].is_null());
        assert_eq!(stats["silent"], true);
        let stale = turn_stats(released + Duration::from_secs(1), false, voice);
        assert!(stale["queued_ms"].is_null() && stale["callback_ms"].is_null());
        assert_eq!(stale["ptt"], false);
    }

    #[test]
    fn questions_cycle_without_consuming_decisions_or_commands() {
        use crate::subagents::Question;
        let queue = || [1,2].map(|i| serde_json::from_value::<Question>(json!({
            "id":format!("s{i}"),"run":i,"text":"A or B?","observed":false,"effect":false})).unwrap()).to_vec();
        let a = choose_question(queue(), None, false).unwrap();
        let b = choose_question(queue(), Some(&a), true).unwrap();
        assert_eq!(b.id, "s2");
        assert_eq!(choose_question(queue(), Some(&b), true), Some(a));
        assert_eq!(question_answer("Réponse : le second"), Some("le second"));
        assert_eq!(question_answer("Answer, Berlin"), Some("Berlin"));
        for s in ["Oui", "OK", "Stop", "Quelle heure est-il ?", "Réponses"] { assert!(question_answer(s).is_none()); }
    }

    #[test]
    fn direct_notification_requests_are_local_not_conversation_about_them() {
        for s in ["Read my notifications.", "Albert, please read my notifications.", "Lis mes notifications.", "Albert, lis-moi les notifications, s’il te plaît !", "Quelles sont mes notifications ?"] {
            assert!(asks_for_notifications(s), "{s}");
        }
        for s in ["Do not read my notifications", "Explain my notifications settings", "Explique comment activer mes notifications", "Donne le détail de la deuxième", "Ne lis pas mes notifications", ""] {
            assert!(!asks_for_notifications(s));
        }
    }

    #[test]
    fn only_isolated_time_and_date_questions_are_answered_locally() {
        for s in ["Quelle heure est-il ?", "Albert, quelle heure est-il, s’il te plaît ?", "What time is it?", "What's the time?"] {
            assert_eq!(asks_for_clock(s), Some(true), "{s}");
        }
        for s in ["On est quel jour ?", "Quelle est la date d’aujourd’hui ?", "What is today’s date?", "What day is it today?"] {
            assert_eq!(asks_for_clock(s), Some(false), "{s}");
        }
        for s in ["Quelle heure est-il à Tokyo ?", "What time is it in New York?", "Rappelle-moi l'heure du rendez-vous",
            "Quel jour tombe Noël ?", "What day is the meeting?", "Remind me what time it is in an hour", "Quelle heure", ""] {
            assert_eq!(asks_for_clock(s), None, "{s}");
        }
    }

    #[test]
    fn local_time_and_date_replies_are_deterministic() {
        use crate::i18n::Language::{En, Fr};
        let at = |h, m| chrono::NaiveDate::from_ymd_opt(2024, 6, 1).unwrap().and_hms_opt(h, m, 0).unwrap();
        assert_eq!(clock_reply(true, at(14, 5), Fr), "Il est 14 h 05.");
        assert_eq!(clock_reply(true, at(0, 0), Fr), "Il est 0 h.");
        assert_eq!(clock_reply(true, at(14, 5), En), "It's 2:05 PM.");
        assert_eq!(clock_reply(true, at(0, 0), En), "It's 12 AM.");
        assert_eq!(clock_reply(true, at(12, 30), En), "It's 12:30 PM.");
        assert_eq!(clock_reply(false, at(9, 0), Fr), "Nous sommes le samedi 1er juin 2024.");
        assert_eq!(clock_reply(false, at(9, 0), En), "Today is Saturday, June 1, 2024.");
        let later = chrono::NaiveDate::from_ymd_opt(2025, 8, 18).unwrap().and_hms_opt(9, 0, 0).unwrap();
        assert_eq!(clock_reply(false, later, Fr), "Nous sommes le lundi 18 août 2025.");
    }
}
