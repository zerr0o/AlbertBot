//! Journal détaillé des échanges vocaux, séparé du contexte du modèle.
//!
//! Un fichier JSON par tour dans `logs/turns` (`000042.json`) et un fichier
//! binaire par capture (`000042-1.jpg`). Les captures ne restent jamais dans le
//! JSON : le modèle ne les revoit que s'il en demande une avec `journal_read`.
//! Seuls les 50 derniers tours sont gardés ; les plus anciens sont supprimés à
//! chaque enregistrement, y compris après un redémarrage.
//!
//! Rien n'est écrit ni relu sans `keep_history` ; aucune capture sans
//! `keep_images`. Changer la politique n'efface rien : seul `clear` supprime.

use anyhow::{Context, Result, bail};
use base64::Engine;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::i18n::tr;
use crate::tools::Output;

/// Tours gardés sur disque.
pub const KEEP: usize = 50;
/// Taille maximale d'un texte enregistré (caractères), au-delà il est coupé.
const MAX_TEXT: usize = 200_000;
/// Captures gardées par tour.
const MAX_IMAGES: usize = 64;
const INDEX_DEFAULT: usize = 20;
const PAGE_DEFAULT: usize = 6_000;
const PAGE_MAX: usize = 20_000;
const MASK: &str = "[secret masqué]";

static LOCK: Mutex<()> = Mutex::new(());
/// Change à chaque changement de politique ou effacement : un tour commencé
/// avant n'écrit plus rien.
static GENERATION: AtomicU64 = AtomicU64::new(0);

fn dir() -> PathBuf {
    crate::config::root().join("logs").join("turns")
}

/// Génération à lire au début du tour puis à passer à `record`.
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Politique changée : les enregistrements encore en attente sont abandonnés.
pub(crate) fn invalidate() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// Efface les tours et captures du journal, rien d'autre. Aucun tour commencé
/// avant ne peut écrire ensuite.
pub(crate) fn clear() -> Result<()> {
    clear_in(&dir(), &GENERATION)
}

/// Enregistre un échange vocal complet (messages OpenAI sans le système).
/// N'échoue jamais : une erreur d'écriture est seulement signalée sur stderr.
pub fn record(turn: &[Value], generation: u64, keep_images: bool) {
    let cfg = crate::config::get();
    let agent = &cfg.agent;
    if !agent.keep_history {
        return;
    }
    if let Err(e) = record_in(&dir(), turn, keep_images && agent.keep_images, (&GENERATION, generation)) {
        eprintln!("{}", crate::tr_fmt!("journal : tour non enregistré : {e:#}", "journal: turn not saved: {e:#}"));
    }
}

/// Schéma de l'outil `journal_read`.
pub fn schema() -> Value {
    crate::tools::schema(
        "journal_read",
        tr("Lit le journal détaillé des 50 derniers échanges vocaux (hors contexte actuel) : messages exacts de l'utilisateur et de l'assistant, appels d'outils avec arguments et résultats, captures d'écran si elles sont conservées. \
Sans turn : index compact, du plus récent au plus ancien (offset = tours sautés, limit = nombre de tours, contains = ne garde que les tours qui contiennent ce texte). \
Avec turn (numéro de l'index ; -1 = dernier tour, -2 = l'avant-dernier) : texte du tour, paginé par offset et limit en caractères. \
Avec turn et image (numéro de capture du tour) : renvoie cette capture.",
        "Reads the detailed log of the last 50 voice exchanges (outside the current context): exact user and assistant messages, tool calls with arguments and results, screenshots if they are kept. \
Without turn: compact index, newest first (offset = turns skipped, limit = number of turns, contains = keep only turns that contain this text). \
With turn (index number; -1 = last turn, -2 = the one before): turn text, paginated by offset and limit in characters. \
With turn and image (screenshot number in the turn): returns that screenshot."),
        json!({ "type": "object", "properties": {
            "turn": { "type": "integer" },
            "image": { "type": "integer", "minimum": 1 },
            "offset": { "type": "integer", "minimum": 0 },
            "limit": { "type": "integer", "minimum": 1 },
            "contains": { "type": "string" }
        } }),
    )
}

