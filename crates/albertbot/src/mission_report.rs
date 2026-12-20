//! Conclusions des sous-agents : format JSON demandé au modèle, lecture
//! tolérante et repli local pour les anciens bilans en texte libre.
//!
//! Le rapport complet reste dans la note consultable ; `Brief` ne garde que
//! des phrases courtes, nettoyées, prêtes pour la voix ou une synthèse.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::i18n::{language, Language};
use crate::inbox::Kind;
use crate::subagents::State;

/// Consigne de fin de mission, à placer dans le prompt système du sous-agent.
/// Les clés et valeurs JSON restent identiques dans les deux langues.
pub(crate) fn instructions(lang: Language) -> &'static str {
    match lang {
        Language::Fr => "Fin : quand la mission s'arrête, réponds une seule fois, sans appel d'outil, par un unique objet JSON, sans texte autour :\n\
{\"status\":\"done|blocked|failed\",\"headline\":\"…\",\"summary\":\"…\",\"blocker\":\"…\",\"next_action\":\"…\",\"requires\":\"none|main_agent|user|external\",\"notification\":\"silent|direct|summarize\",\"report\":\"…\"}\n\
- status : done seulement si l'objectif est atteint et vérifié ; blocked si un obstacle réel empêche de finir ; failed si une erreur empêche le travail. N'invente aucun résultat : ce qui n'est pas fait ou pas vérifié est dit comme tel.\n\
- headline : une phrase courte en français, lisible à voix haute, qui donne le résultat.\n\
- summary : une ou deux phrases simples : ce qui est fait et ce qui reste.\n\
- blocker : la cause précise du blocage ou de l'échec ; vide si done.\n\
- next_action : l'action utile suivante et qui peut la faire ; vide si rien.\n\
- requires : main_agent si l'assistant principal peut continuer (par exemple une action à l'écran : tu n'as ni écran ni réglages) ; user si une décision ou une autorisation de l'utilisateur est nécessaire ; external si un service ou une personne extérieure doit agir ; none sinon.\n\
- Si le travail est terminé et vérifié mais que la suite revient à l’utilisateur, indique done + user, next_action (action précise) et handoff_reason (pourquoi lui seul peut la faire). Si une étape indispensable manque, indique blocked.\n\
- notification : silent seulement pour un succès que la mission demande explicitement de ne pas annoncer ; direct si la conclusion est claire en deux ou trois phrases ; summarize si elle est complexe.\n\
- headline, summary, blocker et next_action : phrases simples, sans chemin, commande, identifiant, secret ni markdown.\n\
- report : le compte rendu complet : ce qui est fait, fichiers créés ou modifiés, vérifications et méthode, résultats, ce qui reste ou n'a pas pu être vérifié. Les détails techniques vont ici.",
        Language::En => "End: when the mission stops, reply once, without any tool call, with a single JSON object and no text around it:\n\
{\"status\":\"done|blocked|failed\",\"headline\":\"…\",\"summary\":\"…\",\"blocker\":\"…\",\"next_action\":\"…\",\"requires\":\"none|main_agent|user|external\",\"notification\":\"silent|direct|summarize\",\"report\":\"…\"}\n\
- status: done only if the goal is reached and verified; blocked if a real obstacle prevents finishing; failed if an error prevents the work. Never invent a result: say plainly what is not done or not verified.\n\
- headline: one short sentence in English, easy to read aloud, that gives the result.\n\
- summary: one or two simple sentences: what is done and what remains.\n\
- blocker: the precise cause of the blocker or failure; empty if done.\n\
- next_action: the next useful action and who can do it; empty if nothing.\n\
- requires: main_agent if the main assistant can continue (for example an on-screen action: you have no screen and no settings); user if a decision or permission from the user is needed; external if an outside service or person must act; none otherwise.\n\
- For verified completion followed by a user handoff, set done + user, next_action (specific action) and handoff_reason (why the user is needed). If a required step is missing, set blocked.\n\
- notification: silent only for a success that the mission explicitly asks not to announce; direct if the conclusion is clear in two or three sentences; summarize if it is complex.\n\
- headline, summary, blocker and next_action: simple sentences, with no path, command, identifier, secret or markdown.\n\
- report: the full report: what is done, files created or modified, checks and method, results, what remains or could not be verified. Technical details go here.",
    }
}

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
    fn obsolete_title(&self) -> bool {
        matches!(self.headline.trim().trim_end_matches('.'), "Résultat non vérifié" | "Result not verified")
    }

    /// Les anciennes alertes sont réhydratées depuis le journal. Ce texte
    /// automatique n’apporte aucune information sur la mission ni sa demande.
    pub(crate) fn obsolete_notice(&self) -> bool {
        self.obsolete_title() && self.summary.is_empty()
            && matches!(self.blocker.as_str(),
                "Le bilan ne permet pas de confirmer le résultat." | "The report does not establish the result."
                | "La mission n’a pas fourni de preuve vérifiable." | "The mission provided no verifiable evidence.")
            && matches!(self.next_action.as_str(),
                "Demandez à Albert de vérifier le résultat de la mission." | "Ask Albert to verify the mission result."
                | "Vérifiez les fichiers concernés avant de poursuivre." | "Check the affected files before continuing.")
    }

    /// Lecture directe : accroche et résultat, puis ce qui est fait, puis
    /// cause et suite utile. Deux ou trois phrases courtes, sans détail technique.
    pub(crate) fn spoken(&self) -> String {
        self.spoken_in(language())
    }

    pub(crate) fn spoken_in(&self, lang: Language) -> String {
        if self.obsolete_notice() { return String::new(); }
        let sep = t(lang, " ; ", "; ");
        let mut parts = Vec::new();
        let headline = if self.summary.is_empty() && self.requires == Requires::None && self.blocker.is_empty() {
            sentence(&safe_line(&self.headline, FIELD))
        } else {
            sentence(&first_sentence(&safe_line(&self.headline, 140)))
        };
        if !headline.is_empty() && !self.obsolete_title() {
            parts.push(headline);
        }
        // Les deux phrases du résumé peuvent porter des faits distincts.
        // Les garder ensemble, sans tronquer la seconde à la première période.
        let summary = sentence(&safe_line(&self.summary, FIELD).replace(". ", sep));
        if !summary.is_empty() && !parts.contains(&summary) {
            parts.push(summary);
        }
        // Une cause ou une question peut être dans la seconde phrase.
        let blocker = safe_line(&self.blocker, FIELD);
        let next = safe_line(&self.next_action, FIELD);
        let next = match self.requires {
            r if next.is_empty() => default_next(r, lang).to_string(),
            Requires::MainAgent
                if !has_any(&norm(&next), &["je ", "j'", "albert", "agent principal", "relais", "i can", "i will", "i'll", "main agent", "take over"]) =>
            {
                match lang {
                    Language::Fr => format!("Je peux prendre le relais sur demande : {}", lower_first(&next)),
                    Language::En => format!("I can take over on request: {}", lower_first(&next)),
                }
            }
            _ => next,
        };
        let last = match (blocker.is_empty(), next.is_empty()) {
            (false, false) if blocker != next => format!("{}{sep}{}", blocker.trim_end_matches('.'), next),
            (false, _) => blocker,
            _ => next,
        };
        let last = sentence(&last);
        if !last.is_empty() && !parts.contains(&last) { parts.push(last); }
        parts.join(" ")
    }
}

