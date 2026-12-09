//! Orchestrateur : PTT -> STT parakeet -> cerveau basalt (SSE) -> sidecar piper -> lecture.
//! Machine : Boot -> Prêt <-> Écoute -> Réflexion -> Parole -> Prêt.
//! Barge-in : nouvel appui PTT pendant Réflexion/Parole = annulation immédiate
//! (generation++, sidecar.cancel, file de lecture vidée, tâche de tour abortée).
//! Échap : pareil sans relancer d'enregistrement.
use super::{audio, desktop, hud, latency, llm, sidecar, stt, tools};
use anyhow::Result;
use serde_json::{json, Value};
use spike_io::ptt::{MouseButton, PttConfig, PtEvent};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const VK_F13: u16 = 0x7C;
const VK_ESCAPE: u16 = 0x1B;
const MIN_SPEECH_S: f64 = 0.25;

#[derive(PartialEq, Clone, Copy, Debug)]
enum State {
    Boot,
    Ready,
    Listening,
    Thinking,
    Speaking,
}

const GRAY: [f32; 3] = [0.45, 0.50, 0.55];
const GREEN: [f32; 3] = [0.20, 0.80, 0.40];
const AMBER: [f32; 3] = [0.95, 0.75, 0.20];
const BLUE: [f32; 3] = [0.30, 0.60, 0.95];

pub struct Deps {
    pub audio_state: Arc<Mutex<audio::AudioState>>,
    pub queue: audio::PlaybackQueue,
    pub native_rate: u32,
    pub sidecar: Option<Arc<sidecar::SidecarClient>>,
    pub app_tx: Sender<hud::AppMsg>,
    pub lat: Arc<latency::LatencyLog>,
    pub stt_model_dir: std::path::PathBuf,
    /// Historique de conversation (fenêtre glissante ~64K tokens) — partagé entre tours.
    pub history: Arc<Mutex<Vec<Value>>>,
    /// Computer use : bail mono-détenteur partagé (leases, frames, inputs).
    pub desktop: Arc<desktop::Desktop>,
}

fn status(app_tx: &Sender<hud::AppMsg>, text: &str, detail: &str, accent: [f32; 3]) {
    let _ = app_tx.send(hud::AppMsg::Status {
        text: text.to_string(),
        detail: detail.to_string(),
        accent,
    });
}

/// Fin d'enregistrement (KeyUp ou MouseUp) : assemble pré-roll + capture, filtre la
/// durée mini, rééchantillonne en 16 kHz et lance le tour (STT -> LLM -> TTS).
#[allow(clippy::too_many_arguments)]
fn stop_and_turn(
    deps: &Deps,
    stt: &Arc<stt::Stt>,
    generation: &Arc<AtomicU64>,
    client: &reqwest::Client,
    session_id: &str,
    state: &mut State,
    turn_t0: &mut Instant,
    turn_task: &mut Option<tokio::task::JoinHandle<()>>,
) {
    let samples: Vec<f32> = {
        let mut st = deps.audio_state.lock().expect("audio state");
        st.recording = false;
        let mut all = st.preroll.iter().copied().collect::<Vec<_>>();
        all.extend(st.capture.iter().copied());
        st.capture.clear();
        all
    };
    let dur_s = samples.len() as f64 / deps.native_rate as f64;
    if dur_s < MIN_SPEECH_S {
        *state = State::Ready;
        deps.lat.event("ptt_too_short", json!({ "dur_s": dur_s }));
        status(&deps.app_tx, "prêt", "trop court — réessayez", GRAY);
        return;
    }
    deps.lat.event("ptt_up", json!({ "dur_s": dur_s }));
    let samples16 = audio::resample(&samples, deps.native_rate, 16000);
    launch_turn(deps, stt, generation, client, session_id, state, turn_t0, turn_task, samples16, None);
}

