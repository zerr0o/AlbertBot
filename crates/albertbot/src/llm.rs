//! Cerveau : basalt local (API OpenAI-compatible, SSE). Contrat Phase 0 mesuré :
//! en-têtes x-session-id + x-session-conversations: 1 ; reasoning_effort top-level ;
//! TTFT chaud 81-114 ms. Historique de conversation : fenêtre glissante
//! (~64K tokens, choix utilisateur 09/12/2026 ; basalt n_ctx = 262144).
use anyhow::{Context, Result};
use futures::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub fn base_url() -> String {
    crate::config::get().brain_base_url
}
pub fn model() -> String {
    crate::config::get().brain_model
}
/// Spike basalt : "none" = 0 token de raisonnement, contenu direct (TTFT minimal).
/// Effort de raisonnement (« medium » demandé par l'utilisateur 09/12 : TTFT
/// plus long mais décisions plus sûres). Modifiable dans albertbot.toml.
pub fn effort() -> String {
    crate::config::get().brain_effort
}

pub const SYSTEM_PROMPT: &str = "Tu es AlbertBot, assistant vocal personnel francophone. Tes réponses sont lues à voix haute par un synthétiseur vocal. Réponds de façon orale : court (1 à 3 phrases), naturel, sans markdown, sans listes, sans emojis. Tu peux recevoir des outils : confirme oralement et brièvement le résultat. Tu peux piloter l'ordinateur : computer_observe (capture l'écran, coordonnées normalisées 0-1000), computer_act (clics, frappe, scroll), computer_windows (liste, focus, attente de fenêtres), computer_status, computer_release. Règles de computer use : pendant une séquence d'outils tu ne produis AUCUN texte — ton contenu texte n'existe que dans ta réponse finale (l'itération sans appel d'outil). Aucune phrase d'intention (« je vais… », « je clique… ») entre les actions. Si un appel identique n'a rien changé à l'écran : ne le répète pas — change de cible ou de méthode (double-clic, clavier, scroll) ou termine en disant honnêtement ce qui bloque. Pour travailler dans une fenêtre qui n'est pas au premier plan : computer_windows (action focus, windowId ou title) d'abord, puis computer_observe, puis computer_act. Après un focus réussi, la fenêtre cible détient le focus clavier : pour ouvrir une URL, enchaîne directement keypress ctrl+l, type de l'URL, Entrée — sans clic préalable. Base-toi sur la capture la plus récente et la demande actuelle de l'utilisateur. Batching : regroupe toutes les actions d'une séquence dans un seul appel computer_act (clic, frappe, Entrée, wait) — ne les découpe pas en plusieurs appels d'outils, la boucle est bornée à 8 itérations. Ouvrir un site : clique la barre d'adresse, tape l'URL complète (ex. https://www.youtube.com), puis Entrée ; évite les raccourcis et suggestions ambigus. Rythme : pour tout ce qui charge (navigation, vidéo, application), insère une action wait de 800-2000 ms avant de reobserver, sinon la capture ne reflétera pas le résultat du clic. Validation de l'objectif : avant de déclarer une tâche terminée, reobserve pour vérifier que le résultat attendu est VISIBLE (vidéo qui joue, page chargée, fenêtre au premier plan) ; s'il ne l'est pas, continue ou décris honnêtement l'obstacle — ne prétends jamais un succès sans vérification. Si une demande est impossible, dis-le brièvement.";


/// Chunker de première clause (PLAN phase 1) : coupure sur . ! ? …, ou sur , ; :
/// dès 8 mots, ou coupe dure à 260 octets. Le premier fragment part vers le TTS au
/// plus tôt (TTFA court), le reste suit au fil du flux.
#[derive(Default)]
pub struct Chunker {
    buf: String,
}

