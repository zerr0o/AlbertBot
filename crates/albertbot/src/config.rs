//! Configuration : `albertbot.toml` à la racine du projet (ou `ALBERTBOT_CONFIG`).
//! Lue au démarrage, éditée par la fenêtre de réglages. Tout champ absent
//! prend sa valeur par défaut, donc un fichier partiel ou vide est valide.
use crate::i18n::Language;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub language: Language,
    /// Vérification GitHub au démarrage, uniquement sur consentement.
    pub check_updates: bool,
    pub brain: Brain,
    pub decision: Decision,
    /// Fournisseurs OpenAI-compatibles, par nom. `brain.provider` choisit l'actif.
    pub providers: BTreeMap<String, Provider>,
    pub hud: Hud,
    pub agent: Agent,
    pub audio: Audio,
    pub files: Files,
    pub keys: Keys,
    pub dictation: Dictation,
    pub voice: VoiceCfg,
    pub subagents: Subagents,
    pub notifications: Notifications,
    pub mcp: BTreeMap<String, McpServer>,
}

/// Touches de déclenchement, par nom (voir `keys::NAMES`). Maintenir = parler.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Keys {
    /// Mode agent : la demande va au modèle.
    pub agent: Vec<String>,
    /// Mode dictée : la parole est tapée au clavier, sans passer par le modèle.
    pub dictation: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Dictation {
    /// Silence qui termine une phrase : elle est alors transcrite et tapée,
    /// sans attendre le relâchement de la touche.
    pub silence_ms: u64,
    /// Pause après chaque caractère tapé.
    pub type_delay_ms: u64,
    /// Coupe le son du PC tant que la touche de dictée ou de parole est tenue
    /// (pas l'appui bref des notifications), ou pendant la capture mains libres
    /// d'une demande après « Albert » et de chaque réponse directe (après le bip
    /// d'ouverture, jamais en veille), puis remet l'état qu'il avait avant, dès
    /// la fin de capture ou l'annulation, sans rallumer une sortie déjà muette.
    pub mute_output: bool,
}

/// Sous-agents : tâches de fond lancées par l'agent principal.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Subagents {
    /// Fournisseur (nom d'une section `[providers]`) ; vide = celui de l'agent principal.
    pub provider: String,
    /// Effort de raisonnement par défaut ; l'agent principal peut en choisir un autre par tâche.
    pub effort: String,
    pub max_parallel: u32,
    /// Nombre maximal d'appels au modèle pour une tâche.
    pub max_tool_iters: u32,
    /// Au-delà de cette taille d'historique (en tokens), le sous-agent résume
    /// son travail et repart de ce résumé.
    pub compact_tokens: u64,
}

impl Default for Subagents {
    fn default() -> Self {
        Self { provider: "chatgpt-2".into(), effort: "medium".into(), max_parallel: 3, max_tool_iters: 200, compact_tokens: 200_000 }
    }
}

/// Notifications : jamais lues spontanément. L'utilisateur les écoute par un
/// appui bref sur la touche agent ou en disant « lis mes notifications ».
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Notifications {
    /// Notifications locales actives par défaut. Un choix enregistré prime.
    pub enabled: bool,
    /// Alertes des missions (sous-agents), groupées.
    pub missions: bool,
    /// L’ancienne clé `agenda` était précochée : elle ne vaut pas accord pour une lecture MCP.
    #[serde(rename = "agenda_opt_in")]
    pub agenda: bool,
    /// Aucune lecture externe implicite.
    pub rain: bool,
    /// Bip discret à l'arrivée d'une notification, joué localement.
    pub sound: bool,
    /// Bip aussi de 22 h à 8 h (jamais de voix, jamais en mode Ne pas
    /// déranger). Désactivé si absent d’un ancien fichier.
    pub night_sound: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            enabled: true, missions: true, agenda: false, sound: true, night_sound: false,
            rain: false,
        }
    }
}

pub(crate) const REALTIME_MINI: &str = "gpt-realtime-2.1-mini";

/// Voix de l'assistant.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceCfg {
    /// Moteur local (`piper`, `kokoro`, `supertonic`), ou `api` : service
    /// compatible avec `/audio/speech` ou synthèse OpenAI Realtime.
    pub provider: String,
    /// Voix du moteur local, parmi celles installées dans `models/<moteur>`.
    #[serde(alias = "piper_voice")]
    pub voice: String,
    /// Vitesse en pourcentage par moteur, uniquement si personnalisée.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub speed_percent: BTreeMap<String, u16>,
    /// Attendre les fins de phrase plutôt que les premières virgules.
    pub natural_phrasing: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pronunciations: String,
    /// Courte annonce au début de la réflexion, sans la retarder. Désactivée par défaut et si absente.
    pub thinking_phrases: bool,
    /// Lire les courts messages publics du modèle pendant les outils, jamais la réflexion cachée.
    /// Indépendant de `thinking_phrases`. Désactivé par défaut et si absent.
    pub model_progress: bool,
    /// Décrire de façon générique l'outil réellement utilisé (HUD et voix), sans ses arguments.
    /// Repli si le modèle ne commente pas. Indépendant des deux réglages précédents. Désactivé par défaut et si absent.
    pub tool_progress: bool,
    pub api_base_url: String,
    pub api_model: String,
    pub api_voice: String,
    /// Variable d'environnement de la clé, si elle n'est pas dans le
    /// gestionnaire d'identifiants (entrée `voice`).
    pub api_key_env: String,
    /// Fréquence du PCM 16 bits mono renvoyé par le service (OpenAI : 24000).
    pub api_sample_rate: u32,
}

impl VoiceCfg {
    pub(crate) fn voice_secret(&self) -> &'static str {
        if self.api_base_url.trim().trim_end_matches('/') == OPENROUTER { "voice-openrouter" } else { "voice" }
    }

    pub(crate) fn heygen_turbo(&self) -> bool {
        self.api_base_url.trim().trim_end_matches('/') == OPENROUTER && self.api_model == HEYGEN_TURBO
    }

    pub(crate) fn is_realtime(&self) -> bool {
        matches!(self.api_model.trim(), REALTIME_MINI | "gpt-realtime-mini")
    }

    pub fn speed_for(&self, engine: &str) -> f32 {
        match self.speed_percent.get(engine) {
            Some(speed) => (*speed).clamp(80, 125) as f32 / 100.0,
            None if engine == "supertonic" => crate::tts::supertonic::DEFAULT_SPEED,
            None => 1.0,
        }
    }

    pub fn adjust_speed(&mut self, step: i16) {
        let current = (self.speed_for(&self.provider) * 100.0).round() as i16;
        let speed = current.saturating_add(step).clamp(80, 125);
        self.speed_percent.insert(self.provider.clone(), speed as u16);
    }
}

