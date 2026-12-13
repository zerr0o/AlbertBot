//! Conclusions des sous-agents : format JSON demandé au modèle, lecture
//! tolérante et repli local pour les anciens bilans en texte libre.
//!
//! Le rapport complet reste dans la note consultable ; `Brief` ne garde que
//! des phrases courtes, nettoyées, prêtes pour la voix ou une synthèse.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::inbox::Kind;
use crate::subagents::State;

/// Consigne de fin de mission, à placer dans le prompt système du sous-agent.
pub(crate) const INSTRUCTIONS: &str = "Fin : quand la mission s'arrête, réponds une seule fois, sans appel d'outil, par un unique objet JSON, sans texte autour :\n\
{\"status\":\"done|blocked|failed\",\"headline\":\"…\",\"summary\":\"…\",\"blocker\":\"…\",\"next_action\":\"…\",\"requires\":\"none|main_agent|user|external\",\"notification\":\"silent|direct|summarize\",\"report\":\"…\"}\n\
- status : done seulement si l'objectif est atteint et vérifié ; blocked si un obstacle réel empêche de finir ; failed si une erreur empêche le travail. N'invente aucun résultat : ce qui n'est pas fait ou pas vérifié est dit comme tel.\n\
- headline : une phrase courte en français, lisible à voix haute, qui donne le résultat.\n\
- summary : une ou deux phrases simples : ce qui est fait et ce qui reste.\n\
- blocker : la cause précise du blocage ou de l'échec ; vide si done.\n\
- next_action : l'action utile suivante et qui peut la faire ; vide si rien.\n\
- requires : main_agent si l'assistant principal peut continuer (par exemple une action à l'écran : tu n'as ni écran ni réglages) ; user si une décision ou une autorisation de l'utilisateur est nécessaire ; external si un service ou une personne extérieure doit agir ; none sinon.\n\
- notification : silent seulement pour un succès que la mission demande explicitement de ne pas annoncer ; direct si la conclusion est claire en deux ou trois phrases ; summarize si elle est complexe.\n\
- headline, summary, blocker et next_action : phrases simples, sans chemin, commande, identifiant, secret ni markdown.\n\
- report : le compte rendu complet : ce qui est fait, fichiers créés ou modifiés, vérifications et méthode, résultats, ce qui reste ou n'a pas pu être vérifié. Les détails techniques vont ici.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Requires {
    #[default]
    None,
    MainAgent,
    User,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Silent,
    #[default]
    Direct,
    Summarize,
}

/// Conclusion courte d'une mission. Champs vides si absents.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Brief {
    pub headline: String,
    pub summary: String,
    pub blocker: String,
    pub next_action: String,
    pub requires: Requires,
    pub notification: Mode,
}

/// Longueur maximale d'un champ de `Brief`.
const FIELD: usize = 200;

impl Brief {
    /// Lecture directe : accroche et résultat, puis ce qui est fait, puis
    /// cause et suite utile. Deux ou trois phrases courtes, sans détail technique.
    pub(crate) fn spoken(&self) -> String {
        let mut parts = Vec::new();
        let headline = sentence(&first_sentence(&safe_line(&self.headline, 140)));
        if !headline.is_empty() {
            parts.push(headline);
        }
        // Les deux phrases du résumé peuvent porter des faits distincts.
        // Les garder ensemble, sans tronquer la seconde à la première période.
        let summary = sentence(&safe_line(&self.summary, FIELD).replace(". ", " ; "));
        if !summary.is_empty() && !parts.contains(&summary) {
            parts.push(summary);
        }
        let blocker = first_sentence(&safe_line(&self.blocker, 140));
        let next = first_sentence(&safe_line(&self.next_action, 120));
        let next = match self.requires {
            r if next.is_empty() => default_next(r).to_string(),
            Requires::MainAgent if !has_any(&norm(&next), &["je ", "j'", "albert", "agent principal", "relais"]) => {
                format!("Je peux prendre le relais sur demande : {}", lower_first(&next))
            }
            _ => next,
        };
        let last = match (blocker.is_empty(), next.is_empty()) {
            (false, false) => format!("{} ; {}", blocker.trim_end_matches(['.', ';', ' ']), lower_first(&next)),
            (false, true) => blocker,
            (true, false) => next,
            (true, true) => String::new(),
        };
        let last = sentence(&last);
        if !last.is_empty() && !parts.contains(&last) {
            parts.push(last);
        }
        parts.join(" ")
    }
}

