//! Client du sidecar piper (processus séparé : isole ort rc.12 de l'ort rc.13+
//! parakeet — conflit Phase 0 confirmé). Protocole :
//!   stdin  : "<id>\t<texte>" par ligne ; "QUIT" pour fermer.
//!   stdout : '{"ready":true}' au démarrage, puis par requête une ligne d'en-tête
//!            {"sr":N,"n":M,"id":I} suivie de M échantillons i16 LE bruts.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::process::CommandExt as _;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::audio::{resample, PlaybackQueue};

pub struct SidecarClient {
    stdin: Arc<Mutex<std::process::ChildStdin>>,
    child: Arc<Mutex<Option<Child>>>,
    req_seq: Arc<AtomicU64>,
    cancel_before: Arc<AtomicU64>,
    lines_read: Arc<AtomicU64>,
    ready: Arc<AtomicBool>,
}

impl SidecarClient {
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }
    pub fn pending(&self) -> bool {
        self.req_seq.load(Ordering::Relaxed) > self.lines_read.load(Ordering::Relaxed)
    }
    /// Envoie une clause à synthesiser.
    pub fn send(&self, text: &str) {
        let id = self.req_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let mut guard = self.stdin.lock().expect("sidecar stdin");
        if let Err(e) = writeln!(guard, "{id}\t{text}") {
            eprintln!("[sidecar] écriture impossible : {e}");
        }
        let _ = guard.flush();
    }
    /// Barge-in : les frames d'id <= seuil sont jetées à la réception ; l'appelant
    /// vide aussi la file de lecture immédiatement.
    pub fn cancel(&self) {
        self.cancel_before.store(self.req_seq.load(Ordering::Relaxed), Ordering::Relaxed);
    }
    pub fn shutdown(&self) {
        if let Ok(mut g) = self.stdin.lock() {
            let _ = writeln!(g, "QUIT");
            let _ = g.flush();
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        if let Ok(mut c) = self.child.lock() {
            if let Some(mut child) = c.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

/// Lance le processus et branche le lecteur de frames sur la file de lecture audio.
/// Retourne None si le binaire est absent (le MVP continue sans voix, log d'erreur).
pub fn spawn(exe: &std::path::Path, voice: &str, queue: PlaybackQueue, device_rate: u32) -> Option<Arc<SidecarClient>> {
    let mut child = Command::new(exe)
        .env("ALBERTBOT_PIPER_VOICE", voice)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(crate::NO_WINDOW)
        .spawn()
        .ok()?;
    let stdin = child.stdin.take()?;
    let stdout = child.stdout.take()?;
    let client = Arc::new(SidecarClient {
        stdin: Arc::new(Mutex::new(stdin)),
        child: Arc::new(Mutex::new(Some(child))),
        req_seq: Arc::new(AtomicU64::new(0)),
        cancel_before: Arc::new(AtomicU64::new(0)),
        lines_read: Arc::new(AtomicU64::new(0)),
        ready: Arc::new(AtomicBool::new(false)),
    });

    let queue2 = queue.clone();
    let cancel_before = client.cancel_before.clone();
    let lines_read = client.lines_read.clone();
    let ready = client.ready.clone();
    std::thread::Builder::new()
        .name("sidecar-reader".to_string())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                    eprintln!("[sidecar] ligne inattendue : {line}");
                    continue;
                };
                if v.get("ready").and_then(serde_json::Value::as_bool) == Some(true) {
                    ready.store(true, Ordering::Relaxed);
                    println!("[sidecar] piper prêt");
                    continue;
                }
                lines_read.fetch_add(1, Ordering::Relaxed);
                if v.get("error").is_some() {
                    eprintln!("[sidecar] erreur de synthèse : {v}");
                    continue;
                }
                let Some(sr) = v["sr"].as_u64() else { continue };
                let Some(n) = v["n"].as_u64() else { continue };
                let id = v["id"].as_u64().unwrap_or(0);
                let mut bytes = vec![0u8; (n as usize) * 2];
                if reader.read_exact(&mut bytes).is_err() {
                    break;
                }
                if id <= cancel_before.load(Ordering::Relaxed) {
                    continue; // frame d'un tour annulé : jetée
                }
                let samples: Vec<f32> = bytes
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
                    .collect();
                let rs = resample(&samples, sr as u32, device_rate);
                let mut q = queue2.lock().expect("queue mutex");
                q.push_back((id, VecDeque::from(rs)));
            }
            println!("[sidecar] lecteur terminé");
        })
        .ok()?;
    Some(client)
}