/// Exécute `journal_read`, refusé sans `keep_history`. Les captures ne sont
/// rendues qu'avec `keep_images` et le pilotage de l'écran.
pub fn read(args: &Value) -> Result<Output> {
    let cfg = crate::config::get();
    let agent = &cfg.agent;
    if !agent.keep_history {
        bail!(tr("Journal indisponible : l'historique n'est pas conservé.", "Journal unavailable: history is not kept."));
    }
    read_in(&dir(), args, agent.keep_images && agent.computer_use)
}

// ------------------------------------------------------------- enregistrement

fn file_id(name: &str) -> Option<u64> {
    let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 6 { return None; }
    let rest = &name[digits.len()..];
    let image = rest.strip_prefix('-').and_then(|n| n.strip_suffix(".jpg").or_else(|| n.strip_suffix(".img")))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if rest != ".json" && !image {
        return None;
    }
    let id = digits.parse::<u64>().ok()?;
    (format!("{id:06}") == digits).then_some(id)
}

fn turn_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:06}.json"))
}

fn image_path(dir: &Path, id: u64, n: u64, mime: &str) -> PathBuf {
    let ext = if mime == "image/jpeg" { "jpg" } else { "img" };
    dir.join(format!("{id:06}-{n}.{ext}"))
}

/// Numéros des tours complets (fichier JSON présent), croissants, et plus
/// grand numéro vu, captures orphelines comprises.
fn scan(dir: &Path) -> (Vec<u64>, u64) {
    let mut turns = Vec::new();
    let mut max = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = file_id(&name) {
                max = max.max(id);
                if name.ends_with(".json") {
                    turns.push(id);
                }
            }
        }
    }
    turns.sort_unstable();
    (turns, max)
}

/// Fichier du journal : tour, capture, ou reste d'une sauvegarde atomique de
/// l'un d'eux. Rien d'autre n'est jamais effacé.
fn is_journal_file(name: &str) -> bool {
    file_id(name).is_some()
        || name.split_once(".tmp-").is_some_and(|(stem, _)| {
            (file_id(&format!("{stem}.json")).is_some() || file_id(&format!("{stem}.jpg")).is_some())
                && crate::storage::is_temp_file(name, stem)
        })
}

pub(crate) fn clear_in(dir: &Path, generation: &AtomicU64) -> Result<()> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    generation.fetch_add(1, Ordering::SeqCst);
    crate::storage::remove_matching(dir, is_journal_file)
        .with_context(|| crate::tr_fmt!("effacement de {}", "clearing {}", dir.display()))
}

/// Supprime les tours au-delà des `KEEP` plus récents, et leurs captures.
fn purge(dir: &Path) {
    let (turns, _) = scan(dir);
    if turns.len() <= KEEP {
        return;
    }
    let cutoff = turns[turns.len() - KEEP];
    let _ = crate::storage::remove_matching(dir, |name| file_id(name).is_some_and(|id| id < cutoff));
}

struct Image {
    mime: String,
    data: Vec<u8>,
}

fn data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let rest = url.strip_prefix("data:")?;
    let (head, b64) = rest.split_once(',')?;
    let mime = head.strip_suffix(";base64")?;
    let data = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    Some((mime.to_ascii_lowercase(), data))
}

fn dimensions(img: &Image) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(&img.data)).with_guessed_format().ok()?.into_dimensions().ok()
}

/// Retire d'un texte toute image `data:image/…` encodée.
fn drop_data_images(text: String) -> String {
    // Les pièces jointes autorisées ont leurs propres fichiers. Ne garder
    // aucune URI d'image dans des textes de conversation, d'outil ou de mission.
    let mut out = String::new();
    let mut rest = text.as_str();
    const PREFIX: &[u8] = b"data:image/";
    while let Some(at) = rest.as_bytes().windows(PREFIX.len()).position(|s| s.eq_ignore_ascii_case(PREFIX)) {
        out.push_str(&rest[..at]);
        out.push_str(tr("[image non gardée]", "[image not kept]"));
        let tail = &rest[at..];
        let end = tail.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | ')')).unwrap_or(tail.len());
        rest = &tail[end..];
    }
    if out.is_empty() { text } else { out + rest }
}