/// Lit la conclusion d'un sous-agent : état, rapport complet pour la note, brief.
pub(crate) fn decode(outcome: anyhow::Result<String>, task: &str) -> (State, String, Brief) {
    let text = match outcome {
        Err(e) => {
            let report = format!("échec : {e:#}");
            if has_any(&norm(&report), AUTH) {
                return (State::Blocked, report.clone(), legacy(Kind::Blocked, task, &report));
            }
            return (State::Failed, report.clone(), legacy(Kind::Failed, task, &report));
        }
        Ok(text) => text,
    };
    if text.trim().is_empty() {
        let report = "Aucun compte rendu : résultat non vérifié.".to_string();
        return (State::Failed, report.clone(), legacy(Kind::Failed, task, &report));
    }
    if let Some(map) = parse_json(&text) {
        return from_json(&map, task, &text);
    }
    // Une réponse structurée tronquée ne doit devenir ni « terminé », ni du JSON lu à haute voix.
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with("```json") {
        let msg = "Compte rendu incomplet : résultat non vérifié.";
        let mut brief = legacy(Kind::Failed, task, msg);
        brief.blocker = msg.into();
        return (State::Failed, text, brief);
    }
    let state = if starts_with_word(&text, "BLOQUÉ") {
        State::Blocked
    } else if starts_with_word(&text, "ÉCHEC") {
        State::Failed
    } else {
        State::Done
    };
    let kind = match state {
        State::Blocked => Kind::Blocked,
        State::Failed => Kind::Failed,
        _ => Kind::Done,
    };
    let brief = legacy(kind, task, &text);
    (state, text, brief)
}

/// Repli local pour un texte libre : anciens bilans, cas internes, tell_user.
pub(crate) fn legacy(kind: Kind, task: &str, text: &str) -> Brief {
    let lines = plain_lines(text);
    let low = norm(text);
    let short = text.chars().count() <= 300 && lines.len() <= 3;
    let name = safe_line(task, 60);
    let mission = if name.is_empty() { "La mission".to_string() } else { format!("La mission « {name} »") };
    match kind {
        Kind::Blocked => {
            let body = lines.first().map(|l| strip_prefix_word(l, "BLOQUÉ")).unwrap_or_default();
            let (blocker, next_action, requires) = cause(&norm(&body), &low, &body);
            let headline = match purpose(&body) {
                Some(goal) => format!("La mission s'arrête avant {goal}."),
                None => format!("{mission} est bloquée."),
            };
            Brief { headline, summary: progress(&lines), blocker, next_action, requires, notification: Mode::Direct }
        }
        Kind::Failed => {
            let blocker = failure(&low);
            Brief {
                headline: format!("{mission} a échoué."),
                summary: progress(&lines),
                blocker,
                next_action: "Je peux relancer la mission si vous le souhaitez.".into(),
                requires: Requires::MainAgent,
                notification: Mode::Direct,
            }
        }
        Kind::Done => Brief {
            headline: format!("{mission} est terminée."),
            summary: lines.first().map(|l| safe_line(l, FIELD)).unwrap_or_default(),
            notification: if short { Mode::Direct } else { Mode::Summarize },
            ..Brief::default()
        },
        Kind::Update | Kind::Agenda | Kind::Reminder => Brief {
            headline: safe_line(&lines.join(" "), FIELD),
            notification: if short { Mode::Direct } else { Mode::Summarize },
            ..Brief::default()
        },
    }
}

