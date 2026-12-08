//! Cerveau : basalt local (API OpenAI-compatible, SSE). Contrat Phase 0 mesuré :
//! en-têtes x-session-id + x-session-conversations: 1 ; reasoning_effort top-level ;
//! TTFT chaud 81-114 ms. ponytail: tour unique sans historique — ajouter la mémoire
//! de conversation quand un scénario multi-tons le demande vraiment.
use anyhow::{Context, Result};
use futures::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const BASE_URL: &str = "http://127.0.0.1:8080/v1";
pub const MODEL: &str = "qwen4-35b-a3b";
/// Spike basalt : "none" = 0 token de raisonnement, contenu direct (TTFT minimal).
pub const EFFORT: &str = "none";

pub const SYSTEM_PROMPT: &str = "Tu es AlbertBot, assistant vocal personnel francophone. Tes réponses sont lues à voix haute par un synthétiseur vocal. Réponds de façon orale : court (1 à 3 phrases), naturel, sans markdown, sans listes, sans emojis. Si une demande est impossible ou hors de portée, dis-le brièvement. Mode MVP : ni outils, ni vision, ni contrôle de l'ordinateur pour l'instant.";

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

/// Stream une réponse. `on_token` appelé à chaque delta (l'appelant ne journalise que
/// le premier) ; `on_clause` appelé par clause complétée. Annulation : si
/// `generation.load() != my_gen`, retour silencieux (barge-in / Échap).
pub async fn stream_reply(
    client: &reqwest::Client,
    session_id: &str,
    user_text: &str,
    generation: Arc<AtomicU64>,
    my_gen: u64,
    mut on_token: impl FnMut(),
    mut on_clause: impl FnMut(String),
) -> Result<()> {
    let body = json!({
        "model": MODEL,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": user_text},
        ],
        "stream": true,
        "temperature": 0.0,
        "reasoning_effort": EFFORT,
    });
    let resp = client
        .post(format!("{BASE_URL}/chat/completions"))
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
    let mut done = false;
    while let Some(chunk) = stream.next().await {
        if generation.load(Ordering::Relaxed) != my_gen {
            return Ok(()); // annulé (barge-in / Échap)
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
                    if let Some(content) = v["choices"][0]["delta"]["content"].as_str() {
                        on_token();
                        for clause in chunker.push(content) {
                            on_clause(clause);
                        }
                    }
                }
            }
            if done {
                break;
            }
        }
        if done {
            break;
        }
    }
    for clause in chunker.flush() {
        on_clause(clause);
    }
    Ok(())
}