/// Remplace les images `data:` par une référence `{type: "image", n}` et
/// masque les secrets du reste. Sans `keep_images`, aucune image n'est gardée.
fn strip(msg: &Value, images: &mut Vec<Image>, keep_images: bool) -> Value {
    let mut msg = msg.clone();
    if let Some(parts) = msg.get_mut("content").and_then(Value::as_array_mut) {
        for part in parts.iter_mut() {
            if part["type"] != "image_url" {
                continue;
            }
            let url = part.pointer("/image_url/url").and_then(Value::as_str).unwrap_or("").to_string();
            *part = match data_url(&url) {
                _ if !keep_images => json!({ "type": "image", "n": 0, "note": tr("captures non conservées", "screenshots not kept") }),
                Some((mime, data)) if images.len() < MAX_IMAGES => {
                    images.push(Image { mime, data });
                    json!({ "type": "image", "n": images.len() })
                }
                Some(_) => json!({ "type": "image", "n": 0, "note": tr("capture non gardée (trop de captures dans ce tour)", "screenshot not kept (too many in this turn)") }),
                None if url.starts_with("data:") => json!({ "type": "image", "n": 0, "note": tr("image illisible", "unreadable image") }),
                None => json!({ "type": "image", "n": 0, "url": redact(&url) }),
            };
        }
    }
    redact_value(&msg)
}

/// Enregistre le tour dans `dir` et renvoie son numéro, ou `None` si la
/// génération a changé depuis le début du tour (politique changée, effacement).
pub(crate) fn record_in(dir: &Path, turn: &[Value], keep_images: bool, (current, generation): (&AtomicU64, u64)) -> Result<Option<u64>> {
    let messages: Vec<&Value> = turn.iter().filter(|m| m["role"] != "system").collect();
    if messages.is_empty() {
        bail!(tr("tour vide", "empty turn"));
    }
    let mut images = Vec::new();
    let messages: Vec<Value> = messages.iter().map(|m| strip(m, &mut images, keep_images)).collect();

    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if current.load(Ordering::SeqCst) != generation {
        return Ok(None);
    }
    std::fs::create_dir_all(dir).with_context(|| crate::tr_fmt!("création de {}", "creating {}", dir.display()))?;
    let id = scan(dir).1.checked_add(1).context(tr("numéro de tour trop grand", "turn number too large"))?;
    let mut meta = Vec::new();
    for (i, img) in images.iter().enumerate() {
        let n = i as u64 + 1;
        crate::storage::save_bytes(&image_path(dir, id, n, &img.mime), &img.data)?;
        let (w, h) = dimensions(img).unwrap_or((0, 0));
        meta.push(json!({ "n": n, "mime": img.mime, "bytes": img.data.len(), "width": w, "height": h }));
    }
    let doc = json!({
        "version": 1,
        "id": id,
        "time": chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "messages": messages,
        "images": meta,
    });
    crate::storage::save(&turn_path(dir, id), &doc)?;
    purge(dir);
    Ok(Some(id))
}

// ------------------------------------------------------------------- secrets

const PREFIXES: &[&str] = &[
    "sk-", "sk_live_", "sk_test_", "rk_live_", "rk_test_", "pk_live_", "whsec_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_",
    "github_pat_", "glpat-", "xoxb-", "xoxp-", "xoxa-", "xoxs-", "AKIA", "AIza", "hf_", "sbp_", "sb_secret_", "ya29.",
];
const KEY_ENDINGS: &[&str] = &[
    "password", "passwd", "pwd", "passe", "secret", "token", "api_key", "apikey", "api-key", "access_key", "private_key",
    "authorization", "auth", "credential", "credentials", "cookie",
];

fn is_tok(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/')
}

fn is_key(word: &str) -> bool {
    let w = word.trim_end_matches('.').to_ascii_lowercase();
    KEY_ENDINGS.iter().any(|k| w.ends_with(k) && (w.len() == k.len() || !w.as_bytes()[w.len() - k.len() - 1].is_ascii_alphanumeric()))
}

fn looks_secret(word: &str) -> bool {
    let w = word.trim_end_matches('.');
    if w.len() >= 20 && PREFIXES.iter().any(|p| w.starts_with(p)) {
        return true;
    }
    // Jeton JWT : trois segments base64url dont le premier commence par `eyJ`.
    w.len() >= 30 && w.starts_with("eyJ") && w.matches('.').count() == 2
}