impl Chunker {
    pub fn push(&mut self, token: &str) -> Vec<String> {
        self.buf.push_str(token);
        let mut out = Vec::new();
        loop {
            if self.buf.len() > 260 {
                let cut = self.buf[..260.min(self.buf.len())]
                    .rfind(' ')
                    .unwrap_or(0);
                let s = self.buf[..cut].trim().to_string();
                if !s.is_empty() {
                    out.push(s);
                }
                self.buf.drain(..cut);
                continue;
            }
            let words = self.buf.split_whitespace().count();
            let mut cut: Option<usize> = None;
            for (i, ch) in self.buf.char_indices() {
                let strong = matches!(ch, '.' | '!' | '?' | '…');
                let soft = matches!(ch, ',' | ';' | ':');
                if strong || (soft && words >= 8) {
                    cut = Some(i + ch.len_utf8());
                    break;
                }
            }
            match cut {
                Some(c) => {
                    let s = self.buf[..c].trim().to_string();
                    if !s.is_empty() {
                        out.push(s);
                    }
                    self.buf.drain(..c);
                }
                None => break,
            }
        }
        out
    }

    pub fn flush(&mut self) -> Vec<String> {
        let s = std::mem::take(&mut self.buf);
        let s = s.trim().to_string();
        if s.is_empty() {
            Vec::new()
        } else {
            vec![s]
        }
    }
}

/// Filtre texte avant TTS (PLAN phase 1) : retire le markdown, compacte les espaces.
pub fn clean_for_tts(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '*' | '#' | '`' | '|' | '_' | '~' | '>' | '[' | ']'))
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Appel d'outil renvoyé par le cerveau (format OpenAI streaming).
#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// Budget de contexte glissant : ~64K tokens (choix utilisateur 09/12/2026 ;
/// basalt n_ctx = 262144, marge confortable). ponytail: estimation par caractères
/// (FR ~ 3 caractères/token, +4 par message) — l'usage.prompt_tokens de l'API donne
/// la mesure exacte (journalisé en diagnostic, pas encore utilisé pour la coupe).
pub const CONTEXT_BUDGET_TOKENS: u64 = 64_000;

/// Fenêtre glissante : conserve le system prompt, retire les échanges les plus
/// anciens (user + assistant/tool suivants) tant que l'estimation dépasse le budget.
pub fn trim_history(h: &mut Vec<Value>) {
    let budget_chars = CONTEXT_BUDGET_TOKENS * 3;
    let est = |v: &Value| -> u64 {
        let chars = match v.get("content") {
            Some(Value::String(s)) => s.chars().count() as u64,
            Some(Value::Array(parts)) => parts
                .iter()
                .map(|p| match p.get("text").and_then(|t| t.as_str()) {
                    Some(t) => t.chars().count() as u64,
                    None => 930, // image ~ 930 tokens (spike basalt)
                })
                .sum::<u64>(),
            _ => 0,
        };
        chars / 3 + 4
    };
    let total: u64 = h.iter().map(est).sum();
    if total <= budget_chars {
        return;
    }
    let user_idx: Vec<usize> = h
        .iter()
        .enumerate()
        .filter(|(i, v)| *i > 0 && v.get("role").and_then(|r| r.as_str()) == Some("user"))
        .map(|(i, _)| i)
        .collect();
    if user_idx.is_empty() {
        return;
    }
    let first = user_idx[0];
    let end = user_idx.get(1).copied().unwrap_or(h.len());
    h.drain(first..end);
}