/// Lance un tour complet (STT -> LLM -> TTS) dans une tâche tokio séparée.
/// `injected` = Some(texte) : test automatisé — saute micro et transcription.
#[allow(clippy::too_many_arguments)]
fn launch_turn(
    deps: &Deps,
    stt: &Arc<stt::Stt>,
    generation: &Arc<AtomicU64>,
    client: &reqwest::Client,
    session_id: &str,
    state: &mut State,
    turn_t0: &mut Instant,
    turn_task: &mut Option<tokio::task::JoinHandle<()>>,
    samples16: Vec<f32>,
    injected: Option<String>,
) {
    let my_gen = generation.load(Ordering::Relaxed);
    *turn_t0 = Instant::now();
    *state = State::Thinking;
    status(&deps.app_tx, "réflexion", "transcription…", AMBER);
    let turn_stt = stt.clone();
    let turn_gen = generation.clone();
    let turn_client = client.clone();
    let turn_session = session_id.to_string();
    let turn_sidecar = deps.sidecar.clone();
    let turn_app_tx = deps.app_tx.clone();
    let turn_lat = deps.lat.clone();
    let turn_history = deps.history.clone();
    let turn_desktop = deps.desktop.clone();
    let turn_queue = deps.queue.clone();
    *turn_task = Some(tokio::spawn(async move {
        run_turn(turn_stt, samples16, turn_gen, my_gen, turn_sidecar, turn_app_tx, turn_lat, turn_client, turn_session, turn_history, turn_desktop, turn_queue, injected).await;
    }));
}

/// Démarrage d'un nouvel enregistrement (avec barge-in si un tour était en cours).
fn start_listening(
    deps: &Deps,
    state: &mut State,
    turn_t0: &mut Instant,
    turn_task: &mut Option<tokio::task::JoinHandle<()>>,
    generation: &Arc<AtomicU64>,
    what: &str,
) {
    if *state != State::Ready {
        generation.fetch_add(1, Ordering::Relaxed);
        if let Some(sc) = &deps.sidecar {
            sc.cancel();
        }
        deps.queue.lock().expect("queue mutex").clear();
        if let Some(t) = turn_task.take() {
            t.abort();
        }
        deps.desktop.release(); // relâche les inputs tenus (abort = pas de cleanup dans la tâche)
        deps.lat.event("barge_in", json!({ "from": what }));
    }
    *turn_t0 = Instant::now();
    {
        let mut st = deps.audio_state.lock().expect("audio state");
        st.recording = true;
        st.capture.clear();
        st.preroll.clear();
    }
    *state = State::Listening;
    deps.lat.event("ptt_down", json!({ "input": what }));
    status(&deps.app_tx, "écoute", "PTT enfoncé — enregistrement", GREEN);
}