/// Une ligne bornée, sans markdown, code, chemin, adresse ni jeton apparent.
pub(crate) fn safe_line(text: &str, max: usize) -> String {
    let redacted = crate::journal::redact(text).replace("[secret masqué]", "");
    let joined = plain_lines(&redacted).join(" ");
    let words: Vec<&str> = joined.split_whitespace().filter(|w| !unsafe_word(w)).collect();
    let mut line = words.join(" ");
    for (from, to) in [(" .", "."), (" ,", ","), ("( )", ""), ("()", ""), (": :", ":")] {
        line = line.replace(from, to);
    }
    let line = line.trim().trim_start_matches([':', ',', ';', '-', ' ']).trim().to_string();
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max.saturating_sub(1)).collect();
    if let Some(space) = cut.rfind(' ') {
        if space > cut.len() / 2 {
            cut.truncate(space);
        }
    }
    format!("{}…", cut.trim_end_matches([' ', ',', ';', ':', '-', '.']))
}

// ------------------------------------------------------------------ JSON

fn parse_json(text: &str) -> Option<Map<String, Value>> {
    let mut candidates = Vec::new();
    let mut fenced = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            if inside {
                candidates.push(std::mem::take(&mut fenced));
            }
            inside = !inside;
        } else if inside {
            fenced.push_str(line);
            fenced.push('\n');
        }
    }
    candidates.push(text.trim().to_string());
    if let (Some(a), Some(b)) = (text.find('{'), text.rfind('}')) {
        if a < b {
            candidates.push(text[a..=b].to_string());
        }
    }
    candidates.into_iter().find_map(|c| match serde_json::from_str::<Value>(c.trim()) {
        Ok(Value::Object(map)) if map.contains_key("status") || map.contains_key("headline") => Some(map),
        _ => None,
    })
}