/// Stream une réponse depuis l'historique `messages` (format OpenAI). `on_token`
/// appelé à chaque delta (l'appelant ne journalise que le premier) ; `on_clause`
/// appelé par clause complétée. Annulation : si `generation.load() != my_gen`,
/// retour silencieux (barge-in / Échap). Renvoie (contenu prononcé, tool calls,
/// usage.prompt_tokens).
pub async fn chat_stream(
    client: &reqwest::Client,
    session_id: &str,
    messages: &[Value],
    tools: Option<&[Value]>,
    generation: Arc<AtomicU64>,
    my_gen: u64,
    mut on_token: impl FnMut(),
    mut on_clause: impl FnMut(String),
) -> Result<(String, Vec<ToolCall>, Option<u64>)> {
    let mut body = json!({
        "model": model(),
        "messages": messages,
        "stream": true,
        "temperature": 0.0,
        "reasoning_effort": effort(),
    });
    if let Some(t) = tools {
        body["tools"] = json!(t);
        body["tool_choice"] = json!("auto");
    }
    let resp = client
        .post(format!("{}/chat/completions", base_url()))
        .header("x-session-id", session_id)
        .header("x-session-conversations", "1")
        .json(&body)
        .send()
        .await
        .context("requête basalt")?
        .error_for_status()
        .context("statut basalt")?;

    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    let mut chunker = Chunker::default();
    let mut full = String::new();
    // (index, id, name, arguments) — les deltas s'accumulent par index.
    let mut tcs: Vec<(usize, String, String, String)> = Vec::new();
    let mut prompt_tokens: Option<u64> = None;
    let mut done = false;
    while let Some(chunk) = stream.next().await {
        if generation.load(Ordering::Relaxed) != my_gen {
            return Ok((full, Vec::new(), prompt_tokens)); // annulé (barge-in / Échap)
        }
        let chunk = chunk.context("flux basalt")?;
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(nl) = buf.find('\n') {
            let line = buf[..nl].trim().to_string();
            buf.drain(..=nl);
            if let Some(data) = line.strip_prefix("data: ") {
                if data.trim() == "[DONE]" {
                    done = true;
                    break;
                }
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    let delta = &v["choices"][0]["delta"];
                    if let Some(content) = delta["content"].as_str() {
                        if !content.is_empty() {
                            on_token();
                            full.push_str(content);
                            for clause in chunker.push(content) {
                                on_clause(clause);
                            }
                        }
                    }
                    if let Some(arr) = delta["tool_calls"].as_array() {
                        for tc in arr {
                            let idx = tc["index"].as_u64().unwrap_or(0) as usize;
                            while tcs.len() <= idx {
                                tcs.push((tcs.len(), String::new(), String::new(), String::new()));
                            }
                            if let Some(id) = tc["id"].as_str() {
                                tcs[idx].1.push_str(id);
                            }
                            if let Some(n) = tc["function"]["name"].as_str() {
                                tcs[idx].2.push_str(n);
                            }
                            if let Some(a) = tc["function"]["arguments"].as_str() {
                                tcs[idx].3.push_str(a);
                            }
                        }
                    }
                    if let Some(pt) = v["usage"]["prompt_tokens"].as_u64() {
                        prompt_tokens = Some(pt);
                    }
                }
            }
        }
        if done {
            break;
        }
    }
    for clause in chunker.flush() {
        on_clause(clause);
    }
    let calls = tcs
        .into_iter()
        .filter(|(_, _, name, _)| !name.is_empty())
        .map(|(_, id, name, args)| ToolCall {
            id,
            name,
            arguments: args,
        })
        .collect();
    Ok((full, calls, prompt_tokens))
}

/// Élagage des captures d'écran (port-spec §4 : « élagage des images à une
/// frontière de tour, garder 1-2 images ») : ne conserve que les `keep` derniers
/// messages user contenant une image_url. Les captures périmées sont inutiles
/// (act invalide toutes les frames) et gonflent le prompt — ~930 tokens/image,
/// TTFT mesuré à 30 s sur un historique de 43K tokens (09/12/2026).
pub fn prune_images(messages: &mut Vec<Value>, keep: usize) {
    let mut img_idx: Vec<usize> = Vec::new();
    for (i, m) in messages.iter().enumerate() {
        if m.get("role").and_then(|v| v.as_str()) != Some("user") {
            continue;
        }
        if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
            if arr
                .iter()
                .any(|p| p.get("type").and_then(|v| v.as_str()) == Some("image_url"))
            {
                img_idx.push(i);
            }
        }
    }
    if img_idx.len() <= keep {
        return;
    }
    let cut: std::collections::HashSet<usize> =
        img_idx[..img_idx.len() - keep].iter().copied().collect();
    let mut i = 0usize;
    messages.retain(|_| {
        let keep_it = !cut.contains(&i);
        i += 1;
        keep_it
    });
}