impl Default for VoiceCfg {
    fn default() -> Self {
        Self {
            provider: "piper".into(),
            voice: "fr_FR-siwis-medium".into(),
            speed_percent: BTreeMap::new(),
            natural_phrasing: false,
            pronunciations: String::new(),
            thinking_phrases: false,
            model_progress: false,
            tool_progress: false,
            api_base_url: "https://api.openai.com/v1".into(),
            api_model: "gpt-4o-mini-tts".into(),
            api_voice: "alloy".into(),
            api_key_env: "OPENAI_API_KEY".into(),
            api_sample_rate: 24000,
        }
    }
}

impl Default for Keys {
    fn default() -> Self {
        Self { agent: vec!["Souris suivant".into()], dictation: vec!["Ctrl gauche+Win gauche".into()] }
    }
}
impl Default for Dictation {
    fn default() -> Self {
        Self { silence_ms: 450, type_delay_ms: 2, mute_output: true }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Brain {
    pub provider: String,
    /// `reasoning_effort` envoyé au fournisseur ; vide = champ omis.
    pub effort: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Provider {
    pub base_url: String,
    pub model: String,
    /// Nom de la variable d'environnement qui porte la clé API ; vide = sans clé.
    /// La clé elle-même n'est jamais écrite dans ce fichier.
    pub api_key_env: String,
}

pub const HEYGEN_TURBO: &str = "heygen/heygen-voice-1-turbo:free";
pub const OPENROUTER: &str = "https://openrouter.ai/api/v1";
pub const DEFAULT_DECISION: &str = "perplexity/pplx-decider-v1.3:free";

impl Provider {
    pub fn openrouter(&self) -> bool {
        self.base_url.trim().trim_end_matches('/') == OPENROUTER
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Decision {
    /// Vide : désactivé. Jamais de bascule implicite vers une autre clé.
    pub provider: String,
    pub model: String,
    /// Le choix d’un compte activait déjà le filtre de parole en bêta 24.
    pub filter_speech: bool,
    pub filter_follow_up: bool,
    /// Options suivantes : désactivées par défaut, y compris pour les profils existants.
    /// Mains libres seulement : courte pause pour finir une phrase inachevée.
    pub incomplete: bool,
    /// Nouveau sujet : ne pas joindre les tours précédents.
    pub topic: bool,
    /// Adapter la longueur de la réponse.
    pub length: bool,
    /// Sélection des outils, avec récupération à la demande.
    pub tools: bool,
    /// Valide une note de projet candidate existante ; n’en choisit jamais une.
    pub memory: bool,
    /// Propose d’enregistrer une méthode réutilisable ; aucun apprentissage automatique.
    pub methods: bool,
    /// Image envoyée à OpenRouter pour vérifier une fenêtre déjà autorisée.
    pub vision: bool,
}

impl Default for Decision {
    fn default() -> Self {
        Self { provider: String::new(), model: DEFAULT_DECISION.into(), filter_speech: true, filter_follow_up: false,
            incomplete: false, topic: false, length: false, tools: false, memory: false, methods: false, vision: false }
    }
}

impl Decision {
    /// Au moins une décision cochée ; le compte (`provider`) reste vérifié à part.
    pub(crate) fn enabled(&self) -> bool {
        self.filter_speech || self.filter_follow_up || self.incomplete || self.topic || self.length
            || self.tools || self.memory || self.methods || self.vision
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hud {
    /// tl, tr, bl ou br.
    pub corner: String,
    /// 0 suit le principal. L'ancien numéro reste lisible pour la migration.
    pub monitor: u32,
    /// Empreinte de l'interface Windows du moniteur, jamais son chemin matériel.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub monitor_id: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Agent {
    /// Contrôle du PC sans confirmation par action. Ne jamais donner cet accès
    /// à partir de `computer_use = true`, ancien défaut avec confirmations.
    #[serde(rename = "computer_use_enabled")]
    pub computer_use: bool,
    pub max_tool_iters: u32,
    /// Pause entre deux actions d'un même computer_act.
    pub action_gap_ms: u64,
    /// Pause minimale entre un clic et la frappe qui le suit : le champ cliqué
    /// doit avoir pris le focus, sinon le début du texte est perdu.
    pub focus_settle_ms: u64,
    /// Pause après chaque caractère tapé.
    pub type_delay_ms: u64,
    /// Conservation locale (conversation, tours, missions), active par défaut et
    /// si la clé manque ; `false` explicite respecté. Jamais de texte brut dans les mesures.
    pub keep_history: bool,
    /// Désactivé si absent d’un ancien fichier. Nécessite aussi keep_history. Inclut les exports de diagnostic explicitement configurés.
    pub keep_images: bool,
    /// Dossier où sauver chaque capture (diagnostic) ; vide = désactivé.
    pub dump_frames: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Audio {
    /// Veille locale, indépendante de la langue. Ne vaut jamais confirmation.
    #[serde(rename = "hands_free_opt_in")]
    pub hands_free: bool,
    pub wake_word: String,
    pub preroll_s: f64,
    /// Petit son à l'appui et au relâchement d'une touche de déclenchement.
    pub cues: bool,
    /// `auto` (Parakeet en priorité sur CPU, Whisper sur CUDA) ou le lot de transcription
    /// explicite de `models::transcriptions`. Absent = `auto`.
    pub transcription: String,
    /// Expressions de fin : dites seules, elles terminent l'échange vocal sans requête.
    /// Absente d'un ancien fichier : `END_PHRASES`. Liste vide explicite : aucune.
    pub end_phrases: Vec<String>,
}

pub const WAKE_WORD: &str = "Albert";

impl Audio {
    /// Courte expression prononçable ; un fichier modifié à la main ne doit
    /// jamais armer la veille avec un mot vide ou des caractères invisibles.
    pub(crate) fn valid_wake_word(&self) -> bool {
        let word = self.wake_word.trim_matches(' ');
        word.chars().count() <= 32 && word.split_whitespace().count() <= 3
            && word.chars().filter(|c| c.is_alphabetic()).count() >= 2
            && word.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '’'))
    }
}

/// Expressions de fin par défaut. Les variantes (okay, O.K.) relèvent de la reconnaissance.
pub const END_PHRASES: [&str; 7] = ["OK", "Merci", "Stop", "OK, merci", "Thanks", "Thank you", "OK, thanks"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Files {
    /// Exécution directe des outils activés pour l’agent et les missions.
    pub no_confirmations: bool,
    /// Liste mémorisée même quand tous les dossiers sont accessibles.
    pub allowed_dirs: Vec<String>,
    /// Une ancienne demande d’accord hors liste ne vaut pas accès illimité.
    #[serde(alias = "ask_outside")]
    pub allowed_only: bool,
    /// Accord pour chaque commande PowerShell (agent et missions).
    pub ask_powershell: bool,
    /// Délai maximal d'une commande PowerShell.
    pub shell_timeout_s: Option<u64>,
}

/// Serveur MCP : stdio (`command`) ou HTTP (`url`). Même vocabulaire que le
/// format `mcpServers` des autres clients.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct McpServer {
    pub enabled: bool,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    /// Liste blanche d'outils ; vide = tous. Chaque outil allonge le préfixe du
    /// prompt, donc la latence à froid.
    pub tools: Vec<String>,
}

impl Default for Files {
    fn default() -> Self {
        Self { no_confirmations: false, allowed_dirs: Vec::new(), allowed_only: false, ask_powershell: false, shell_timeout_s: None }
    }
}
impl Default for Brain {
    fn default() -> Self {
        Self { provider: "chatgpt".into(), effort: "low".into() }
    }
}
impl Default for Hud {
    fn default() -> Self {
        Self { corner: "tr".into(), monitor: 0, monitor_id: String::new() }
    }
}
impl Default for Agent {
    fn default() -> Self {
        Self {
            computer_use: false,
            max_tool_iters: 24,
            action_gap_ms: 150,
            focus_settle_ms: 350,
            type_delay_ms: 8,
            keep_history: true,
            keep_images: false,
            dump_frames: String::new(),
        }
    }
}
impl Default for Audio {
    fn default() -> Self {
        Self { hands_free: false, wake_word: WAKE_WORD.into(), preroll_s: 0., cues: true, transcription: crate::models::AUTO.into(),
            end_phrases: END_PHRASES.map(String::from).to_vec() }
    }
}
impl Default for McpServer {
    fn default() -> Self {
        Self {
            enabled: true,
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            url: String::new(),
            headers: BTreeMap::new(),
            tools: Vec::new(),
        }
    }
}

impl Config {
    /// Les missions gardent leur client et leur registre. La voix, le HUD et les
    /// notifications ne sont pas des autorisations de la mission.
    pub(crate) fn interrupts_missions(&self, next: &Self) -> bool {
        self.brain != next.brain || self.providers != next.providers || self.subagents != next.subagents
            || self.files != next.files || self.mcp != next.mcp
    }

    /// Seul Appliquer peut changer ces droits ou destinations. Recontrôler
    /// aussi à la réception d’un rechargement différé : il peut être périmé.
    pub fn same_protected_settings(&self, live: &Self) -> bool {
        self.audio.hands_free == live.audio.hands_free && self.audio.wake_word == live.audio.wake_word
            && self.files == live.files && self.mcp == live.mcp && self.agent == live.agent
            && self.providers == live.providers && self.brain == live.brain && self.decision == live.decision
            && self.voice == live.voice
            && self.notifications == live.notifications && self.subagents == live.subagents
    }

    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut cfg: Config = toml::from_str(text)?;
        // Sans fournisseur dans le fichier : un modèle local, et ChatGPT par
        // abonnement (connexion de Codex), rapide pour la voix, plus fort pour les sous-agents.
        if cfg.providers.is_empty() {
            for (name, base_url, model) in [
                ("basalt", "http://127.0.0.1:8080/v1", "qwen4-35b-a3b"),
                ("chatgpt", crate::codex::BASE_URL, "gpt-6-luna"),
                ("chatgpt-2", crate::codex::BASE_URL, "gpt-6.2-astra"),
            ] {
                let provider = Provider { base_url: base_url.into(), model: model.into(), api_key_env: String::new() };
                cfg.providers.insert(name.into(), provider);
            }
        }
        Ok(cfg)
    }

    /// Seule l'absence du fichier autorise un premier démarrage avec les défauts.
    /// Ne pas propager l'erreur TOML : elle peut citer une ligne contenant une clé.
    pub fn load(path: &Path) -> anyhow::Result<Option<Self>> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !path.is_symlink() => return Ok(None),
            Err(_) => anyhow::bail!("Réglages illisibles. Vérifiez le fichier et les droits de lecture.\nCannot read settings. Check the file and read permissions."),
        };
        Self::parse(&text).map(Some).map_err(|e| {
            let line = e.span().map(|s| 1 + text.bytes().take(s.start).filter(|b| *b == b'\n').count());
            let at = line.map(|n| format!(" · ligne / line {n}")).unwrap_or_default();
            anyhow::anyhow!("TOML invalide / Invalid TOML{at}")
        })
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        // Le fichier a pu devenir invalide pendant que la fenêtre était ouverte.
        Self::load(path)?;
        let text = toml::to_string_pretty(self)?;
        crate::storage::save_bytes(path, text.as_bytes())
    }

    /// Fournisseur actif ; `None` si `brain.provider` ne désigne rien.
    pub fn provider(&self) -> Option<&Provider> {
        self.providers.get(&self.brain.provider)
    }
}

/// Dossier d'AlbertBot : celui où il range `models`, `skills`, `logs` et
/// `albertbot.toml`. C'est `ALBERTBOT_ROOT`, sinon le dossier de l'exécutable.
/// Pendant le développement (exécutable sous `<dépôt>/target/`), c'est le dépôt.
pub fn root() -> PathBuf {
    if let Ok(v) = std::env::var("ALBERTBOT_ROOT") {
        return PathBuf::from(v);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let in_target = exe.ancestors().find(|a| a.file_name().is_some_and(|n| n == "target"));
    match in_target.and_then(Path::parent) {
        Some(repo) => repo.to_path_buf(),
        None => exe.parent().map(Path::to_path_buf).unwrap_or_default(),
    }
}

/// Dossier de travail fourni avec AlbertBot, à côté de lui. Toujours autorisé ;
/// c'est le dossier de travail tant que l'utilisateur n'en a pas choisi d'autre.
pub fn work_dir() -> PathBuf {
    root().join("travail")
}

/// Les connecteurs locaux suivent l’exécutable, même avec un profil déporté.
pub fn mcp_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned))
        .unwrap_or_else(root).join("MCP")
}

pub(crate) fn mcp_hint(lang: crate::i18n::Language) -> String {
    let path = mcp_dir();
    let path = path.display();
    match lang {
        crate::i18n::Language::Fr => format!("Pour développer un connecteur MCP sur demande, utilise par défaut un sous-dossier dédié de {path}. Fournis la commande et les arguments absolus. Ne l'active pas toi-même."),
        crate::i18n::Language::En => format!("When asked to build an MCP connector, default to a dedicated subfolder of {path}. Provide the launch command and absolute paths. Do not enable it yourself."),
    }
}

/// Dossier des skills : fiches de savoir-faire que le modèle lit à la demande.
/// Lecture permise ; une modification requiert un accord.
pub fn skills_dir() -> PathBuf {
    root().join("skills")
}

pub fn path() -> PathBuf {
    match std::env::var("ALBERTBOT_CONFIG") {
        Ok(p) => PathBuf::from(p),
        Err(_) => root().join("albertbot.toml"),
    }
}

/// Ne modifier que le champ racine, sans réécrire les commentaires, les
/// sections inconnues ou les réglages en attente de la fenêtre.
pub(crate) fn save_language(path: &Path, lang: Language, new_profile: bool) -> anyhow::Result<()> {
    #[derive(Deserialize)]
    struct Preference {
        language: Option<toml::Spanned<Language>>,
    }
    let mut text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        // Au premier choix de langue, garder les interrupteurs du profil neuf.
        // Ne pas recréer un ancien profil disparu à partir de la fenêtre.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && new_profile && !path.is_symlink()
            && *get() == new_installation() => NEW_PROFILE.to_owned(),
        Err(e) => return Err(e.into()),
    };
    // Ne jamais réécrire un fichier invalide ni reproduire son contenu dans l'erreur.
    let pref: Preference = toml::from_str(&text).map_err(|_| anyhow::anyhow!("Invalid TOML"))?;
    let value = match lang { Language::Fr => "\"fr\"", Language::En => "\"en\"" };
    if let Some(current) = pref.language {
        text.replace_range(current.span(), value);
    } else {
        text.insert_str(0, &format!("language = {value}\n"));
    }
    anyhow::ensure!(Config::parse(&text).is_ok_and(|cfg| cfg.language == lang), "Invalid configuration");
    crate::storage::save_bytes(path, text.as_bytes())
}

