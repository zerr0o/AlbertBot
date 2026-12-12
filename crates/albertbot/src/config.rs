//! Configuration : `albertbot.toml` à la racine du projet (ou `ALBERTBOT_CONFIG`).
//! Lue au démarrage, éditée par la fenêtre de réglages. Tout champ absent
//! prend sa valeur par défaut, donc un fichier partiel ou vide est valide.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub brain: Brain,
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
    /// Coupe le son du PC tant que la touche de dictée est tenue, puis remet
    /// l'état qu'il avait à l'appui.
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
    /// Interrupteur maître ; désactivé par défaut.
    pub enabled: bool,
    /// Alertes des missions (sous-agents), groupées.
    pub missions: bool,
    /// Rendez-vous de l'agenda, dix minutes avant, en lecture seule.
    pub agenda: bool,
    /// Bip discret à l'arrivée d'une notification, joué localement.
    pub sound: bool,
    /// Bip aussi de 22 h à 8 h (jamais de voix, jamais en mode Ne pas
    /// déranger). Désactivé par défaut ; absent des anciens fichiers.
    pub night_sound: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self { enabled: false, missions: true, agenda: true, sound: true, night_sound: false }
    }
}

/// Voix de l'assistant.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceCfg {
    /// Moteur local (`piper`, `kokoro`, `supertonic`), ou `api` : service
    /// compatible avec l'API OpenAI `/audio/speech`.
    pub provider: String,
    /// Voix du moteur local, parmi celles installées dans `models/<moteur>`.
    #[serde(alias = "piper_voice")]
    pub voice: String,
    /// Vitesse en pourcentage par moteur, uniquement si personnalisée.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub speed_percent: BTreeMap<String, u16>,
    /// Attendre les fins de phrase plutôt que les premières virgules.
    pub natural_phrasing: bool,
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Hud {
    /// tl, tr, bl ou br.
    pub corner: String,
    /// Écran du HUD : 0 = écran principal, sinon numéro d'écran à partir de 1.
    pub monitor: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Agent {
    /// Faux : l'agent n'a pas les outils de pilotage de l'écran (capture,
    /// souris, clavier). Il garde les fichiers, le shell et les serveurs MCP.
    pub computer_use: bool,
    pub max_tool_iters: u32,
    /// Pause entre deux actions d'un même computer_act.
    pub action_gap_ms: u64,
    /// Pause minimale entre un clic et la frappe qui le suit : le champ cliqué
    /// doit avoir pris le focus, sinon le début du texte est perdu.
    pub focus_settle_ms: u64,
    /// Pause après chaque caractère tapé.
    pub type_delay_ms: u64,
    /// Dossier où sauver chaque capture (diagnostic) ; vide = désactivé.
    pub dump_frames: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Audio {
    pub preroll_s: f64,
    /// Petit son à l'appui et au relâchement d'une touche de déclenchement.
    pub cues: bool,
    /// `auto` (large-v3, Large-v3 Q5, Large-v3 Turbo Q5, Medium, puis Parakeet) ou le lot de transcription
    /// explicite de `models::TRANSCRIPTIONS`. Absent = `auto`.
    pub transcription: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Files {
    /// Dossiers où l'agent écrit, déplace, supprime et exécute sans confirmation.
    /// Partout ailleurs, il demande une confirmation vocale.
    pub allowed_dirs: Vec<String>,
    /// `false` : aucune confirmation, l'agent agit partout comme l'utilisateur.
    pub ask_outside: bool,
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
        Self { allowed_dirs: Vec::new(), ask_outside: true, shell_timeout_s: None }
    }
}
impl Default for Brain {
    fn default() -> Self {
        Self { provider: "chatgpt".into(), effort: "low".into() }
    }
}
impl Default for Hud {
    fn default() -> Self {
        Self { corner: "tr".into(), monitor: 0 }
    }
}
impl Default for Agent {
    fn default() -> Self {
        Self {
            computer_use: true,
            max_tool_iters: 24,
            action_gap_ms: 150,
            focus_settle_ms: 350,
            type_delay_ms: 8,
            dump_frames: String::new(),
        }
    }
}
impl Default for Audio {
    fn default() -> Self {
        Self { preroll_s: 0.48, cues: true, transcription: crate::models::AUTO.into() }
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

    /// Lit le fichier ; absent ou invalide = valeurs par défaut, avec l'erreur
    /// renvoyée pour affichage.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        let default = || Self::parse("").expect("config par défaut");
        match std::fs::read_to_string(path) {
            Ok(text) => match Self::parse(&text) {
                Ok(cfg) => (cfg, None),
                Err(e) => (default(), Some(format!("{} invalide : {e}", path.display()))),
            },
            Err(e) => (default(), Some(format!("{} illisible : {e}", path.display()))),
        }
    }

    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        Ok(())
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

/// Dossier des skills : fiches de savoir-faire que le modèle lit à la demande.
/// Toujours autorisé en lecture et en écriture.
pub fn skills_dir() -> PathBuf {
    root().join("skills")
}

pub fn path() -> PathBuf {
    match std::env::var("ALBERTBOT_CONFIG") {
        Ok(p) => PathBuf::from(p),
        Err(_) => root().join("albertbot.toml"),
    }
}

static CFG: RwLock<Option<Arc<Config>>> = RwLock::new(None);

/// Charge la configuration du fichier. Renvoie l'erreur de lecture, s'il y en a une.
pub fn init() -> Option<String> {
    let (cfg, err) = Config::load(&path());
    set(cfg);
    err
}

/// Remplace la configuration du processus (réglages appliqués à chaud).
pub fn set(cfg: Config) {
    *CFG.write().expect("config") = Some(Arc::new(cfg));
}

/// Configuration courante. Avant `init` (tests), valeurs par défaut.
pub fn get() -> Arc<Config> {
    if let Some(cfg) = CFG.read().expect("config").as_ref() {
        return cfg.clone();
    }
    Arc::new(Config::parse("").expect("config par défaut"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_usable_defaults() {
        let c = Config::parse("").unwrap();
        assert!(crate::codex::is_codex(&c.provider().unwrap().base_url));
        // Le fournisseur des sous-agents existe lui aussi.
        assert!(c.providers.contains_key(&c.subagents.provider));
        assert_eq!(c.agent.max_tool_iters, 24);
        assert!(c.files.allowed_dirs.is_empty() && c.files.ask_outside);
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
    fn notifications_are_off_by_default_and_round_trip() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.notifications, Notifications { enabled: false, missions: true, agenda: true, sound: true, night_sound: false });
        // Section partielle : les champs absents gardent leur valeur par défaut.
        let c = Config::parse("[notifications]\nenabled = true\nsound = false\n").unwrap();
        assert_eq!(c.notifications, Notifications { enabled: true, missions: true, agenda: true, sound: false, night_sound: false });
        let text = toml::to_string_pretty(&c).unwrap();
        assert!(text.contains("[notifications]"));
        assert_eq!(Config::parse(&text).unwrap(), c);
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