/// Valeur d'un couple `clé: valeur` ou `clé = valeur` qui commence à `j`.
fn value_after(b: &[u8], mut j: usize) -> Option<(usize, usize)> {
    while j < b.len() && matches!(b[j], b'"' | b'\'' | b' ' | b'\t') {
        j += 1;
    }
    if j >= b.len() || !matches!(b[j], b':' | b'=') {
        return None;
    }
    j += 1;
    while j < b.len() && matches!(b[j], b' ' | b'\t') {
        j += 1;
    }
    let quote = (j < b.len() && matches!(b[j], b'"' | b'\'')).then(|| b[j]);
    if quote.is_some() {
        j += 1;
    }
    let start = j;
    while j < b.len() && j - start < 2_000 {
        let c = b[j];
        let end = match quote {
            Some(q) => c == q || c == b'\n',
            None => c.is_ascii_whitespace() || matches!(c, b',' | b';' | b'&' | b'}' | b']' | b')' | b'"' | b'\''),
        };
        if end {
            break;
        }
        j += 1;
    }
    let v = std::str::from_utf8(&b[start..j]).ok()?;
    let lower = v.to_ascii_lowercase();
    let skip = v.is_empty()
        || v.starts_with(['{', '[', '\\'])
        || matches!(lower.as_str(), "null" | "true" | "false" | "none" | "bearer" | "basic")
        || v == MASK;
    (!skip).then_some((start, j))
}

/// Masque les secrets évidents d'un texte : clés d'API connues, jetons JWT,
/// `Bearer …`, valeurs de clés `password`, `token`, `api_key`…, blocs PEM.
pub(crate) fn redact(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let (mut i, mut last) = (0, 0);
    let mut after_bearer = false;
    let cut = |out: &mut String, last: &mut usize, s: usize, e: usize| {
        out.push_str(&text[*last..s]);
        out.push_str(MASK);
        *last = e;
    };
    while i < b.len() {
        if b[i..].starts_with(b"-----BEGIN") && text[i..].lines().next().is_some_and(|l| l.contains("PRIVATE KEY")) {
            let end = text[i..].find("-----END").and_then(|e| text[i + e + 8..].find("-----").map(|f| i + e + 8 + f + 5)).unwrap_or(b.len());
            cut(&mut out, &mut last, i, end);
            i = end;
            continue;
        }
        if !is_tok(b[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && is_tok(b[i]) {
            i += 1;
        }
        let word = &text[start..i];
        if (after_bearer && word.len() >= 8) || looks_secret(word) {
            cut(&mut out, &mut last, start, start + word.trim_end_matches('.').len());
            after_bearer = false;
            continue;
        }
        after_bearer = word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic");
        if is_key(word) {
            if let Some((s, e)) = value_after(b, i) {
                cut(&mut out, &mut last, s, e);
                i = e;
            }
        }
    }
    out.push_str(&text[last..]);
    drop_data_images(out)
}

fn clip(text: String) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((at, _)) => crate::tr_fmt!("{}… [coupé : {} caractères au total]", "{}… [cut: {} characters in total]", &text[..at], text.chars().count()),
        None => text,
    }
}