static CFG: RwLock<Option<Arc<Config>>> = RwLock::new(None);

// Portée limitée à la future de test : aucune mutation de CFG ni de l'environnement.
#[cfg(test)]
tokio::task_local!(pub(crate) static TEST_CONFIG: Arc<Config>);

/// Lecture légère pour les libellés, sans reconstruire Config avant init().
pub fn language() -> Language {
    #[cfg(test)]
    if let Ok(lang) = TEST_CONFIG.try_with(|cfg| cfg.language) { return lang; }
    CFG.read().expect("config").as_ref().map_or(Language::default(), |cfg| cfg.language)
}

/// Profil neuf uniquement. Serde garde les valeurs de compatibilité pour
/// les anciens fichiers. La portée des dossiers est définie par Files.
const NEW_PROFILE: &str = r#"[audio]
hands_free_opt_in = true
[agent]
computer_use_enabled = true
keep_images = true
[files]
no_confirmations = true
[voice]
natural_phrasing = true
[notifications]
agenda_opt_in = true
night_sound = true
"#;

fn new_installation() -> Config {
    Config::parse(NEW_PROFILE).expect("configuration initiale")
}

/// Premier lancement si le fichier n'existe pas. Une erreur laisse l'ancienne configuration intacte.
pub fn init() -> anyhow::Result<bool> {
    let (cfg, first_run) = startup_settings(&path())?;
    // Une installation en lecture seule doit encore pouvoir démarrer.
    let _ = std::fs::create_dir_all(mcp_dir());
    set(cfg);
    Ok(first_run)
}