fn field(map: &Map<String, Value>, key: &str) -> String {
    match map.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Null) | None => String::new(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

fn from_json(map: &Map<String, Value>, task: &str, raw: &str) -> (State, String, Brief) {
    let headline = field(map, "headline");
    let summary = field(map, "summary");
    let blocker = field(map, "blocker");
    let next_action = field(map, "next_action");
    let report = field(map, "report");
    let status = norm(&field(map, "status"));
    let requires = match norm(&field(map, "requires")).replace(['-', ' '], "_").as_str() {
        "none" | "aucun" => Some(Requires::None),
        "main_agent" | "main" | "agent" | "assistant" => Some(Requires::MainAgent),
        "user" | "utilisateur" => Some(Requires::User),
        "external" | "externe" => Some(Requires::External),
        _ => None,
    };
    let mut state = match status.as_str() {
        "done" | "success" | "ok" | "terminé" => State::Done,
        "blocked" | "bloqué" => State::Blocked,
        "failed" | "failure" | "error" | "échec" => State::Failed,
        // Statut absent ou illisible : jamais un succès.
        _ if !blocker.is_empty() || matches!(requires, Some(r) if r != Requires::None) => State::Blocked,
        _ => State::Failed,
    };
    if state == State::Done && headline.is_empty() && summary.is_empty() && report.is_empty() {
        return decode(Ok(String::new()), task);
    }
    if state == State::Done && (!blocker.is_empty() || starts_with_word(raw, "BLOQUÉ")) {
        state = State::Blocked;
    }
    let mut full = Vec::new();
    for (label, value) in [("", &headline), ("", &summary), ("Blocage : ", &blocker), ("Suite : ", &next_action)] {
        if !value.is_empty() && !report.contains(value.as_str()) {
            full.push(format!("{label}{value}"));
        }
    }
    if !report.is_empty() {
        full.push(report.clone());
    }
    if !status_is_valid(&status) {
        full.push(format!("Statut final illisible : résultat non vérifié.\n{raw}"));
    }
    let full = full.join("\n");

    let kind = match state {
        State::Done => Kind::Done,
        State::Blocked => Kind::Blocked,
        _ => Kind::Failed,
    };
    let fallback = legacy(kind, task, if !blocker.is_empty() { &blocker } else if report.is_empty() { &full } else { &report });
    let requires = requires.filter(|r| state != State::Blocked || *r != Requires::None)
        .unwrap_or(if state == State::Done { Requires::None } else { fallback.requires });
    let pick = |value: &str, default: String| {
        let value = safe_line(value, FIELD);
        if value.is_empty() { default } else { value }
    };
    let mut brief = Brief {
        headline: pick(&headline, fallback.headline.clone()),
        summary: pick(&summary, if state == State::Done && !headline.is_empty() { String::new() } else { fallback.summary }),
        blocker: if state == State::Done { safe_line(&blocker, FIELD) } else { pick(&blocker, fallback.blocker.clone()) },
        next_action: if requires == fallback.requires && state != State::Done {
            pick(&next_action, fallback.next_action)
        } else {
            safe_line(&next_action, FIELD)
        },
        requires,
        notification: match norm(&field(map, "notification")).as_str() {
            "silent" => Mode::Silent,
            "direct" => Mode::Direct,
            "summarize" | "summary" => Mode::Summarize,
            _ if state == State::Done && summary.chars().count() > 300 => Mode::Summarize,
            _ => Mode::Direct,
        },
    };
    if !status_is_valid(&status) {
        // Statut illisible : on ne lit pas une accroche qui pourrait annoncer un succès.
        let name = safe_line(task, 60);
        brief.headline = if name.is_empty() {
            "La mission se termine sans résultat vérifié.".into()
        } else {
            format!("La mission « {name} » se termine sans résultat vérifié.")
        };
        brief.summary.clear();
        if blocker.is_empty() {
            brief.blocker = "Le compte rendu final n'indique pas clairement le résultat.".into();
        }
    }
    // Un blocage ou un échec n'est jamais silencieux.
    if brief.notification == Mode::Silent && state != State::Done {
        brief.notification = Mode::Direct;
    }
    (state, full, brief)
}

fn status_is_valid(status: &str) -> bool {
    matches!(status, "done" | "success" | "ok" | "terminé" | "blocked" | "bloqué" | "failed" | "failure" | "error" | "échec")
}

// ------------------------------------------------------------------ repli texte

const SCREEN: &[&str] = &["écran", "affichage", "interface graphique", "fenêtre", "clic", "souris", "bureau windows"];
const AUTH: &[&str] = &["autoris", "permission", "confirmation", "accès refusé", "refus", "denied", "droits administrateur"];
const EXTERNAL: &[&str] = &["indisponible", "quota", "serveur", "réseau", "connexion", "en attente d"];

/// Cause, suite et responsable d'un blocage, d'après la première ligne puis tout le texte.
fn cause(first: &str, all: &str, body: &str) -> (String, String, Requires) {
    for text in [first, all] {
        if has_any(text, SCREEN) {
            return (
                "Le sous-agent n'a pas accès à l'écran.".into(),
                "Je peux prendre le relais à l'écran si vous le demandez.".into(),
                Requires::MainAgent,
            );
        }
        if has_any(text, AUTH) {
            return (
                "Une autorisation manque pour continuer.".into(),
                "Votre accord est nécessaire pour reprendre.".into(),
                Requires::User,
            );
        }
        if has_any(text, EXTERNAL) {
            return (
                "Un service extérieur ne répond pas.".into(),
                "Il faudra réessayer plus tard.".into(),
                Requires::External,
            );
        }
    }
    let blocker = safe_line(body, FIELD);
    let blocker = if blocker.is_empty() { "La cause du blocage n'est pas précisée.".into() } else { blocker };
    (blocker, "Dites-moi comment poursuivre.".into(), Requires::User)
}

fn failure(low: &str) -> String {
    if low.contains("aucun compte rendu") {
        "Aucun compte rendu n'a été produit : le résultat n'est pas vérifié.".into()
    } else if low.contains("limite de") && low.contains("étapes") {
        "Le travail a dépassé la limite d'étapes sans conclusion.".into()
    } else if has_any(low, &["timeout", "timed out", "délai", "expiré"]) {
        "Le délai a expiré avant la fin du travail.".into()
    } else if has_any(low, &["http", "réseau", "connexion", "connection", "401", "403", "429", "500", "503"]) {
        "Le service du modèle n'a pas répondu correctement.".into()
    } else {
        "Une erreur technique a interrompu le travail.".into()
    }
}

/// « … nécessaire pour lancer X » donne « de lancer X ».
fn purpose(body: &str) -> Option<String> {
    let at = body.find(" pour ")?;
    let rest = body[at + " pour ".len()..].trim().trim_end_matches(['.', '…', ' ', '!']);
    let rest = safe_line(rest, 80);
    let verb = rest.split_whitespace().next()?.to_lowercase();
    if rest.ends_with('…') || !(verb.ends_with("er") || verb.ends_with("ir") || verb.ends_with("re")) {
        return None;
    }
    let elided = verb.starts_with(['a', 'e', 'é', 'i', 'o', 'u', 'h']);
    Some(if elided { format!("d'{rest}") } else { format!("de {rest}") })
}

/// Reprendre les faits tels qu'écrits, sujet et négations compris. Ne pas
/// déduire « rien n'a démarré » d'une phrase comme « aucune erreur au lancement ».
fn progress(lines: &[String]) -> String {
    let mut facts = Vec::new();
    for line in lines.iter().skip(1) {
        let low = norm(line);
        if ["à faire", "reste", "prochaine", "pour ", "à l'écran"].iter().any(|p| low.starts_with(*p)) { continue; }
        if has_any(&low, &["téléchargé", "extrait", "vérifié", "installé", "configuré", "identifié", "créé", "modifié",
            "copié", "compilé", "préparé", "sauvegardé", "corrigé", "analysé", "aucun test", "pas encore lancé"]) {
            let fact = safe_line(line, 110);
            if !fact.is_empty() { facts.push(fact.trim_end_matches('.').to_string()); }
        }
        if facts.len() == 2 { break; }
    }
    safe_line(&facts.join(" ; "), FIELD)
}

// ------------------------------------------------------------------ texte

/// Lignes lisibles : hors blocs de code, sans marqueurs de liste ni markdown.
fn plain_lines(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        // Le code en ligne est retiré : pas de commande lue à voix haute.
        let no_code: String = line.split('`').step_by(2).collect::<Vec<_>>().join(" ");
        let mut l = no_code.replace("**", "").replace("__", "").replace(['*', '#', '>', '|'], " ");
        l = l.trim().trim_start_matches(['-', '+', '•', ' ']).trim().to_string();
        let digits = l.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && l[digits..].starts_with(['.', ')']) {
            l = l[digits + 1..].trim().to_string();
        }
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if !l.is_empty() {
            out.push(l);
        }
    }
    out
}