/// `redact` appliqué à chaque texte d'une valeur JSON ; les valeurs des clés
/// sensibles (`token`, `password`…) sont masquées entièrement.
pub(crate) fn redact_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(clip(redact(s))),
        Value::Array(a) => Value::Array(a.iter().map(redact_value).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| {
                    let v = match v {
                        // Ni la commande ni son dossier dans les archives de tours et missions.
                        _ if k == "arguments" && o.get("name").and_then(Value::as_str) == Some("process_start") => json!("{}"),
                        Value::String(s) if is_key(k) && !s.is_empty() => Value::String(MASK.into()),
                        _ => redact_value(v),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        _ => v.clone(),
    }
}

// --------------------------------------------------------------------- lecture

fn load(dir: &Path, id: u64) -> Result<Value> {
    let text = std::fs::read_to_string(turn_path(dir, id)).with_context(|| crate::tr_fmt!("tour {id} introuvable", "turn {id} not found"))?;
    Ok(serde_json::from_str(&text)?)
}

fn content_text(content: &Value, images: &[Value]) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|p| match p["type"].as_str() {
                Some("text") => p["text"].as_str().unwrap_or("").to_string(),
                Some("image") => {
                    let n = p["n"].as_u64().unwrap_or(0);
                    match images.iter().find(|m| m["n"] == n) {
                        Some(m) => crate::tr_fmt!("[capture #{n} : {}]", "[screenshot #{n}: {}]", image_line(m)),
                        None => crate::tr_fmt!("[image non gardée {}]", "[image not kept {}]", p["note"].as_str().or(p["url"].as_str()).unwrap_or("")),
                    }
                }
                _ => p.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn image_line(m: &Value) -> String {
    crate::tr_fmt!(
        "{}×{}, {} Ko, {}",
        "{}×{}, {} KB, {}",
        m["width"].as_u64().unwrap_or(0),
        m["height"].as_u64().unwrap_or(0),
        m["bytes"].as_u64().unwrap_or(0).div_ceil(1024),
        m["mime"].as_str().unwrap_or("?")
    )
}

/// Texte structuré d'un tour : rôles, appels d'outils et résultats, captures.
fn render(doc: &Value) -> String {
    let id = doc["id"].as_u64().unwrap_or(0);
    let images = doc["images"].as_array().cloned().unwrap_or_default();
    let messages = doc["messages"].as_array().cloned().unwrap_or_default();
    let mut names = std::collections::HashMap::new();
    let mut calls = 0;
    for m in &messages {
        for c in m["tool_calls"].as_array().into_iter().flatten() {
            calls += 1;
            names.insert(c["id"].as_str().unwrap_or("").to_string(), c["function"]["name"].as_str().unwrap_or("?").to_string());
        }
    }
    let mut out = crate::tr_fmt!(
        "Tour {id} — {} — {} messages, {calls} appels d'outils, {} captures\n",
        "Turn {id} — {} — {} messages, {calls} tool calls, {} screenshots\n",
        doc["time"].as_str().unwrap_or("?"),
        messages.len(),
        images.len()
    );
    for m in &images {
        out += &crate::tr_fmt!(
            "capture #{} : {} — journal_read {{\"turn\":{id},\"image\":{}}}\n",
            "screenshot #{}: {} — journal_read {{\"turn\":{id},\"image\":{}}}\n",
            m["n"], image_line(m), m["n"]
        );
    }
    for (i, m) in messages.iter().enumerate() {
        let n = i + 1;
        let text = content_text(&m["content"], &images);
        match m["role"].as_str().unwrap_or("?") {
            "user" => out += &crate::tr_fmt!("\n[{n}] utilisateur :\n{text}\n", "\n[{n}] user:\n{text}\n"),
            "assistant" => {
                out += &crate::tr_fmt!("\n[{n}] assistant :\n", "\n[{n}] assistant:\n");
                if !text.is_empty() {
                    out += &format!("{text}\n");
                }
                for c in m["tool_calls"].as_array().into_iter().flatten() {
                    let args = &c["function"]["arguments"];
                    let args = args.as_str().map(str::to_string).unwrap_or_else(|| args.to_string());
                    out += &crate::tr_fmt!("→ appel {} ({}) : {args}\n", "→ call {} ({}): {args}\n", c["function"]["name"].as_str().unwrap_or("?"), c["id"].as_str().unwrap_or(""));
                }
            }
            "tool" => {
                let call = m["tool_call_id"].as_str().unwrap_or("");
                let name = names.get(call).map(String::as_str).or(m["name"].as_str()).unwrap_or("?");
                out += &crate::tr_fmt!("\n[{n}] résultat {name} ({call}) :\n{text}\n", "\n[{n}] result {name} ({call}):\n{text}\n");
            }
            role => out += &crate::tr_fmt!("\n[{n}] {role} :\n{text}\n", "\n[{n}] {role}:\n{text}\n"),
        }
    }
    out
}

fn first_request(doc: &Value) -> String {
    let images = doc["images"].as_array().cloned().unwrap_or_default();
    let text = doc["messages"]
        .as_array()
        .and_then(|ms| ms.iter().find(|m| m["role"] == "user"))
        .map(|m| content_text(&m["content"], &images))
        .unwrap_or_default();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match text.char_indices().nth(120) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

fn usize_arg(args: &Value, key: &str) -> Option<usize> {
    args[key].as_u64().map(|v| v as usize)
}

fn index(dir: &Path, turns: &[u64], args: &Value) -> Result<Output> {
    let offset = usize_arg(args, "offset").unwrap_or(0);
    let limit = usize_arg(args, "limit").unwrap_or(INDEX_DEFAULT).clamp(1, KEEP);
    let needle = args["contains"].as_str().filter(|s| !s.is_empty()).map(str::to_lowercase);
    let mut matching = Vec::new();
    for &id in turns.iter().rev() {
        let Ok(doc) = load(dir, id) else { continue };
        if needle.as_ref().is_none_or(|n| render(&doc).to_lowercase().contains(n)) {
            matching.push(doc);
        }
    }
    let mut out = crate::tr_fmt!(
        "Journal : {} tours gardés{}, {} affichés à partir du {}e plus récent.\n",
        "Journal: {} turns kept{}, {} shown from the newest #{}.\n",
        turns.len(),
        needle.as_ref().map(|n| crate::tr_fmt!(", {} contiennent « {n} »", ", {} contain \"{n}\"", matching.len())).unwrap_or_default(),
        matching.len().saturating_sub(offset).min(limit),
        offset + 1
    );
    for doc in matching.iter().skip(offset).take(limit) {
        let ms = doc["messages"].as_array().map(Vec::len).unwrap_or(0);
        let calls: usize = doc["messages"].as_array().into_iter().flatten().filter_map(|m| m["tool_calls"].as_array()).map(Vec::len).sum();
        let imgs = doc["images"].as_array().map(Vec::len).unwrap_or(0);
        out += &crate::tr_fmt!(
            "#{} {} · {ms} messages, {calls} appels, {imgs} captures · « {} »\n",
            "#{} {} · {ms} messages, {calls} calls, {imgs} screenshots · \"{}\"\n",
            doc["id"],
            doc["time"].as_str().unwrap_or("?"),
            first_request(doc)
        );
    }
    if matching.len() > offset.saturating_add(limit) {
        out += &crate::tr_fmt!("plus anciens : offset={}\n", "older: offset={}\n", offset + limit);
    }
    Ok(Output::Text(out))
}

pub(crate) fn read_in(dir: &Path, args: &Value, images_allowed: bool) -> Result<Output> {
    let (turns, _) = scan(dir);
    let Some(turn) = args["turn"].as_i64() else {
        if !args["image"].is_null() {
            bail!(tr("image demande aussi turn", "image also requires turn"));
        }
        return index(dir, &turns, args);
    };
    let id = if turn < 0 {
        *turns.iter().rev().nth((turn.unsigned_abs() - 1) as usize).context(tr("ce tour n'est plus dans le journal", "this turn is no longer in the journal"))?
    } else {
        turn as u64
    };
    if !turns.contains(&id) {
        bail!(crate::tr_fmt!("tour {id} absent du journal (tours gardés : {})", "turn {id} not in the journal (turns kept: {})", range(&turns)));
    }
    let doc = load(dir, id)?;
    if let Some(n) = args["image"].as_u64() {
        if !images_allowed {
            return Ok(Output::Text(tr(
                "Captures indisponibles : conservation des captures ou pilotage de l'écran désactivé.",
                "Screenshots unavailable: screenshot keeping or screen control is disabled.",
            ).into()));
        }
        let meta = doc["images"].as_array().and_then(|a| a.iter().find(|m| m["n"] == n)).with_context(|| crate::tr_fmt!("le tour {id} n'a pas de capture #{n}", "turn {id} has no screenshot #{n}"))?;
        let mime = meta["mime"].as_str().unwrap_or("");
        if mime != "image/jpeg" {
            bail!(crate::tr_fmt!("capture #{n} au format {mime} : seules les captures JPEG peuvent être rendues", "screenshot #{n} is {mime}: only JPEG screenshots can be returned"));
        }
        let data = std::fs::read(image_path(dir, id, n, mime)).with_context(|| crate::tr_fmt!("fichier de la capture #{n} du tour {id} absent", "file of screenshot #{n} of turn {id} missing"))?;
        let text = crate::tr_fmt!("capture #{n} du tour {id} : {}", "screenshot #{n} of turn {id}: {}", image_line(meta));
        return Ok(Output::Image(text, base64::engine::general_purpose::STANDARD.encode(data)));
    }
    let text = render(&doc);
    let total = text.chars().count();
    let offset = usize_arg(args, "offset").unwrap_or(0).min(total);
    let limit = usize_arg(args, "limit").unwrap_or(PAGE_DEFAULT).clamp(1, PAGE_MAX);
    let page: String = text.chars().skip(offset).take(limit).collect();
    let end = offset + page.chars().count();
    let mut out = page;
    if end < total {
        out += &crate::tr_fmt!("\n[caractères {offset}–{end} sur {total} ; suite : offset={end}]", "\n[characters {offset}–{end} of {total}; next: offset={end}]");
    } else if offset > 0 {
        out += &crate::tr_fmt!("\n[fin du tour : caractères {offset}–{end} sur {total}]", "\n[end of turn: characters {offset}–{end} of {total}]");
    }
    Ok(Output::Text(out))
}

fn range(turns: &[u64]) -> String {
    match (turns.first(), turns.last()) {
        (Some(a), Some(b)) => crate::tr_fmt!("{a} à {b}", "{a} to {b}"),
        _ => tr("aucun", "none").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("albertbot-journal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Génération locale au test : la génération partagée n'est jamais touchée.
    fn rec(d: &Path, turn: &[Value]) -> u64 {
        record_in(d, turn, true, (&AtomicU64::new(0), 0)).unwrap().unwrap()
    }

    fn text(o: Output) -> String {
        match o {
            Output::Text(t) => t,
            Output::Image(t, _) => panic!("image inattendue : {t}"),
        }
    }

    fn jpeg() -> String {
        let img = image::RgbImage::from_pixel(4, 3, image::Rgb([200, 10, 10]));
        let mut buf = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut buf).encode_image(&img).unwrap();
        base64::engine::general_purpose::STANDARD.encode(buf)
    }

    fn sample(i: usize, b64: &str) -> Vec<Value> {
        vec![
            json!({ "role": "system", "content": "prompt système" }),
            json!({ "role": "user", "content": format!("demande {i}") }),
            json!({ "role": "assistant", "content": "", "tool_calls": [
                { "id": "c1", "type": "function", "function": { "name": "computer_screenshot", "arguments": "{}" } }
            ] }),
            json!({ "role": "tool", "tool_call_id": "c1", "content": "capture prise" }),
            crate::llm::image_message(b64),
            json!({ "role": "assistant", "content": format!("réponse {i}") }),
        ]
    }

    #[test]
    fn keeps_the_last_50_turns_across_restarts() {
        let d = temp("rotation");
        let b64 = jpeg();
        for i in 1..=55 {
            assert_eq!(rec(&d, &sample(i, &b64)), i as u64);
        }
        let (turns, _) = scan(&d);
        assert_eq!(turns, (6..=55).collect::<Vec<_>>());
        assert!(!d.join("000005-1.jpg").exists() && d.join("000006-1.jpg").exists());
        // Redémarrage : la numérotation repart du disque.
        assert_eq!(rec(&d, &sample(56, &b64)), 56);
        assert_eq!(scan(&d).0.len(), KEEP);
        // Un fichier étranger n'est ni lu ni supprimé.
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        rec(&d, &sample(57, &b64));
        assert!(d.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn captures_stay_out_of_the_text_and_come_back_on_demand() {
        let d = temp("image");
        let b64 = jpeg();
        let id = rec(&d, &sample(1, &b64));
        let stored = std::fs::read_to_string(turn_path(&d, id)).unwrap();
        assert!(!stored.contains(&b64) && !stored.contains("prompt système"));
        let full = text(read_in(&d, &json!({ "turn": id }), true).unwrap());
        assert!(full.contains("[1] utilisateur :\ndemande 1"));
        assert!(full.contains("→ appel computer_screenshot (c1) : {}"));
        assert!(full.contains("résultat computer_screenshot (c1) :\ncapture prise"));
        assert!(full.contains("capture #1 : 4×3"), "{full}");
        assert!(!full.contains(&b64));
        match read_in(&d, &json!({ "turn": -1, "image": 1 }), true).unwrap() {
            Output::Image(t, data) => {
                assert_eq!(data, b64);
                assert!(t.contains("tour 1"));
            }
            Output::Text(t) => panic!("{t}"),
        }
        assert!(text(read_in(&d, &json!({ "turn": id, "image": 1 }), false).unwrap()).contains("désactivé"));
        assert!(read_in(&d, &json!({ "turn": id, "image": 2 }), true).is_err());
        assert!(read_in(&d, &json!({ "turn": 99 }), true).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn index_and_text_are_paginated() {
        let d = temp("pages");
        let b64 = jpeg();
        for i in 1..=30 {
            rec(&d, &sample(i, &b64));
        }
        let long: String = (0..3000).map(|i| format!("ligne {i} é\n")).collect();
        let id = rec(&d, &[json!({ "role": "user", "content": "long" }), json!({ "role": "assistant", "content": long })]);

        let idx = text(read_in(&d, &json!({}), true).unwrap());
        assert!(idx.contains("31 tours gardés") && idx.contains("#31 ") && idx.contains("plus anciens : offset=20"));
        assert!(!idx.contains("#11 "));
        let older = text(read_in(&d, &json!({ "offset": 20, "limit": 50 }), true).unwrap());
        assert!(older.contains("#11 ") && older.contains("#1 ") && !older.contains("plus anciens"));
        let found = text(read_in(&d, &json!({ "contains": "DEMANDE 7" }), true).unwrap());
        assert!(found.contains("1 contiennent") && found.contains("#7 "), "{found}");

        let full = render(&load(&d, id).unwrap());
        let mut rebuilt = String::new();
        let mut offset = 0;
        loop {
            let page = text(read_in(&d, &json!({ "turn": id, "offset": offset, "limit": 5000 }), true).unwrap());
            let (body, footer) = page.rsplit_once("\n[").unwrap_or((&page, ""));
            rebuilt += body;
            match footer.split_once("offset=") {
                Some((_, next)) => offset = next.trim_end_matches(']').parse().unwrap(),
                None => break,
            }
        }
        assert_eq!(rebuilt, full);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn masks_obvious_secrets() {
        let key = "sk-proj-AbCdEfGhIjKlMnOpQrStUvWx";
        assert_eq!(redact(&format!("clé {key}.")), format!("clé {MASK}."));
        assert_eq!(redact("Authorization: Bearer abcdefgh12345678"), format!("Authorization: Bearer {MASK}"));
        assert_eq!(redact(r#"{"api_key":"xyz123","max_tokens":100}"#), format!(r#"{{"api_key":"{MASK}","max_tokens":100}}"#));
        assert_eq!(redact("password = hunter2 ensuite"), format!("password = {MASK} ensuite"));
        assert_eq!(redact("mot de passe : été2024"), format!("mot de passe : {MASK}"));
        assert_eq!(redact("le token expire demain"), "le token expire demain");
        let pem = "a -----BEGIN RSA PRIVATE KEY-----\nMIIB\n-----END RSA PRIVATE KEY----- b";
        assert_eq!(redact(pem), format!("a {MASK} b"));
        let v = redact_value(&json!({ "token": "abc", "args": format!("export OPENAI_API_KEY={key}") }));
        assert_eq!(v, json!({ "token": MASK, "args": format!("export OPENAI_API_KEY={MASK}") }));

        let d = temp("secrets");
        rec(&d, &[json!({ "role": "user", "content": format!("ma clé est {key}") })]);
        assert!(!std::fs::read_to_string(turn_path(&d, 1)).unwrap().contains(key));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn minimal_images_stale_turns_and_clear() {
        let d = temp("privacy");
        let b64 = jpeg();
        let generation = AtomicU64::new(0);
        let mut turn = sample(1, &b64);
        turn.push(json!({ "role": "tool", "tool_call_id": "c2", "content": format!("vue data:image/jpeg;base64,{b64} fin") }));
        let id = record_in(&d, &turn, false, (&generation, 0)).unwrap().unwrap();
        let stored = std::fs::read_to_string(turn_path(&d, id)).unwrap();
        assert!(!stored.contains(&b64) && !stored.contains("data:image") && stored.contains(" fin"), "{stored}");
        assert!(!d.join("000001-1.jpg").exists());
        assert!(text(read_in(&d, &json!({ "turn": id }), false).unwrap()).contains("0 captures"));

        rec(&d, &sample(2, &b64));
        let foreign = ["notes.txt", "000002.tmp", "12.json", "000002.tmp-x-1", "000002.tmp-+1-3", "000002.tmp-1-02", "config.tmp-1-2"];
        for f in foreign.into_iter().chain(["000002.tmp-1-2", "000002-1.tmp-3-4"]) {
            std::fs::write(d.join(f), "x").unwrap();
        }
        clear_in(&d, &generation).unwrap();
        // Un tour commencé avant l'effacement n'écrit plus rien.
        assert_eq!(record_in(&d, &sample(3, &b64), true, (&generation, 0)).unwrap(), None);
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        let mut want: Vec<String> = foreign.map(String::from).to_vec();
        want.sort();
        assert_eq!(left, want);
        assert_eq!(record_in(&d, &sample(4, &b64), true, (&generation, 1)).unwrap(), Some(1));
        clear_in(&temp("absent"), &generation).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}