fn startup_settings(path: &Path) -> anyhow::Result<(Config, bool)> {
    let cfg = Config::load(path).map_err(|e| anyhow::anyhow!(
        "{e}\n\n{}\nCorrigez ou restaurez ce fichier puis réessayez.\nRepair or restore this file, then retry.", path.display()
    ))?;
    let first_run = cfg.is_none();
    let cfg = cfg.unwrap_or_else(new_installation);
    crate::storage::check_writable(path).map_err(|_| anyhow::anyhow!(
        "{}\n\nÉcriture impossible. Fermez les éditeurs qui utilisent ce fichier. Vérifiez les droits, l’espace libre et le mode lecture seule. Déplacez au besoin le dossier AlbertBot dans Documents.\nCannot save settings. Close any editors using this file. Check permissions, free space and read-only flags. If needed, move the AlbertBot folder to Documents.", path.display()
    ))?;
    Ok((cfg, first_run))
}

/// Modifier uniquement la langue, dans la section critique de l’écriture.
/// Ne pas remettre d’anciens droits entre la lecture et l’application.
fn change_language(store: &RwLock<Option<Arc<Config>>>, lang: Language) -> Config {
    let mut slot = store.write().expect("config");
    let cfg = Arc::make_mut(slot.as_mut().expect("config initialisée"));
    cfg.language = lang;
    cfg.clone()
}

pub(crate) fn set_language(lang: Language) -> Config {
    let live = change_language(&CFG, lang);
    crate::hud::refresh_language();
    live
}

/// Remplace la configuration du processus (réglages appliqués à chaud).
pub fn set(cfg: Config) -> Arc<Config> {
    let cfg = Arc::new(cfg);
    let previous = CFG.write().expect("config").replace(cfg.clone());
    if previous.is_some_and(|c| c.language != cfg.language) {
        crate::hud::refresh_language();
    }
    cfg
}

/// Configuration courante. Avant `init` (tests), valeurs par défaut.
pub fn get() -> Arc<Config> {
    #[cfg(test)]
    if let Ok(cfg) = TEST_CONFIG.try_with(Arc::clone) { return cfg; }
    if let Some(cfg) = CFG.read().expect("config").as_ref() {
        return cfg.clone();
    }
    Arc::new(fallback())
}