fn unsafe_word(word: &str) -> bool {
    let w = word.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '(' | ')' | '"' | '\'' | '«' | '»' | '[' | ']'));
    let low = w.to_lowercase();
    let chars: Vec<char> = w.chars().collect();
    let slashes = w.matches('/').count();
    low.contains("://")
        || low.starts_with("www.")
        || w.contains('\\')
        || (chars.len() > 2 && chars[0].is_ascii_alphabetic() && chars[1] == ':' && matches!(chars[2], '\\' | '/'))
        || w.starts_with('/')
        || w.starts_with("~/")
        || w.starts_with('$')
        || w.starts_with("--")
        || slashes >= 2
        || (slashes == 1 && w.split('/').nth(1).is_some_and(|tail| tail.contains('.')))
        || ["sk-", "ghp_", "gho_", "xox", "bearer", "eyj"].iter().any(|p| low.starts_with(p))
        || (low.contains('=') && ["key", "token", "secret", "pass", "pwd"].iter().any(|k| low.contains(k)))
        || (chars.len() >= 24
            && chars.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '='))
            && chars.iter().any(|c| c.is_ascii_digit()))
}

fn norm(text: &str) -> String {
    text.to_lowercase().replace(['’', '`'], "'")
}

fn has_any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|w| text.contains(w))
}

fn starts_with_word(text: &str, word: &str) -> bool {
    text.trim_start_matches([' ', '\n', '\r', '\t', '*', '#', '-', '>']).to_uppercase().starts_with(word)
}

