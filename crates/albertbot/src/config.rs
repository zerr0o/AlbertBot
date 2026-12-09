//! Configuration au démarrage : albertbot.toml à la racine du repo (ou
//! ALBERTBOT_CONFIG). Parser plat maison — lignes `clef = valeur`, valeurs
//! entre guillemets ou numériques, commentaires `#` sur leur propre ligne.
//! Zéro dépendance ; le binaire compagnon albertbot-tools édite le même fichier.

use std::sync::RwLock;

#[derive(Clone, Debug)]
pub struct Config {
    pub brain_base_url: String,
    pub brain_model: String,
    pub brain_effort: String,
    pub hud_corner: String,
    pub max_tool_iters: u32,
    pub action_gap_ms: u64,
    pub dump_frames: String,
    pub preroll_s: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            brain_base_url: "http://127.0.0.1:8080/v1".into(),
            brain_model: "qwen4-35b-a3b".into(),
            brain_effort: "medium".into(),
            hud_corner: "tr".into(),
            max_tool_iters: 8,
            action_gap_ms: 150,
            dump_frames: String::new(),
            preroll_s: 0.48,
        }
    }
}

fn unquote(v: &str) -> Option<String> {
    let v = v.trim();
    v.strip_prefix('"')?.strip_suffix('"').map(str::to_string)
}

fn parse_line(line: &str, cfg: &mut Config) {
    let Some(eq) = line.find('=') else { return };
    let key = line[..eq].trim();
    let val = line[eq + 1..].trim();
    match key {
        "brain.base_url" => { if let Some(s) = unquote(val) { cfg.brain_base_url = s; } }
        "brain.model" => { if let Some(s) = unquote(val) { cfg.brain_model = s; } }
        "brain.effort" => { if let Some(s) = unquote(val) { cfg.brain_effort = s; } }
        "hud.corner" => { if let Some(s) = unquote(val) { cfg.hud_corner = s; } }
        "agent.max_tool_iters" => { if let Ok(n) = val.parse() { cfg.max_tool_iters = n; } }
        "agent.action_gap_ms" => { if let Ok(n) = val.parse() { cfg.action_gap_ms = n; } }
        "agent.dump_frames" => { if let Some(s) = unquote(val) { cfg.dump_frames = s; } }
        "audio.preroll_s" => { if let Ok(n) = val.parse() { cfg.preroll_s = n; } }
        _ => {}
    }
}

pub fn parse(text: &str, cfg: Config) -> Config {
    let mut cfg = cfg;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        parse_line(line, &mut cfg);
    }
    cfg
}

static CFG: RwLock<Option<Config>> = RwLock::new(None);

pub fn init(path: Option<&std::path::Path>) {
    let mut cfg = Config::default();
    if let Some(p) = path {
        match std::fs::read_to_string(p) {
            Ok(s) => cfg = parse(&s, cfg),
            Err(e) => eprintln!("[config] {p:?} illisible : {e} — valeurs par défaut"),
        }
    }
    *CFG.write().expect("config mutex") = Some(cfg);
}

pub fn get() -> Config {
    CFG.read().expect("config mutex").clone().unwrap_or_default()
}