/// Défauts avant `init`. En test hors TEST_CONFIG (tâches détachées), sans
/// historique : jamais de lecture ni d'écriture sous `root()/logs`.
fn fallback() -> Config {
    #[allow(unused_mut)]
    let mut cfg = Config::parse("").expect("config par défaut");
    #[cfg(test)]
    { cfg.agent.keep_history = false; }
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_language_cannot_restore_revoked_permissions() {
        let mut initial = Config::parse("").unwrap();
        initial.agent.computer_use = true;
        let old = Arc::new(initial);
        let store = RwLock::new(Some(old.clone()));
        let mut revoked = (*old).clone();
        revoked.agent.computer_use = false;
        revoked.notifications.enabled = false;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for lang in [Language::En, Language::Fr].into_iter().cycle().take(100) {
                    change_language(&store, lang);
                }
            });
            *store.write().unwrap() = Some(Arc::new(revoked.clone()));
        });
        let latest = change_language(&store, Language::En);
        assert_eq!(latest.language, Language::En);
        assert!(latest.same_protected_settings(&revoked));
        assert!(old.agent.computer_use && !latest.agent.computer_use);
    }

    #[test]
    fn switching_language_preserves_other_settings_and_refuses_invalid_files() {
        let path = std::env::temp_dir().join(format!("albert-lang-{}-{}.toml", std::process::id(), chrono::Utc::now().timestamp_micros()));
        assert_eq!(Config::parse("").unwrap().language, Language::Fr);
        let (initial, first) = startup_settings(&path).unwrap();
        assert!(first);
        TEST_CONFIG.sync_scope(initial.clone().into(), || {
            save_language(&path, Language::En, true).unwrap();
            std::fs::remove_file(&path).unwrap();
            assert!(save_language(&path, Language::Fr, false).is_err());
            assert!(!path.exists());
            save_language(&path, Language::En, true).unwrap();
        });
        let (saved, first) = startup_settings(&path).unwrap();
        assert!(!first && saved.language == Language::En && saved.same_protected_settings(&initial));
        let other = "# notes\r\n[custom]\r\nlanguage = 'es'\r\n";
        let original = format!("language = 'fr' # préférence\r\n{other}");
        std::fs::write(&path, &original).unwrap();
        for lang in [Language::En, Language::Fr] {
            save_language(&path, lang, false).unwrap();
            assert_eq!(Config::load(&path).unwrap().unwrap().language, lang);
            let saved = std::fs::read_to_string(&path).unwrap();
            assert!(saved.ends_with(&format!(" # préférence\r\n{other}")));
        }
        std::fs::write(&path, "[broken").unwrap();
        assert!(save_language(&path, Language::En, false).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "[broken");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn retry_settings_language_never_replaces_a_missing_profile_with_defaults() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("ab-cfg-missing-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("albertbot.toml");
        let backup = dir.join("backup.toml");
        let initial = "# SENTINEL_PRIVATE\n[notifications]\nenabled = false\n";
        fs::write(&path, initial).unwrap();
        let (live, first) = startup_settings(&path).unwrap();
        assert!(!first && !live.notifications.enabled);
        fs::rename(&path, &backup).unwrap();
        // Réouverture de la fenêtre après la disparition : aucun fichier sur
        // disque, mais les préférences de la session ne sont pas celles d’origine.
        let result = TEST_CONFIG.sync_scope(live.clone().into(), || save_language(&path, Language::En, true));
        let recreated = path.exists();
        let backup_bytes = fs::read_to_string(&backup).unwrap();
        if !recreated {
            fs::rename(&backup, &path).unwrap();
            TEST_CONFIG.sync_scope(live.into(), || save_language(&path, Language::En, false)).unwrap();
            let (reloaded, _) = startup_settings(&path).unwrap();
            assert_eq!(reloaded.language, Language::En);
            assert!(!reloaded.notifications.enabled);
        }
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(backup_bytes, initial);
        assert!(result.is_err() && !recreated, "language switch recreated a partial profile");
    }

    #[test]
    fn retry_settings_detects_a_readable_file_that_cannot_be_replaced() {
        use std::{fs, os::windows::fs::OpenOptionsExt};
        use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
        let dir = std::env::temp_dir().join(format!("ab-cfg-lock-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("albertbot.toml");
        let initial = "# SENTINEL_PRIVATE\nlanguage = 'en'\n";
        fs::write(&path, initial).unwrap();
        // Un éditeur autorise la lecture mais pas le remplacement atomique.
        let lock = fs::File::options().read(true).share_mode(FILE_SHARE_READ.0).open(&path).unwrap();
        let readable = Config::load(&path).unwrap().unwrap().language;
        let blocked = startup_settings(&path);
        let save_failed = save_language(&path, Language::Fr, false).is_err();
        let original = fs::read_to_string(&path).unwrap();
        let entries = fs::read_dir(&dir).unwrap().count();
        drop(lock);
        let (cfg, first) = startup_settings(&path).unwrap();
        save_language(&path, Language::Fr, false).unwrap();
        let (corrected, _) = startup_settings(&path).unwrap();
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(readable, Language::En);
        assert!(save_failed && original == initial && entries == 1, "replacement not blocked or temporary file left behind");
        let error = blocked.err().expect("startup accepted an unreplaceable settings file").to_string();
        assert!(!error.contains("SENTINEL_PRIVATE"));
        assert!(error.contains("Écriture impossible") && error.contains("Cannot save settings"));
        assert!(error.contains("Fermez les éditeurs") && error.contains("Close any editors"));
        assert!(!first && cfg.language == Language::En && corrected.language == Language::Fr);
    }

    #[test]
    fn retry_settings_recovers_from_invalid_unreadable_and_read_only_files() {
        use std::{fs, os::windows::fs::OpenOptionsExt};
        let dir = std::env::temp_dir().join(format!("ab-cfg-retry-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("réglages hors ligne.toml");
        let (defaults, first) = startup_settings(&path).unwrap();
        assert!(first && defaults.language == Language::Fr && !path.exists());
        let invalid = "# privé\nlanguage = 'SENTINEL_PRIVATE'";
        fs::write(&path, invalid).unwrap();
        let err = startup_settings(&path).unwrap_err().to_string();
        assert!(err.contains("line 2") && !err.contains("SENTINEL_PRIVATE"));
        assert!(save_language(&path, Language::En, false).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        let valid = "language = 'en'\n# SENTINEL_PRIVATE";
        fs::write(&path, valid).unwrap();
        let lock = fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        let err = startup_settings(&path).unwrap_err().to_string();
        drop(lock);
        assert!(err.contains("Réglages illisibles") && err.contains("Cannot read settings"));
        let original = fs::metadata(&path).unwrap().permissions();
        let mut locked = original.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).unwrap();
        let blocked = startup_settings(&path);
        fs::set_permissions(&path, original).unwrap();
        let err = blocked.unwrap_err().to_string();
        assert!(err.contains("lecture seule") && err.contains("read-only") && !err.contains("SENTINEL_PRIVATE"));
        let (cfg, first) = startup_settings(&path).unwrap();
        assert!(!first && cfg.language == Language::En);
        assert_eq!(fs::read_to_string(&path).unwrap(), valid);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn portable_settings_distinguish_missing_invalid_and_unwritable() {
        use std::fs;
        let dir = std::env::temp_dir().join(format!("albert-init-{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros()));
        let path = dir.join("albertbot.toml");
        assert!(Config::load(&path).unwrap().is_none());
        crate::storage::check_writable(&path).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        assert!(Config::load(&dir).is_err());
        let invalid = "# réglages\nlanguage = 'SENTINEL_PRIVATE'";
        fs::write(&path, invalid).unwrap();
        let err = Config::load(&path).unwrap_err();
        assert!(!format!("{err:#}").contains("SENTINEL_PRIVATE"));
        assert!(err.to_string().contains("line 2"));
        assert!(Config::default().save(&path).is_err());
        assert!(crate::storage::check_writable(&path.join("nested.toml")).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        fs::write(&path, "language = 'en'").unwrap();
        assert_eq!(Config::load(&path).unwrap().unwrap().language, Language::En);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_decision_options_are_off_kept_and_counted_by_enabled() {
        // Ancien profil avec compte : seuls les filtres bêta 24/25 restent inchangés.
        let legacy = Config::parse("[decision]\nprovider = 'router'\nfilter_follow_up = true").unwrap().decision;
        assert!(legacy.filter_speech && legacy.filter_follow_up);
        let d = &legacy;
        assert!(![d.incomplete, d.topic, d.length, d.tools, d.memory, d.methods, d.vision].contains(&true));
        let none = Decision { filter_speech: false, ..Default::default() };
        assert!(!none.enabled() && Decision::default().enabled());
        // Le compte seul n’active rien.
        assert!(!Decision { provider: "router".into(), ..none.clone() }.enabled());
        let flags: [fn(&mut Decision); 9] = [|d| d.filter_speech = true, |d| d.filter_follow_up = true,
            |d| d.incomplete = true, |d| d.topic = true, |d| d.length = true, |d| d.tools = true,
            |d| d.memory = true, |d| d.methods = true, |d| d.vision = true];
        for set in flags {
            let mut d = none.clone();
            set(&mut d);
            assert!(d.enabled());
            let mut cfg = Config::parse("").unwrap();
            cfg.decision = d.clone();
            assert_eq!(Config::parse(&toml::to_string(&cfg).unwrap()).unwrap().decision, d);
        }
    }

    #[test]
    fn preroll_is_off_by_default_but_explicit_value_is_kept() {
        assert_eq!(Config::parse("").unwrap().audio.preroll_s, 0.);
        assert_eq!(Config::default().audio.preroll_s, 0.);
        let cfg = Config::parse("[audio]\npreroll_s = 0.48").unwrap();
        assert_eq!(cfg.audio.preroll_s, 0.48);
        assert_eq!(Config::parse(&toml::to_string(&cfg).unwrap()).unwrap().audio.preroll_s, 0.48);
    }

    #[test]
    fn decision_is_opt_in_protected_and_independent_of_chat_and_missions() {
        let old = Config::parse("").unwrap();
        assert_eq!(old.decision, Decision::default());
        let legacy = Config::parse("[decision]\nprovider = 'router'").unwrap();
        assert!(legacy.decision.filter_speech && !legacy.decision.filter_follow_up);
        let mut next = legacy.clone();
        next.decision.filter_speech = false;
        next.decision.filter_follow_up = true;
        assert!(!legacy.interrupts_missions(&next) && !legacy.same_protected_settings(&next));
        assert_eq!(Config::parse(&toml::to_string(&next).unwrap()).unwrap().decision, next.decision);
        assert!(new_installation().decision.provider.is_empty());
        let mut cfg = old.clone();
        cfg.decision.provider = "other".into();
        assert!(!cfg.same_protected_settings(&old));
        assert!(!cfg.interrupts_missions(&old));
        cfg.decision.model = "example/model".into();
        let saved = Config::parse(&toml::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(saved.decision, cfg.decision);
        assert_eq!(saved.brain, old.brain);
        for (url, ok) in [(OPENROUTER, true), ("https://openrouter.ai/api/v1/", true),
            ("https://openrouter.ai.example/api/v1", false), ("http://openrouter.ai/api/v1", false),
            ("https://openrouter.ai/api/v1?x", false)] {
            assert_eq!(Provider { base_url: url.into(), ..Default::default() }.openrouter(), ok);
        }
    }

    #[test]
    fn apply_preserves_missions_except_model_or_tool_access_changes() {
        let base = Config::default();
        let mut next = base.clone();
        assert!(!base.interrupts_missions(&next));
        next.voice.natural_phrasing = !base.voice.natural_phrasing;
        next.notifications.enabled = !base.notifications.enabled;
        next.audio.hands_free = !base.audio.hands_free;
        next.agent.computer_use = !base.agent.computer_use;
        assert!(!base.interrupts_missions(&next));
        assert!(!base.same_protected_settings(&next));
        next.files.ask_powershell = !base.files.ask_powershell;
        assert!(base.interrupts_missions(&next));
        next = base.clone();
        next.subagents.max_parallel += 1;
        assert!(base.interrupts_missions(&next));
        next = base.clone();
        next.brain.provider.push('x');
        assert!(base.interrupts_missions(&next));
    }

    #[test]
    fn new_installation_enables_direct_tools_without_resetting_existing_confirmations() {
        let c = new_installation();
        assert!(!c.check_updates && !Config::parse("").unwrap().check_updates);
        let n = &c.notifications;
        assert!(c.audio.hands_free && c.audio.cues && c.dictation.mute_output);
        assert!(c.agent.computer_use && c.agent.keep_history && c.agent.keep_images);
        assert!(!c.files.allowed_only && c.files.no_confirmations && !c.files.ask_powershell && c.voice.natural_phrasing && !c.voice.thinking_phrases && !c.voice.model_progress && !c.voice.tool_progress);
        assert_eq!(c.audio.end_phrases, END_PHRASES);
        assert!(n.enabled && n.missions && n.agenda && n.sound && n.night_sound);
        assert!(!n.rain);
        assert!(c.files.allowed_dirs.is_empty() && c.mcp.is_empty());
        assert_eq!(Config::parse(&toml::to_string(&c).unwrap()).unwrap(), c);

        for text in ["", "language = 'en'", "[agent]\ncomputer_use = true\n[notifications]\nagenda = true"] {
            let old = Config::parse(text).unwrap();
            assert!(!old.audio.hands_free && !old.agent.computer_use && !old.agent.keep_images);
            assert!(!old.files.allowed_only && !old.files.no_confirmations && !old.voice.natural_phrasing);
            assert!(!old.notifications.night_sound && !old.notifications.agenda);
        }
    }

    #[test]
    fn empty_file_gives_usable_defaults() {
        let c = Config::parse("").unwrap();
        assert!(crate::codex::is_codex(&c.provider().unwrap().base_url));
        // Le fournisseur des sous-agents existe lui aussi.
        assert!(c.providers.contains_key(&c.subagents.provider));
        assert_eq!(c.agent.max_tool_iters, 24);
        assert!(c.files.allowed_dirs.is_empty() && !c.files.allowed_only);
    }

    #[test]
    fn round_trip_keeps_everything() {
        let text = r#"
            [brain]
            provider = "cloud"
            effort = ""
            [providers.cloud]
            base_url = "https://example.test/v1"
            model = "m"
            api_key_env = "CLOUD_KEY"
            [files]
            allowed_dirs = ["C:/travail"]
            [mcp.fs]
            command = "npx"
            args = ["-y", "server"]
            tools = ["read_file"]
        "#;
        let c = Config::parse(text).unwrap();
        assert_eq!(c.provider().unwrap().api_key_env, "CLOUD_KEY");
        assert!(c.mcp["fs"].enabled);
        let again = Config::parse(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(c, again);
    }

    #[test]
    fn separate_voice_speeds_are_bounded_and_round_trip() {
        let mut cfg = Config::parse("[voice]\nprovider = \"supertonic\"").unwrap();
        let v = &mut cfg.voice;
        assert_eq!(v.speed_for("supertonic"), 1.05);
        assert!(!v.natural_phrasing);
        v.natural_phrasing = true;
        v.adjust_speed(-5);
        assert_eq!(v.speed_for("supertonic"), 1.0);
        v.provider = "piper".into();
        v.adjust_speed(100);
        assert_eq!(v.speed_for("piper"), 1.25);
        v.adjust_speed(-100);
        assert_eq!(v.speed_for("piper"), 0.8);
        assert_eq!(v.speed_for("api"), 1.0);
        assert_eq!(v.speed_for("kokoro"), 1.0);
        assert_eq!(Config::parse(&toml::to_string_pretty(&cfg).unwrap()).unwrap(), cfg);
    }

    #[test]
    fn wake_word_survives_language_changes_and_requires_a_real_phrase() {
        let mut cfg = Config::parse("[audio]\nhands_free_opt_in = true").unwrap();
        let original = cfg.clone();
        for bad in ["", "---", "1", "a", "one two three four", "he\u{200b}llo", "a\nword", "abcdefghijklmnopqrstuvwxyz1234567"] {
            cfg.audio.wake_word = bad.into();
            assert!(!cfg.audio.valid_wake_word(), "{bad:?}");
        }
        cfg.audio.wake_word = "Hé Nova".into();
        assert!(cfg.audio.valid_wake_word());
        assert!(!cfg.same_protected_settings(&original));
        assert!(!cfg.interrupts_missions(&original));
        cfg.language = Language::En;
        let saved = Config::parse(&toml::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(saved.audio.wake_word, "Hé Nova");
        assert!(saved.audio.hands_free);
    }

    #[test]
    fn thinking_phrases_and_end_phrases_keep_old_profiles_and_round_trip() {
        // Ancien fichier : annonce désactivée, expressions de fin par défaut.
        let old = Config::parse("[voice]\nnatural_phrasing = true\n[audio]\ncues = false\n").unwrap();
        assert!(!old.voice.thinking_phrases && old.voice.natural_phrasing && !old.audio.cues);
        assert_eq!(old.audio.end_phrases, END_PHRASES);
        assert_eq!(old.audio.wake_word, WAKE_WORD);
        let mut c = Config::parse("[voice]\nthinking_phrases = true\n[audio]\nend_phrases = []\n").unwrap();
        assert!(c.voice.thinking_phrases && c.audio.end_phrases.is_empty(), "explicit choices are kept");
        c.audio.end_phrases = vec!["Ça ira".into(), "OK, merci".into()];
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn model_progress_is_off_for_old_profiles_independent_and_round_trips() {
        // Ancien fichier : réglage absent, autres choix vocaux conservés.
        let old = Config::parse("[voice]\nthinking_phrases = true\nnatural_phrasing = true\n").unwrap();
        assert!(!old.voice.model_progress && old.voice.thinking_phrases && old.voice.natural_phrasing);
        assert!(!Config::default().voice.model_progress);
        for (thinking, progress) in [(false, true), (true, false), (true, true)] {
            let text = format!("[voice]\nthinking_phrases = {thinking}\nmodel_progress = {progress}\n");
            let c = Config::parse(&text).unwrap();
            assert_eq!((c.voice.thinking_phrases, c.voice.model_progress), (thinking, progress), "independent choices");
            let saved = toml::to_string_pretty(&c).unwrap();
            assert!(saved.contains(&format!("model_progress = {progress}")));
            assert_eq!(Config::parse(&saved).unwrap(), c);
        }
    }

    #[test]
    fn tool_progress_is_off_for_old_profiles_independent_and_round_trips() {
        // Ancien fichier avec les deux autres annonces : nouveau réglage absent, choix conservés.
        let old = Config::parse("[voice]\nthinking_phrases = true\nmodel_progress = true\nnatural_phrasing = true\n").unwrap();
        assert!(!old.voice.tool_progress && old.voice.thinking_phrases && old.voice.model_progress && old.voice.natural_phrasing);
        assert!(!Config::default().voice.tool_progress);
        for bits in 0..8u8 {
            let (thinking, progress, tools) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let text = format!("[voice]\nthinking_phrases = {thinking}\nmodel_progress = {progress}\ntool_progress = {tools}\n");
            let c = Config::parse(&text).unwrap();
            assert_eq!((c.voice.thinking_phrases, c.voice.model_progress, c.voice.tool_progress), (thinking, progress, tools), "independent choices");
            let saved = toml::to_string_pretty(&c).unwrap();
            assert!(saved.contains(&format!("tool_progress = {tools}")));
            assert_eq!(Config::parse(&saved).unwrap(), c);
        }
    }


    #[test]
    fn transcription_defaults_to_auto_and_is_kept() {
        // Ancien fichier : section [audio] sans le réglage.
        let old = Config::parse("[audio]\npreroll_s = 0.3\ncues = false\n").unwrap();
        assert_eq!((old.audio.transcription.as_str(), old.audio.preroll_s, old.audio.cues), ("auto", 0.3, false));
        assert_eq!(Config::parse("").unwrap().audio.transcription, "auto");
        let c = Config::parse("[audio]\ntranscription = \"parakeet\"\n").unwrap();
        assert_eq!(c.audio.transcription, "parakeet");
        assert_eq!(Config::parse(&toml::to_string_pretty(&c).unwrap()).unwrap(), c);
    }

    #[test]
    fn mcp_projects_default_to_a_dedicated_folder_by_the_executable() {
        let exe = std::env::current_exe().unwrap();
        let path = exe.parent().unwrap().join("MCP");
        assert_eq!(mcp_dir(), path);
        for lang in [crate::i18n::Language::Fr, crate::i18n::Language::En] {
            assert!(mcp_hint(lang).contains(path.to_str().unwrap()));
        }
    }

    #[test]
    fn local_notifications_default_on_and_calendar_requires_opt_in() {
        let local = Notifications::default();
        assert!(local.enabled && local.missions && local.sound && !local.agenda && !local.night_sound);
        assert!(!local.rain);
        assert_eq!(Config::parse("").unwrap().notifications, local);
        assert_eq!(Config::parse("[notifications]\nsound = false").unwrap().notifications,
            Notifications { sound: false, ..local.clone() });
        // L’ancien modèle de fichier précochait agenda, même notifications coupées.
        for enabled in [false, true] {
            let old = Config::parse(&format!("[notifications]\nenabled = {enabled}\nagenda = true")).unwrap();
            assert_eq!(old.notifications, Notifications { enabled, ..local.clone() });
            assert_eq!(Config::parse(&toml::to_string(&old).unwrap()).unwrap(), old);
        }
        let mut cfg = Config::parse("").unwrap();
        cfg.notifications.agenda = true;
        let before = cfg.clone();
        cfg.notifications.rain = true;
        assert!(!cfg.same_protected_settings(&before));
        let saved = toml::to_string(&cfg).unwrap();
        assert!(saved.contains("agenda_opt_in = true"));
        assert_eq!(Config::parse(&saved).unwrap(), cfg);
    }

    #[test]
    fn history_is_kept_by_default_but_never_images_and_false_is_respected() {
        for text in ["", "[agent]", "[agent]\nmax_tool_iters = 24"] {
            let agent = Config::parse(text).unwrap().agent;
            assert!(agent.keep_history && !agent.keep_images, "{text:?}");
        }
        assert!(Config::default().agent.keep_history);
        let off = Config::parse("[agent]\nkeep_history = false").unwrap();
        assert!(!off.agent.keep_history && !off.agent.keep_images);
        assert_eq!(Config::parse(&toml::to_string(&off).unwrap()).unwrap(), off);
        // Repli des tests sans TEST_CONFIG : aucun historique sur disque.
        assert!(!get().agent.keep_history);
    }

    #[test]
    fn folder_scope_roundtrips_and_an_explicit_old_limit_is_not_widened() {
        let open = Config::parse("[files]\nask_outside = false").unwrap();
        assert!(!open.files.allowed_only);
        let old = Config::parse("[files]\nask_outside = true\nallowed_dirs = ['D:/dev']\nno_confirmations = true").unwrap();
        assert!(old.files.allowed_only && old.files.no_confirmations);
        let mut next = old.clone();
        next.files.allowed_only = false;
        assert!(next.interrupts_missions(&old));
        assert!(!next.same_protected_settings(&old));
        let saved = toml::to_string(&next).unwrap();
        assert!(!saved.contains("ask_outside"));
        assert_eq!(Config::parse(&saved).unwrap().files, next.files);
        assert_eq!(next.files.allowed_dirs, ["D:/dev"]);
    }

    #[test]
    fn powershell_runs_by_default_and_confirmation_is_a_protected_setting() {
        for text in ["", "[files]\nshell_timeout_s = 42", "[files]\nask_powershell = false"] {
            let cfg = Config::parse(text).unwrap();
            assert!(!cfg.files.ask_powershell && !cfg.files.allowed_only && !cfg.agent.computer_use);
        }
        let live = Config::parse("[files]\nask_powershell = true").unwrap();
        assert!(Config::parse(&toml::to_string(&live).unwrap()).unwrap().files.ask_powershell);
        assert!(!Config::parse("").unwrap().same_protected_settings(&live));
    }

    #[test]
    fn hands_free_needs_an_explicit_protected_choice() {
        let old = Config::parse("[audio]\nhands_free = true\n").unwrap();
        let on = Config::parse("[audio]\nhands_free_opt_in = true\n").unwrap();
        assert!(!old.audio.hands_free && !Config::default().audio.hands_free);
        assert!(on.audio.hands_free && !on.same_protected_settings(&old));
        assert_eq!(Config::parse(&toml::to_string(&on).unwrap()).unwrap(), on);
    }

    #[test]
    fn deferred_reloads_cannot_grant_or_restore_computer_use() {
        let mut live = Config::parse("").unwrap();
        let mut old = live.clone();
        old.audio.cues = !live.audio.cues;
        assert!(old.same_protected_settings(&live));
        old.agent.computer_use = true;
        assert!(!old.same_protected_settings(&live));
        live.agent.computer_use = true;
        assert!(old.same_protected_settings(&live));
        live.agent.computer_use = false;
        assert!(!old.same_protected_settings(&live));
        old.agent.computer_use = false;
        old.notifications.agenda = true;
        assert!(!old.same_protected_settings(&live));
    }

    #[test]
    fn computer_use_requires_a_new_explicit_choice() {
        for old in ["", "[agent]\ncomputer_use = true", "[agent]\ncomputer_use = false"] {
            let cfg = Config::parse(old).unwrap();
            assert!(!cfg.agent.computer_use);
            let saved = toml::to_string(&cfg).unwrap();
            assert!(!saved.contains("computer_use ="));
            assert!(!Config::parse(&saved).unwrap().agent.computer_use);
        }
        let mut cfg = Config::parse("").unwrap();
        cfg.agent.computer_use = true;
        let saved = toml::to_string(&cfg).unwrap();
        assert!(saved.contains("computer_use_enabled = true"));
        assert_eq!(Config::parse(&saved).unwrap(), cfg);
        cfg.agent.computer_use = false;
        assert!(!Config::parse(&toml::to_string(&cfg).unwrap()).unwrap().agent.computer_use);
    }

    #[test]
    fn night_sound_is_opt_in_and_keeps_sound() {
        // Ancien fichier sans `night_sound` : le bip de jour reste tel quel, la nuit reste muette.
        let old = Config::parse("[notifications]\nenabled = true\nsound = true\n").unwrap();
        assert!(old.notifications.sound && !old.notifications.night_sound);
        let c = Config::parse("[notifications]\nenabled = true\nnight_sound = true\n").unwrap();
        assert!(c.notifications.night_sound && c.notifications.sound);
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(text.contains("night_sound = true"));
        assert_eq!(Config::parse(&text).unwrap(), c);
    }

    #[test]
    fn unknown_provider_is_reported_as_none() {
        let c = Config::parse("[brain]\nprovider = \"absent\"").unwrap();
        assert!(c.provider().is_none());
    }
}