/// Lit la conclusion d'un sous-agent : état, rapport complet pour la note, brief.
pub(crate) fn decode(outcome: anyhow::Result<String>, task: &str) -> (State, String, Brief) {
    decode_in(outcome, task, language())
}

/// Les mots-clés lus sont reconnus dans les deux langues ; `lang` règle seulement les phrases produites.
pub(crate) fn decode_in(outcome: anyhow::Result<String>, task: &str, lang: Language) -> (State, String, Brief) {
    let text = match outcome {
        Err(e) => {
            let report = match lang {
                Language::Fr => format!("échec : {e:#}"),
                Language::En => format!("failure: {e:#}"),
            };
            if has_any(&norm(&report), AUTH) {
                return (State::Blocked, report.clone(), legacy_in(Kind::Blocked, task, &report, lang));
            }
            return (State::Failed, report.clone(), legacy_in(Kind::Failed, task, &report, lang));
        }
        Ok(text) => text,
    };
    if text.trim().is_empty() {
        let report = t(lang, "Le sous-agent n’a envoyé aucun bilan.", "The subagent did not send a report.").to_string();
        return (State::Failed, report.clone(), legacy_in(Kind::Failed, task, &report, lang));
    }
    if let Some(map) = parse_json(&text) {
        return from_json(&map, task, &text, lang);
    }
    // Une réponse structurée tronquée ne doit devenir ni « terminé », ni du JSON lu à haute voix.
    let trimmed = text.trim_start();
    if trimmed.starts_with('{') || trimmed.starts_with("```json") {
        let msg = t(lang, "Le compte rendu du sous-agent est incomplet.", "The subagent report is incomplete.");
        let mut brief = legacy_in(Kind::Failed, task, msg, lang);
        brief.blocker = msg.into();
        return (State::Failed, text, brief);
    }
    let state = if starts_with_word(&text, "BLOQUÉ") || starts_with_word(&text, "BLOCKED") {
        State::Blocked
    } else if starts_with_word(&text, "ÉCHEC") || starts_with_word(&text, "FAILED") {
        State::Failed
    } else {
        State::Done
    };
    let kind = match state {
        State::Blocked => Kind::Blocked,
        State::Failed => Kind::Failed,
        _ => Kind::Done,
    };
    let brief = legacy_in(kind, task, &text, lang);
    (state, text, brief)
}