fn strip_prefix_word(line: &str, word: &str) -> String {
    if !starts_with_word(line, word) {
        return line.to_string();
    }
    let trimmed = line.trim_start_matches([' ', '*', '#', '-', '>']);
    let rest: String = trimmed.chars().skip(word.chars().count()).collect();
    rest.trim_start_matches([' ', '*', ':', '-', '—', '.']).trim().to_string()
}

fn first_sentence(text: &str) -> String {
    let mut end = text.len();
    for (i, c) in text.char_indices() {
        if matches!(c, '.' | '!' | '?') && text[i + c.len_utf8()..].starts_with(' ') {
            end = i + c.len_utf8();
            break;
        }
    }
    text[..end].trim().to_string()
}

fn sentence(text: &str) -> String {
    let t = text.trim();
    if t.is_empty() || t.ends_with(['.', '!', '?', '…']) {
        return t.to_string();
    }
    format!("{}.", t.trim_end_matches([',', ';', ':', ' ']))
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn default_next(requires: Requires) -> &'static str {
    match requires {
        Requires::None => "",
        Requires::MainAgent => "Je peux prendre le relais si vous le demandez.",
        Requires::User => "Votre décision est nécessaire pour continuer.",
        Requires::External => "Il faut attendre une action extérieure.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD_BLOCKED: &str = "BLOQUÉ : reprise à l’écran par AlbertBot nécessaire pour lancer le benchmark.\n- **CrystalDiskMark** téléchargé et extrait. Signatures vérifiées.\n- Cible : disque vérifié.\nÀ l’écran : ouvrir l’exécutable...\nAucun test lancé à ce stade.";

    fn check_screen_blocker(text: &str, tool: &str) {
        let (state, report, brief) = decode(Ok(text.to_string()), "Mesurer la vitesse du disque");
        assert_eq!(state, State::Blocked);
        assert_eq!(report, text, "le rapport complet est conservé");
        assert_eq!(brief.requires, Requires::MainAgent);
        assert_eq!(brief.notification, Mode::Direct);
        let voice = brief.spoken();
        let low = voice.to_lowercase();
        assert!(low.contains("lancer le benchmark"), "{voice}");
        assert!(low.contains("téléchargé") && low.contains("vérifiées"), "{voice}");
        assert!(low.contains("pas accès à l'écran"), "{voice}");
        assert!(low.contains("relais") && low.contains("si vous le demandez"), "{voice}");
        assert!(low.contains(&tool.to_lowercase()), "{voice}");
        assert!(low.contains("avant de lancer"), "{voice}");
        for bad in ["**", "ouvrir l", "a démarré", "en cours d'exécution", "bloqué :"] {
            assert!(!low.contains(bad), "{bad} dans {voice}");
        }
        let sentences = voice.matches(['.', '!', '?']).count();
        assert!((2..=3).contains(&sentences), "{voice}");
    }

    #[test]
    fn old_screen_blocker_becomes_a_clear_sentence() {
        check_screen_blocker(OLD_BLOCKED, "CrystalDiskMark");
        // Aucun nom de logiciel codé en dur : même résultat avec un autre outil.
        check_screen_blocker(&OLD_BLOCKED.replace("CrystalDiskMark", "OutilQuelconque"), "OutilQuelconque");
        let legacy_brief = legacy(Kind::Blocked, "Mesurer la vitesse du disque", OLD_BLOCKED);
        assert_eq!(legacy_brief.blocker, "Le sous-agent n'a pas accès à l'écran.");
    }

    #[test]
    fn json_in_markdown_fence_is_read() {
        let text = "Voici :\n```json\n{\"status\":\"done\",\"headline\":\"Les tests passent.\",\"summary\":\"Trois fichiers corrigés.\",\"blocker\":\"\",\"next_action\":\"\",\"requires\":\"none\",\"notification\":\"silent\",\"report\":\"Fichiers : a.rs, b.rs, c.rs. Vérifié par 42 tests.\"}\n```";
        let (state, report, brief) = decode(Ok(text.into()), "Corriger");
        assert_eq!(state, State::Done);
        assert!(report.contains("42 tests") && report.contains("Les tests passent."));
        assert_eq!(brief.notification, Mode::Silent);
        assert_eq!(brief.requires, Requires::None);
        assert_eq!(brief.spoken(), "Les tests passent. Trois fichiers corrigés.");
    }

    #[test]
    fn missing_or_bad_status_is_never_success() {
        let (state, report, brief) = decode(Ok("{\"headline\":\"Tout va bien.\",\"report\":\"détail\"}".into()), "t");
        assert_eq!(state, State::Failed);
        assert!(report.contains("non vérifié") && report.contains("détail"));
        assert!(!brief.blocker.is_empty());
        let (state, _, brief) = decode(Ok("{\"status\":\"peut-être\",\"blocker\":\"Mot de passe requis.\",\"requires\":\"user\"}".into()), "t");
        assert_eq!(state, State::Blocked);
        assert_eq!(brief.requires, Requires::User);
        // Notification et requires malformés : valeurs sûres.
        let (state, _, brief) = decode(Ok("{\"status\":\"blocked\",\"headline\":\"Arrêt.\",\"requires\":42,\"notification\":\"silent\"}".into()), "t");
        assert_eq!(state, State::Blocked);
        assert_eq!(brief.notification, Mode::Direct);
        assert_ne!(brief.requires, Requires::None);
        assert!(!brief.blocker.is_empty());
    }

    #[test]
    fn technical_failures_and_refusals() {
        let (state, report, brief) = decode(Err(anyhow::anyhow!("limite de 40 étapes atteinte sans compte rendu")), "t");
        assert_eq!(state, State::Failed);
        assert!(report.contains("40 étapes"));
        assert!(brief.spoken().contains("limite d'étapes"));
        let (state, _, brief) = decode(Err(anyhow::anyhow!("accès refusé : C:\\Users\\x\\secret.txt")), "t");
        assert_eq!(state, State::Blocked);
        assert_eq!(brief.requires, Requires::User);
        assert!(!brief.spoken().contains("C:"));
        let (state, _, _) = decode(Ok("  \n".into()), "t");
        assert_eq!(state, State::Failed);
        let refusal = "BLOQUÉ : une opération hors des dossiers autorisés requiert une confirmation. Aucune autorisation accordée.";
        let (state, _, brief) = decode(Ok(refusal.into()), "t");
        assert_eq!(state, State::Blocked);
        assert_eq!(brief.requires, Requires::User);
    }

    #[test]
    fn free_text_report_stays_done() {
        let (state, report, brief) = decode(Ok("Tests exécutés.".into()), "Lancer les tests");
        assert_eq!(state, State::Done);
        assert_eq!(report, "Tests exécutés.");
        assert_eq!(brief.spoken(), "La mission « Lancer les tests » est terminée. Tests exécutés.");
    }

    #[test]
    fn safe_line_hides_paths_secrets_code_and_is_bounded() {
        let line = safe_line("## **Fait** : voir `cargo test` dans C:\\Users\\moi\\a.txt et https://x.io/a avec sk-abcdef123 et token=abc.", 200);
        assert!(line.starts_with("Fait") && !line.contains("abc") && !line.contains("moi") && !line.contains("cargo") && !line.contains("https"), "{line}");
        assert!(!safe_line("password: confidentiel et Bearer tokenbidon", 100).contains("confidentiel"));
        let long = safe_line(&"mot ".repeat(100), 30);
        assert!(long.chars().count() <= 30 && long.ends_with('…'));
        assert_eq!(safe_line("- Une phrase\n- puis une autre", 100), "Une phrase puis une autre");
    }

    #[test]
    fn update_message_is_read_as_is() {
        let brief = legacy(Kind::Update, "t", "**Info** : la copie est à moitié faite.");
        assert_eq!(brief.spoken(), "Info : la copie est à moitié faite.");
        let json = serde_json::to_value(&brief).unwrap();
        assert_eq!(json["requires"], "none");
        assert_eq!(json["notification"], "direct");
    }
}