pub async fn run(deps: Deps) -> Result<()> {
    // ---- démarrage : STT + sidecar ----
    status(&deps.app_tx, "démarrage", "chargement STT parakeet…", GRAY);
    let t_boot = Instant::now();
    let model_dir = deps.stt_model_dir.clone();
    let stt = tokio::task::spawn_blocking(move || stt::Stt::load(&model_dir)).await;
    let stt = match stt {
        Ok(Ok(s)) => Arc::new(s),
        Ok(Err(e)) => anyhow::bail!("chargement STT impossible : {e:#}"),
        Err(e) => anyhow::bail!("thread STT : {e}"),
    };
    deps.lat
        .event("stt_loaded", json!({ "ms": t_boot.elapsed().as_millis() }));

    if let Some(sc) = &deps.sidecar {
        let t_wait = Instant::now();
        while !sc.is_ready() && t_wait.elapsed() < Duration::from_secs(20) {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        deps.lat.event("sidecar_ready", json!({
            "ms": t_wait.elapsed().as_millis(),
            "ready": sc.is_ready(),
        }));
    }

    // ---- PTT (Raw Input RIDEV_INPUTSINK, module spike-io) ----
    let (ptt_std_rx, mut ptt_handle) = spike_io::ptt::start(PttConfig {
        keyboard_vkeys: vec![VK_F13, VK_ESCAPE],
        mouse_buttons: vec![MouseButton::X1],
        injection_tag: 0x414254, // « ABCT » — filtre des événements injectés par l'agent
    })?;
    let (ptt_tx, mut ptt_rx) = tokio::sync::mpsc::unbounded_channel::<PtEvent>();
    std::thread::spawn(move || {
        for ev in ptt_std_rx {
            if ptt_tx.send(ev).is_err() {
                break;
            }
        }
    });
    println!("[orch] PTT armé : F13, bouton souris latéral (X1), Échap = stop");

    // Hook de test : injection de prompts par UDP (127.0.0.1:39017, texte brut)
    // -> tour complet sans micro ni STT (tests automatisés).
    let (inject_tx, mut inject_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let _inject_keepalive = inject_tx.clone(); // rx jamais fermé : select! ne tourne pas à vide
    std::thread::spawn(move || {
        let sock = match std::net::UdpSocket::bind("127.0.0.1:39017") {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[test] UDP 39017 indisponible : {e}");
                return;
            }
        };
        let mut buf = [0u8; 4096];
        loop {
            let Ok((n, _)) = sock.recv_from(&mut buf) else { break };
            if inject_tx
                .send(String::from_utf8_lossy(&buf[..n]).into_owned())
                .is_err()
            {
                break;
            }
        }
    });

    let client = reqwest::Client::new();
    let session_id = format!(
        "albertbot-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );

    let generation = Arc::new(AtomicU64::new(0));
    let mut state = State::Boot;
    // Entrées PTT physiquement enfoncées (gère F13 + X1 + répétitions auto).
    let mut down_keys: HashSet<u16> = HashSet::new();
    let mut down_buttons: HashSet<MouseButton> = HashSet::new();
    let mut turn_task: Option<tokio::task::JoinHandle<()>> = None;
    let mut turn_t0 = Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(100));

    status(
        &deps.app_tx,
        "prêt",
        "F13 (ou X1) enfoncé = parler ; Échap = stop",
        GRAY,
    );
    state = State::Ready;
    deps.lat
        .event("app_ready", json!({ "ms": t_boot.elapsed().as_millis() }));

    loop {
        tokio::select! {
            _ = tick.tick() => {
                // monitor : première audio -> Parole ; file vidée -> Prêt
                let q_empty = deps.queue.lock().expect("queue mutex").is_empty();
                let sc_pending = deps.sidecar.as_ref().map(|sc| sc.pending()).unwrap_or(false);
                match state {
                    State::Thinking if !q_empty => {
                        state = State::Speaking;
                        deps.lat.event("tts_first_audio", json!({ "ms": turn_t0.elapsed().as_millis() }));
                        status(&deps.app_tx, "parole", "synthèse piper en lecture", BLUE);
                    }
                    // Tour terminé SANS aucune audio (chaîne d'outils épuisée,
                    // contenu final vide...) : sans cette branche le HUD restait
                    // figé sur « Thinking » indéfiniment (bug vu 09/12/2026 —
                    // « bloqué en computer_observe »).
                    State::Thinking if q_empty => {
                        let finished = turn_task.as_ref().map(|t| t.is_finished()).unwrap_or(true);
                        if finished && !sc_pending {
                            deps.lat.event(
                                "turn_done",
                                json!({ "ms": turn_t0.elapsed().as_millis(), "silent": true }),
                            );
                            state = State::Ready;
                            status(&deps.app_tx, "prêt", "F13 (ou X1) enfoncé = parler", GRAY);
                        }
                    }
                    State::Speaking if q_empty => {
                        // Le tour tourne encore (boucle d'outils après une phrase
                        // prononcée) : ne pas clôturer prématurément — turn_done
                        // émis à mi-tour puis HUD figé sur « réflexion », vu 02:00.
                        let finished = turn_task.as_ref().map(|t| t.is_finished()).unwrap_or(true);
                        if finished && !sc_pending {
                            deps.lat.event("turn_done", json!({ "ms": turn_t0.elapsed().as_millis() }));
                            state = State::Ready;
                            status(&deps.app_tx, "prêt", "F13 (ou X1) enfoncé = parler", GRAY);
                        }
                    }
                    _ => {}
                }
            }
            txt = inject_rx.recv() => {
                let Some(txt) = txt else { continue };
                // Injection de test (UDP) : même flux qu'un tour PTT, sans micro.
                if state != State::Ready {
                    generation.fetch_add(1, Ordering::Relaxed);
                    if let Some(sc) = &deps.sidecar {
                        sc.cancel();
                    }
                    deps.queue.lock().expect("queue mutex").clear();
                    if let Some(t) = turn_task.take() {
                        t.abort();
                    }
                    deps.desktop.release();
                }
                launch_turn(
                    &deps,
                    &stt,
                    &generation,
                    &client,
                    &session_id,
                    &mut state,
                    &mut turn_t0,
                    &mut turn_task,
                    Vec::new(),
                    Some(txt),
                );
            }
            ev = ptt_rx.recv() => {
                let Some(ev) = ev else { break };
                match ev {
                    PtEvent::KeyDown { vkey, .. } if vkey == VK_ESCAPE => {
                        if state != State::Ready {
                            generation.fetch_add(1, Ordering::Relaxed);
                            if let Some(sc) = &deps.sidecar {
                                sc.cancel();
                            }
                            deps.queue.lock().expect("queue mutex").clear();
                            if let Some(t) = turn_task.take() {
                                t.abort();
                            }
                            deps.desktop.release();
                            down_keys.clear();
                            down_buttons.clear();
                            {
                                let mut st = deps.audio_state.lock().expect("audio state");
                                st.recording = false;
                                st.capture.clear();
                            }
                            state = State::Ready;
                            deps.lat.event("escape_stop", json!({ "ms": turn_t0.elapsed().as_millis() }));
                            status(&deps.app_tx, "prêt", "arrêté par Échap", GRAY);
                        }
                    }
                    PtEvent::KeyDown { vkey, .. } => {
                        down_keys.insert(vkey);
                        if state != State::Listening {
                            start_listening(&deps, &mut state, &mut turn_t0, &mut turn_task, &generation, "key");
                        }
                    }
                    PtEvent::KeyUp { vkey, .. } => {
                        down_keys.remove(&vkey);
                        if down_keys.is_empty() && down_buttons.is_empty() && state == State::Listening {
                            stop_and_turn(&deps, &stt, &generation, &client, &session_id, &mut state, &mut turn_t0, &mut turn_task);
                        }
                    }
                    PtEvent::MouseDown { button, .. } => {
                        down_buttons.insert(button);
                        if state != State::Listening {
                            start_listening(&deps, &mut state, &mut turn_t0, &mut turn_task, &generation, "mouse");
                        }
                    }
                    PtEvent::MouseUp { button, .. } => {
                        down_buttons.remove(&button);
                        if down_keys.is_empty() && down_buttons.is_empty() && state == State::Listening {
                            stop_and_turn(&deps, &stt, &generation, &client, &session_id, &mut state, &mut turn_t0, &mut turn_task);
                        }
                    }
                }
            }
        }
    }

    // boucle PTT fermée : arrêt propre
    ptt_handle.stop();
    generation.fetch_add(1, Ordering::Relaxed);
    if let Some(t) = turn_task {
        t.abort();
    }
    deps.desktop.release();
    deps.lat.event("orch_stop", json!({}));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn run_turn(
    stt: Arc<stt::Stt>,
    samples16: Vec<f32>,
    generation: Arc<AtomicU64>,
    my_gen: u64,
    sidecar: Option<Arc<sidecar::SidecarClient>>,
    app_tx: Sender<hud::AppMsg>,
    lat: Arc<latency::LatencyLog>,
    client: reqwest::Client,
    session_id: String,
    history: Arc<Mutex<Vec<Value>>>,
    desktop: Arc<desktop::Desktop>,
    queue: audio::PlaybackQueue,
    injected: Option<String>,
) {
    let cancelled = || generation.load(Ordering::Relaxed) != my_gen;

    // ---- STT (ou injection de test : texte direct, pas de micro) ----
    let t0 = Instant::now();
    let is_inject = injected.is_some();
    let text = if let Some(t) = injected {
        t
    } else {
        let text = tokio::task::spawn_blocking(move || stt.transcribe(&samples16)).await;
        match text {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => {
                eprintln!("[stt] erreur : {e:#}");
                lat.event("stt_error", json!({ "err": e.to_string() }));
                status(&app_tx, "prêt", "erreur STT — voir console", GRAY);
                return;
            }
            Err(e) => {
                eprintln!("[stt] thread : {e}");
                return;
            }
        }
    };
    lat.event(
        if is_inject { "inject" } else { "stt_end" },
        json!({ "ms": t0.elapsed().as_millis(), "text": text }),
    );
    if cancelled() {
        return;
    }
    let preview: String = text.chars().take(90).collect();
    status(&app_tx, "réflexion", &format!("« {preview} »"), AMBER);
    if text.is_empty() {
        lat.event("stt_empty", json!({}));
        status(&app_tx, "prêt", "parole non détectée", GRAY);
        return;
    }

    // ---- Cerveau : historique glissant + boucle d'outils (phase 2) ----
    {
        let mut h = history.lock().expect("history");
        if h.is_empty() {
            h.push(json!({ "role": "system", "content": llm::SYSTEM_PROMPT }));
        }
        // Nettoyage post-barge-in : un tour interrompu (abort()) n'a jamais récrit
        // sa réponse — retirer les messages user dangling en fin d'historique.
        while h.len() > 1
            && h.last().and_then(|v| v.get("role")).and_then(|r| r.as_str()) == Some("user")
        {
            h.pop();
        }
        h.push(json!({ "role": "user", "content": text }));
        llm::trim_history(&mut h);
        // Frontière de tour : une seule capture récente dans l'historique (spec §4).
        llm::prune_images(&mut h, 1);
    }
    let mut messages: Vec<Value> = history.lock().expect("history").clone();
    let base_len = messages.len();
    let reg = tools::Registry::new(desktop.clone());
    let schemas = reg.schemas();

    /// Limite de sécurité : itérations d'outils par tour (au-delà, réponse orale forcée).
    let max_iters = crate::config::get().max_tool_iters;
    let mut last_sig: Option<(String, String)> = None;
    let mut replied = false; // vrai seulement si un tour s'est fini par une réponse orale
    let first_tok = Arc::new(AtomicBool::new(true));
    let first_clause = Arc::new(AtomicBool::new(true));
    let has_sidecar = sidecar.is_some();
    let mut final_content = String::new();
    let mut pt_last: Option<u64> = None;
    let mut tools_used: Vec<String> = Vec::new();

    for iter in 0..=max_iters {
        // contexto de travail : seule la dernière capture compte (les frames
        // périmées sont invalidées par act — les images anciennes n'ont plus d'usage).
        llm::prune_images(&mut messages, 1);
        // Outils toujours offerts : la réponse orale est forcée par !replied (fin de
        // boucle), pas par le retrait des outils — sinon basalt déverse le JSON de
        // tool call comme texte et piper le lit (vu 02:52 le 09/12/2026).
        let with_tools = true;
        let sc_for_clause = sidecar.clone();
        let lat_tok = lat.clone();
        let lat_clause = lat.clone();
        let app_tx_for_clause = app_tx.clone();
        let ft = first_tok.clone();
        let fc = first_clause.clone();
        let iter_spoke = Arc::new(AtomicBool::new(false));
        let iter_spoke_c = iter_spoke.clone();
        let iter_c = iter;
        let res = llm::chat_stream(
            &client,
            &session_id,
            &messages,
            if with_tools { Some(schemas.as_slice()) } else { None },
            generation.clone(),
            my_gen,
            move || {
                if ft.swap(false, Ordering::Relaxed) {
                    lat_tok.event("llm_first_token", json!({ "ms": t0.elapsed().as_millis() }));
                }
            },
            move |clause: String| {
                if fc.swap(false, Ordering::Relaxed) {
                    lat_clause.event("llm_first_clause", json!({ "ms": t0.elapsed().as_millis() }));
                }
                let clean = llm::clean_for_tts(&clause);
                if clean.is_empty() {
                    return;
                }
                if let Some(sc) = &sc_for_clause {
                    sc.send(&clean);
                }
                iter_spoke_c.store(true, Ordering::Relaxed);
                // Ce que le modèle DIT, clause par clause (diagnostic sur-explication).
                lat_clause.event(
                    "model_clause",
                    json!({ "iter": iter_c, "text": clean.chars().take(140).collect::<String>() }),
                );
                let detail: String = clean.chars().take(90).collect();
                status(&app_tx_for_clause, "réflexion", &detail, AMBER);
            },
        )
        .await;
        let (content, calls, pt) = match res {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[llm] erreur : {e:#}");
                lat.event("llm_error", json!({ "err": e.to_string() }));
                if !cancelled() {
                    status(&app_tx, "prêt", "erreur cerveau — voir console", GRAY);
                }
                return;
            }
        };
        final_content = content;
        pt_last = pt;
        if calls.is_empty() {
            replied = true;
            break;
        }
        // Narration interdite pendant les actions (demande utilisateur 09/12) :
        // le texte streamé d'une itération avec tool calls est tué — l'utilisateur
        // n'entend que la réponse finale.
        if iter_spoke.swap(false, Ordering::Relaxed) {
            if let Some(sc) = &sidecar {
                sc.cancel();
            }
            queue.lock().expect("queue mutex").clear();
            lat.event("narration_killed", json!({ "iter": iter }));
        }
        lat.event(
            "llm_tool_calls",
            json!({ "iter": iter, "names": calls.iter().map(|c| &c.name).collect::<Vec<_>>() }),
        );
        messages.push(json!({
            "role": "assistant",
            "content": if final_content.is_empty() { Value::Null } else { Value::String(final_content.clone()) },
            "tool_calls": calls.iter().map(|c| json!({
                "id": c.id, "type": "function",
                "function": { "name": c.name, "arguments": c.arguments }
            })).collect::<Vec<_>>()
        }));
        // Deux temps : TOUS les résultats role:"tool" d'abord, PUIS les images
        // user (ordre OpenAI valide quand un batch contient plusieurs tool_calls).
        let mut tool_msgs: Vec<Value> = Vec::with_capacity(calls.len());
        let mut img_msgs: Vec<Value> = Vec::new();
        for c in &calls {
            // Garde anti-répétition : même appel consécutif = aucun effet visible,
            // on ne l'exécute pas et on prévient le modèle (vu 09/12 : clic ×3).
            let sig = (c.name.clone(), c.arguments.clone());
            if last_sig.as_ref() == Some(&sig) {
                lat.event("repeat_guard", json!({ "name": c.name }));
                tool_msgs.push(json!({
                    "role": "tool",
                    "tool_call_id": c.id,
                    "content": "RÉPÉTITION DÉTECTÉE : exactement le même appel qu'à l'itération précédente, sans effet visible. Ne le répète pas : change de cible ou de méthode (double-clic, clavier, scroll, autre fenêtre) ou termine le tour en disant honnêtement ce qui bloque.",
                }));
                continue;
            }
            last_sig = Some(sig);
            status(&app_tx, "outil", &c.name, AMBER);
            tools_used.push(c.name.clone());
            let args: Value = serde_json::from_str(&c.arguments).unwrap_or(json!({}));
            // Diagnostic précision des clics : journalise les paramètres bruts de act.
            if c.name == "computer_act" {
                let s = serde_json::to_string(&args).unwrap_or_default();
                lat.event("act_params", json!({ "args": s.chars().take(260).collect::<String>() }));
            }
            match reg.execute(&c.name, args) {
                Ok(tools::ToolOutput::Text(t)) => {
                    lat.event("tool_exec", json!({ "name": c.name, "ok": true }));
                    tool_msgs.push(json!({ "role": "tool", "tool_call_id": c.id, "content": t }));
                }
                Ok(tools::ToolOutput::TextWithImage(t, b64)) => {
                    lat.event("tool_exec", json!({
                        "name": c.name,
                        "ok": true,
                        "image": true,
                        "img_meta": t.chars().take(160).collect::<String>(),
                    }));
                    tool_msgs.push(json!({ "role": "tool", "tool_call_id": c.id, "content": t }));
                    // Les messages role:"tool" ne portent pas d'images (OpenAI) :
                    // l'écran part en message user image_url (basalt OK, ~930 tokens).
                    img_msgs.push(json!({
                        "role": "user",
                        "content": [
                            { "type": "text", "text": "[capture d'écran]" },
                            { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{b64}") } }
                        ]
                    }));
                }
                Err(e) => {
                    lat.event("tool_exec", json!({ "name": c.name, "ok": false, "err": e.to_string() }));
                    tool_msgs.push(json!({
                        "role": "tool", "tool_call_id": c.id,
                        "content": format!("erreur outil : {e}")
                    }));
                }
            }
        }
        messages.extend(tool_msgs);
        messages.extend(img_msgs);
    }
    lat.event("llm_end", json!({
        "ms": t0.elapsed().as_millis(),
        "prompt_tokens": pt_last,
        "tools": tools_used,
    }));
    if cancelled() {
        return;
    }
    // Filet de sécurité : boucle épuisée sans rien prononcer — observé 09/12/2026,
    // basalt a renvoyé un tool call à l'itération finale SANS outils offerts
    // (cache de session serveur probable) : le tour se terminait dans le silence
    // et la machine d'états restait figée. Une dernière passe sans outils force
    // une réponse orale. Le message de nudge est retiré de l'historique ensuite.
    if !replied {
        messages.push(json!({
            "role": "user",
            "content": "Réponds maintenant en une phrase orale courte, sans appeler d'outils : dis ce qui a été fait ou ce qui bloque — jamais ce que tu vas faire.",
        }));
        let sc_for_clause = sidecar.clone();
        let lat_clause = lat.clone();
        let lat_tok = lat.clone();
        let app_tx_for_clause = app_tx.clone();
        let ft = first_tok.clone();
        let fc = first_clause.clone();
        let res = llm::chat_stream(
            &client,
            &session_id,
            &messages,
            None,
            generation.clone(),
            my_gen,
            move || {
                if ft.swap(false, Ordering::Relaxed) {
                    lat_tok.event("llm_first_token", json!({ "ms": t0.elapsed().as_millis() }));
                }
            },
            move |clause: String| {
                if fc.swap(false, Ordering::Relaxed) {
                    lat_clause.event("llm_first_clause", json!({ "ms": t0.elapsed().as_millis() }));
                }
                let clean = llm::clean_for_tts(&clause);
                if clean.is_empty() {
                    return;
                }
                if let Some(sc) = &sc_for_clause {
                    sc.send(&clean);
                }
                let detail: String = clean.chars().take(90).collect();
                status(&app_tx_for_clause, "réflexion", &detail, AMBER);
            },
        )
        .await;
        messages.pop(); // le nudge ne doit pas polluer l'historique
        match res {
            Ok((content, _calls, pt)) => {
                final_content = content;
                if pt.is_some() {
                    pt_last = pt;
                }
                lat.event("forced_response", json!({ "content_len": final_content.chars().count() }));
            }
            Err(e) => {
                eprintln!("[llm] réponse forcée impossible : {e:#}");
                lat.event("llm_error", json!({ "err": format!("forced: {e}") }));
            }
        }
    }
    lat.event("turn_result", json!({
        "content_len": final_content.chars().count(),
        "tools_used": tools_used.len(),
        "text": final_content.chars().take(300).collect::<String>(),
    }));
    // Réécriture de l'historique : messages ajoutés pendant la boucle + réponse finale.
    {
        let mut h = history.lock().expect("history");
        h.extend(messages[base_len..].iter().cloned());
        if !final_content.trim().is_empty() {
            h.push(json!({ "role": "assistant", "content": final_content }));
        }
    }
    // Sans sidecar (pas de voix) : la transition Parole n'aurait jamais lieu -> prêt direct.
    if !has_sidecar {
        status(&app_tx, "prêt", "réponse sans voix (sidecar absent)", GRAY);
    }
}