/// Repli local pour un texte libre : anciens bilans, cas internes, tell_user.
pub(crate) fn legacy(kind: Kind, task: &str, text: &str) -> Brief {
    legacy_in(kind, task, text, language())
}

pub(crate) fn legacy_in(kind: Kind, task: &str, text: &str, lang: Language) -> Brief {
    let lines = plain_lines(text);
    let low = norm(text);
    let short = text.chars().count() <= 300 && lines.len() <= 3;
    let name = safe_line(task, 60);
    let mission = match (lang, name.is_empty()) {
        (Language::Fr, true) => "La mission".to_string(),
        (Language::Fr, false) => format!("La mission « {name} »"),
        (Language::En, true) => "The mission".to_string(),
        (Language::En, false) => format!("The mission \"{name}\""),
    };
    match kind {
        Kind::Blocked => {
            let body = lines.first().map(|l| strip_prefix_word(&strip_prefix_word(l, "BLOQUÉ"), "BLOCKED")).unwrap_or_default();
            let (blocker, next_action, requires) = cause(&norm(&body), &low, &body, lang);
            // La tournure « avant de … » n'existe qu'en français.
            let headline = match purpose(&body).filter(|_| lang == Language::Fr) {
                Some(goal) => format!("La mission s'arrête avant {goal}."),
                None => format!("{mission} {}.", t(lang, "est bloquée", "is blocked")),
            };
            Brief { headline, summary: progress(&lines), blocker, next_action, requires, notification: Mode::Direct }
        }
        Kind::Failed => {
            let blocker = failure(&low, lang);
            Brief {
                headline: format!("{mission} {}.", t(lang, "a échoué", "failed")),
                summary: progress(&lines),
                blocker,
                next_action: t(lang, "Je peux relancer la mission si vous le souhaitez.", "I can restart the mission if you wish.").into(),
                requires: Requires::MainAgent,
                notification: Mode::Direct,
            }
        }
        Kind::Done => Brief {
            headline: format!("{mission} {}.", t(lang, "est terminée", "is finished")),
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

// Le complément ne peut remplacer ni le rapport initial ni son statut.
pub(super) fn complete_handoff(original: &str, fix: &str) -> Option<String> {
    let mut map = parse_json(original)?;
    let details = parse_json(fix)?;
    for key in ["next_action", "handoff_reason"] {
        map.insert(key.into(), Value::String(safe_line(&field(&details, key), 120)));
    }
    Some(Value::Object(map).to_string())
}

/// Repli pour les anciennes délégations qui n’indiquaient pas reply_only.
pub(super) fn reply_only(task: &str) -> bool {
    let t = norm(task);
    has_any(&t, &["sans outil", "sans utiliser d'outil", "aucun outil", "sans fichier", "uniquement en réponse",
        "without tools", "without using tools", "no tools", "without files", "reply only"])
        && has_any(&t, &["réponse finale", "réponds", "répondre", "en réponse", "dis ", "final answer", "final reply", "reply with", "reply only"])
}

/// Seuls les champs publics peuvent livrer le texte. Jamais le rapport privé.
pub(super) fn requested_reply(task: &str, raw: &str) -> Option<String> {
    let map = parse_json(raw)?;
    if field(&map, "status") != "done" || field(&map, "requires") != "none"
        || !field(&map, "blocker").is_empty() || !field(&map, "next_action").is_empty() { return None; }
    let answer = ["summary", "headline"].iter().find_map(|k| map.get(*k)?.as_str().map(str::trim).filter(|s| !s.is_empty()))?;
    if safe_line(answer, FIELD) != answer { return None; }
    for (open, close) in [('«', '»'), ('“', '”'), ('"', '"')] {
        if let Some((_, rest)) = task.split_once(open) {
            if let Some((literal, _)) = rest.split_once(close) {
                return (literal.trim() == answer).then(|| answer.to_string());
            }
        }
    }
    if matches!(norm(answer).trim_end_matches(['.', '!', ' ']),
        "ok" | "terminé" | "fait" | "c'est fait" | "mission terminée" | "done" | "completed" | "mission complete") { return None; }
    Some(answer.to_string())
}

fn user_handoff(raw: &str) -> Option<bool> {
    let map = parse_json(raw)?;
    if field(&map, "status") != "done" || field(&map, "requires") != "user" || !field(&map, "blocker").is_empty() { return None; }
    Some(!handoff_reason(raw).is_empty() && !safe_line(&field(&map, "next_action"), 120).is_empty())
}

pub(super) fn needs_handoff_detail(raw: &str) -> bool { user_handoff(raw) == Some(false) }
pub(super) fn valid_handoff(raw: &str) -> bool { user_handoff(raw) == Some(true) }

pub(super) fn handoff_reason(raw: &str) -> String {
    parse_json(raw).map(|map| safe_line(&field(&map, "handoff_reason"), FIELD)).unwrap_or_default()
}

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

fn from_json(map: &Map<String, Value>, task: &str, raw: &str, lang: Language) -> (State, String, Brief) {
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
        return decode_in(Ok(String::new()), task, lang);
    }
    if state == State::Done && (!blocker.is_empty() || starts_with_word(raw, "BLOQUÉ") || starts_with_word(raw, "BLOCKED")) {
        state = State::Blocked;
    }
    let mut full = Vec::new();
    for (label, value) in [("", &headline), ("", &summary), (t(lang, "Blocage : ", "Blocker: "), &blocker), (t(lang, "Suite : ", "Next: "), &next_action)] {
        if !value.is_empty() && !report.contains(value.as_str()) {
            full.push(format!("{label}{value}"));
        }
    }
    if !report.is_empty() {
        full.push(report.clone());
    }
    if !status_is_valid(&status) {
        full.push(format!("{}\n{raw}", t(lang, "Statut final illisible.", "Unreadable final status.")));
    }
    let full = full.join("\n");

    let kind = match state {
        State::Done => Kind::Done,
        State::Blocked => Kind::Blocked,
        _ => Kind::Failed,
    };
    let fallback = legacy_in(kind, task, if !blocker.is_empty() { &blocker } else if report.is_empty() { &full } else { &report }, lang);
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
        brief.headline = t(lang, "Le bilan de la mission est incomplet.", "The mission report is incomplete.").into();
        brief.summary.clear();
        if blocker.is_empty() {
            brief.blocker = t(lang, "Le compte rendu final n'indique pas clairement le résultat.", "The final report does not state the result clearly.").into();
        }
    }
    // Le motif et la question ne doivent pas être reformulés par un second modèle.
    if state != State::Done || brief.requires != Requires::None {
        brief.notification = Mode::Direct;
    }
    (state, full, brief)
}

fn status_is_valid(status: &str) -> bool {
    matches!(status, "done" | "success" | "ok" | "terminé" | "blocked" | "bloqué" | "failed" | "failure" | "error" | "échec")
}

// ------------------------------------------------------------------ repli texte

const SCREEN: &[&str] = &["écran", "affichage", "interface graphique", "fenêtre", "clic", "souris", "bureau windows",
    "screen", "graphical interface", "mouse", "windows desktop"];
const AUTH: &[&str] = &["autoris", "permission", "confirmation", "accès refusé", "refus", "denied", "droits administrateur",
    "authoriz", "administrator rights"];
const EXTERNAL: &[&str] = &["indisponible", "quota", "serveur", "réseau", "connexion", "en attente d",
    "unavailable", "server", "network", "connection", "waiting for"];

/// Cause, suite et responsable d'un blocage, d'après la première ligne puis tout le texte.
fn cause(first: &str, all: &str, body: &str, lang: Language) -> (String, String, Requires) {
    let pair = |fr: (&str, &str), en: (&str, &str)| {
        let (a, b) = if lang == Language::Fr { fr } else { en };
        (a.to_string(), b.to_string())
    };
    for text in [first, all] {
        if has_any(text, SCREEN) {
            let (b, n) = pair(
                ("Le sous-agent n'a pas accès à l'écran.", "Je peux prendre le relais à l'écran si vous le demandez."),
                ("The sub-agent has no access to the screen.", "I can take over on screen if you ask."),
            );
            return (b, n, Requires::MainAgent);
        }
        if has_any(text, AUTH) {
            let (b, n) = pair(
                ("Une opération n’est pas autorisée.", "Vérifiez les droits ou modifiez la tâche avant de reprendre."),
                ("An operation is not allowed.", "Check permissions or change the task before resuming."),
            );
            return (b, n, Requires::User);
        }
        if has_any(text, EXTERNAL) {
            let (b, n) = pair(
                ("Un service extérieur ne répond pas.", "Il faudra réessayer plus tard."),
                ("An outside service does not respond.", "It will be necessary to try again later."),
            );
            return (b, n, Requires::External);
        }
    }
    let blocker = safe_line(body, FIELD);
    let blocker = if blocker.is_empty() { t(lang, "La cause du blocage n'est pas précisée.", "The cause of the blocker is not given.").into() } else { blocker };
    (blocker, t(lang, "Dites-moi comment poursuivre.", "Tell me how to continue.").into(), Requires::User)
}

fn failure(low: &str, lang: Language) -> String {
    let text = if has_any(low, &["aucun compte rendu", "no report", "aucun bilan", "did not send a report"]) {
        ("Le sous-agent n’a pas produit de compte rendu.", "The subagent did not produce a report.")
    } else if (low.contains("limite de") && low.contains("étapes")) || low.contains("step limit") {
        ("Le travail a dépassé la limite d'étapes sans conclusion.", "The work went past the step limit without a conclusion.")
    } else if has_any(low, &["timeout", "timed out", "délai", "expiré"]) {
        ("Le délai a expiré avant la fin du travail.", "The time limit expired before the work was finished.")
    } else if has_any(low, &["401", "403", "authentication"]) {
        ("Le fournisseur du modèle a refusé la connexion. Vérifiez le compte configuré.", "The model provider rejected the connection. Check the configured account.")
    } else if has_any(low, &["429", "quota", "rate limit"]) {
        ("Le fournisseur a atteint une limite de requêtes ou de quota.", "The provider reached a request or quota limit.")
    } else if has_any(low, &["répétitions malgré", "repetitions despite"]) {
        ("Le sous-agent a répété une étape sans progresser malgré une correction.", "The subagent repeated a step without progress after a correction.")
    } else if has_any(low, &["http", "réseau", "connexion", "connection", "network", "500", "503"]) {
        ("Le service du modèle n'a pas répondu correctement.", "The model service did not respond correctly.")
    } else {
        ("Une erreur technique a interrompu le travail.", "A technical error stopped the work.")
    };
    t(lang, text.0, text.1).to_string()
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
        if ["à faire", "reste", "prochaine", "pour ", "à l'écran", "to do", "remaining", "next", "on screen"].iter().any(|p| low.starts_with(*p)) { continue; }
        if has_any(&low, &["téléchargé", "extrait", "vérifié", "installé", "configuré", "identifié", "créé", "modifié",
            "copié", "compilé", "préparé", "sauvegardé", "corrigé", "analysé", "aucun test", "pas encore lancé",
            "downloaded", "extracted", "verified", "installed", "configured", "identified", "created", "modified", "copied",
            "compiled", "prepared", "saved", "fixed", "analyzed", "no test", "not yet started"]) {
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

fn default_next(requires: Requires, lang: Language) -> &'static str {
    match requires {
        Requires::None => "",
        Requires::MainAgent => t(lang, "Je peux prendre le relais si vous le demandez.", "I can take over if you ask."),
        Requires::User => t(lang, "Votre décision est nécessaire pour continuer.", "Your decision is needed to continue."),
        Requires::External => t(lang, "Il faut attendre une action extérieure.", "We must wait for an outside action."),
    }
}

/// Comme `tr`, mais avec une langue explicite : testable sans changer la langue globale.
fn t(lang: Language, fr: &'static str, en: &'static str) -> &'static str {
    match lang {
        Language::Fr => fr,
        Language::En => en,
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
    fn a_real_blocker_survives_an_obsolete_heading() {
        for (lang, title) in [(Language::Fr, "Résultat non vérifié."), (Language::En, "Result not verified.")] {
            let b = Brief { headline:title.into(), blocker:"PowerShell: code 5.".into(),
                next_action:"Read the log. Check access.".into(), requires:Requires::User, ..Brief::default() };
            let spoken = b.spoken_in(lang);
            assert!(!spoken.contains(title));
            assert!(spoken.contains("PowerShell") && spoken.contains("Check access"));
        }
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
        assert!(report.contains("Statut final illisible") && report.contains("détail"));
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

    #[test]
    fn conclusions_follow_the_given_language() {
        for lang in [Language::Fr, Language::En] {
            let fr = lang == Language::Fr;
            assert!(instructions(lang).contains("\"status\":\"done|blocked|failed\""));
            assert_eq!(instructions(lang).contains("en français"), fr);
            // Blocage à l'écran : la cause et la suite suivent la langue, le rapport reste intact.
            let (state, report, brief) = decode_in(Ok(OLD_BLOCKED.into()), "t", lang);
            assert_eq!((state, report.as_str()), (State::Blocked, OLD_BLOCKED));
            assert_eq!(brief.requires, Requires::MainAgent);
            let expected = if fr { "Le sous-agent n'a pas accès à l'écran." } else { "The sub-agent has no access to the screen." };
            assert_eq!(brief.blocker, expected);
            // Échec technique et résumé d'une mission terminée.
            let (_, report, brief) = decode_in(Err(anyhow::anyhow!("timeout")), "Copier", lang);
            assert_eq!(report.starts_with("échec"), fr);
            let voice = brief.spoken_in(lang);
            assert_eq!(voice.contains("a échoué"), fr, "{voice}");
            assert_eq!(voice.contains("failed") && voice.contains("time limit"), !fr, "{voice}");
            let voice = decode_in(Ok("Tests exécutés.".into()), "Lancer", lang).2.spoken_in(lang);
            let expected = if fr { "La mission « Lancer » est terminée. Tests exécutés." } else { "The mission \"Lancer\" is finished. Tests exécutés." };
            assert_eq!(voice, expected, "le texte libre n'est jamais traduit");
            // Statut illisible : jamais un succès, dans les deux langues.
            let (state, report, brief) = decode_in(Ok("{\"headline\":\"Ok.\"}".into()), "t", lang);
            assert_eq!(state, State::Failed);
            assert_eq!(report.contains("Statut final illisible"), fr);
            assert_eq!(brief.headline.contains("report"), !fr);
        }
        // Mots-clés anglais reconnus même quand la langue active est le français.
        let (state, _, brief) = decode_in(Ok("BLOCKED: access denied for the folder.".into()), "t", Language::Fr);
        assert_eq!((state, brief.requires), (State::Blocked, Requires::User));
        let next = Brief { headline: "Stopped.".into(), next_action: "Open the app.".into(), requires: Requires::MainAgent, ..Brief::default() };
        assert_eq!(next.spoken_in(Language::En), "Stopped. I can take over on request: open the app.");
    }
}
