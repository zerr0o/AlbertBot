//! Outils de pilotage de l'ordinateur : capture, actions souris et clavier, fenêtres.
//! Coordonnées normalisées 0-1000 sur la frame observée.
use anyhow::{bail, Result};
use serde_json::{json, Value};

use super::Output;
use crate::desktop::{windows, Action, Button, Desktop};

pub fn schemas() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "computer_observe",
                "description": "Capture l'écran et renvoie l'image avec son frameId. Sans paramètre : l'écran de la fenêtre au premier plan. windowId : seulement cette fenêtre.",
                "parameters": {
                    "type": "object",
                    "properties": { "windowId": { "type": "integer" } },
                    "required": []
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "computer_act",
                "description": "Exécute 1-12 actions sur la frame donnée. Coordonnées normalisées 0-1000 (0,0 = coin haut-gauche de la frame ; 1000,1000 = bas-droite). Une pause est insérée automatiquement entre deux actions, et une plus longue entre un clic et une frappe ; pour tout ce qui charge (navigation, vidéo, application), ajoute une action wait explicite de 800-2000 ms avant de reobserver, sinon la capture ne reflétera pas le résultat du clic. Actions : click/double_click/move {x,y,button?}, drag {x,y,path[{x,y}≤20],button?}, scroll {deltaX?,deltaY? ±100, positif=bas/droite}, keypress {keys≤8 noms}, type {text≤2000}, wait {ms 1-5000}. Noms de touches : enter, escape, tab, space, backspace, delete, up, down, left, right, home, end, pageup, pagedown, ctrl, alt, shift, win, f1-f24, a-z, 0-9. Après act, la capture est périmée : reobserve pour agir à nouveau.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "frameId": { "type": "string" },
                        "actions": { "type": "array", "minItems": 1, "maxItems": 12, "items": {
                            "type": "object",
                            "properties": {
                                "type": { "type": "string" },
                                "x": {"type":"number"}, "y": {"type":"number"},
                                "button": {"type":"string"}, "path": {"type":"array"},
                                "deltaX": {"type":"integer"}, "deltaY": {"type":"integer"},
                                "keys": {"type":"array","items":{"type":"string"}},
                                "text": {"type":"string"}, "ms": {"type":"integer"}
                            },
                            "required": ["type"] } }
                    },
                    "required": ["frameId", "actions"]
                }
            }
        }),
        json!({
            "type": "function",
            "function": {
                "name": "computer_windows",
                "description": "Gère les fenêtres. action=list : top 30 des fenêtres (windowId, title, rect, minimized) + foregroundWindowId. action=focus : met une fenêtre au premier plan (danse AttachThreadInput, restaure si minimized ; échec = FOCUS_REFUSED) — filtre windowId exact OU title (sous-chaîne insensible à la casse). action=wait : attend l'apparition d'une fenêtre (polling 250 ms, timeoutMs 100-20000 défaut 10000) — exige windowId ou title ; found ≠ application prête. WORKFLOW clavier : pour taper dans une fenêtre qui n'est pas au premier plan, focus d'abord, puis computer_observe, puis computer_act.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["list", "focus", "wait"] },
                        "windowId": { "type": "integer" },
                        "title": { "type": "string" },
                        "timeoutMs": { "type": "integer", "minimum": 100, "maximum": 20000 }
                    },
                    "required": ["action"]
                }
            }
        }),
    ]
}

/// Exécution bloquante (captures, pauses entre actions) : à lancer hors du
/// runtime async. `stop` interrompt une séquence d'actions en cours.
pub fn execute(desktop: &Desktop, name: &str, args: &Value, stop: &dyn Fn() -> bool) -> Result<Output> {
    desktop.engage();
    match name {
        "computer_observe" => {
            let frame = desktop.observe(args["windowId"].as_i64())?;
            let meta = json!({
                "frameId": frame.meta.frame_id,
                "imageWidth": frame.meta.width,
                "imageHeight": frame.meta.height,
                "windowId": frame.meta.window_id,
                "foregroundWindowId": frame.meta.foreground_window_id,
                "note": "coordonnées act en 0-1000 sur cette capture",
            });
            Ok(Output::Image(meta.to_string(), frame.base64))
        }
        "computer_act" => {
            let frame_id = args["frameId"].as_str().ok_or_else(|| anyhow::anyhow!("INVALID : frameId requis"))?;
            let arr = args["actions"].as_array().ok_or_else(|| anyhow::anyhow!("INVALID : actions requis"))?;
            let mut actions = Vec::with_capacity(arr.len());
            for v in arr {
                actions.push(parse_action(v)?);
            }
            let out = desktop.act(frame_id, actions, stop)?;
            Ok(Output::Text(json!({
                "executed": out.executed,
                "stoppedEarly": out.stopped_early,
                "note": "frames invalidées après act — reobserve pour agir à nouveau",
            }).to_string()))
        }
        "computer_windows" => {
            let action = args["action"].as_str().unwrap_or("list");
            match action {
                "list" => {
                    let wins: Vec<Value> = windows::list_windows()
                        .unwrap_or_default()
                        .into_iter()
                        .take(30)
                        .map(|w| json!({
                            "windowId": w.hwnd,
                            "title": w.title,
                            "rect": [w.rect.x, w.rect.y, w.rect.w, w.rect.h],
                            "minimized": w.minimized,
                        }))
                        .collect();
                    Ok(Output::Text(json!({
                        "foregroundWindowId": windows::foreground_hwnd(),
                        "windows": wins,
                    }).to_string()))
                }
                "focus" => {
                    let (hwnd, label) = if let Some(wid) = args["windowId"].as_i64() {
                        (wid, windows::title_of(wid))
                    } else if let Some(t) = args["title"].as_str() {
                        match windows::find_by_title(t) {
                            Some(w) => (w.hwnd, w.title),
                            None => bail!("INVALID : aucune fenêtre visible dont le titre contient {t:?} — computer_windows list pour voir les titres exacts"),
                        }
                    } else {
                        bail!("INVALID : focus exige windowId ou title");
                    };
                    desktop.focus_window(hwnd)?;
                    Ok(Output::Text(json!({
                        "focused": true, "windowId": hwnd, "title": label,
                        "note": "frames invalidées — reobserve avant d'agir",
                    }).to_string()))
                }
                "wait" => {
                    let timeout_ms = args["timeoutMs"].as_u64().unwrap_or(10_000).clamp(100, 20_000);
                    let needle = args["title"].as_str().map(str::to_string);
                    let wid = args["windowId"].as_i64();
                    if wid.is_none() && needle.is_none() {
                        bail!("INVALID : wait exige windowId ou title");
                    }
                    let t0 = std::time::Instant::now();
                    loop {
                        let found = if let Some(h) = wid {
                            let t = windows::title_of(h);
                            (windows::window_rect(h).is_some() && !t.trim().is_empty())
                                .then_some((h, t))
                        } else {
                            windows::find_by_title(needle.as_deref().unwrap_or(""))
                                .map(|w| (w.hwnd, w.title))
                        };
                        if let Some((h, t)) = found {
                            return Ok(Output::Text(json!({
                                "found": true, "windowId": h, "title": t,
                                "waitedMs": t0.elapsed().as_millis(),
                                "note": "found ≠ application prête — reobserve avant d'agir",
                            }).to_string()));
                        }
                        if stop() {
                        bail!("STOPPED (attente interrompue)");
                    }
                    if t0.elapsed().as_millis() >= timeout_ms as u128 {
                            return Ok(Output::Text(json!({
                                "found": false, "waitedMs": t0.elapsed().as_millis(),
                            }).to_string()));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
                other => bail!("INVALID : action inconnue {other:?} (list|focus|wait)"),
            }
        }
        other => bail!("outil inconnu : {other}"),
    }
}

fn parse_action(v: &Value) -> Result<Action> {
    let typ = v["type"].as_str().ok_or_else(|| anyhow::anyhow!("INVALID : action sans type"))?;
    let button = Button::from_str(v["button"].as_str().unwrap_or("left")).unwrap_or(Button::Left);
    let xy = || -> Result<(f64, f64)> {
        let x = v["x"].as_f64().ok_or_else(|| anyhow::anyhow!("INVALID : {typ} sans x"))?;
        let y = v["y"].as_f64().ok_or_else(|| anyhow::anyhow!("INVALID : {typ} sans y"))?;
        if !(0.0..=1000.0).contains(&x) || !(0.0..=1000.0).contains(&y) {
            bail!("INVALID : coords hors 0-1000 ({typ})");
        }
        Ok((x, y))
    };
    match typ {
        "click" => { let (x, y) = xy()?; Ok(Action::Click { x, y, button }) }
        "double_click" => { let (x, y) = xy()?; Ok(Action::DoubleClick { x, y, button }) }
        "move" => { let (x, y) = xy()?; Ok(Action::Move { x, y }) }
        "drag" => {
            let (x, y) = xy()?;
            let path = v["path"].as_array().ok_or_else(|| anyhow::anyhow!("INVALID : drag sans path"))?;
            if path.is_empty() || path.len() > 20 {
                bail!("INVALID : drag path 1-20 points");
            }
            let mut pts = Vec::with_capacity(path.len());
            for p in path {
                let px = p["x"].as_f64().ok_or_else(|| anyhow::anyhow!("INVALID : path point sans x"))?;
                let py = p["y"].as_f64().ok_or_else(|| anyhow::anyhow!("INVALID : path point sans y"))?;
                if !(0.0..=1000.0).contains(&px) || !(0.0..=1000.0).contains(&py) {
                    bail!("INVALID : point de path hors 0-1000");
                }
                pts.push((px, py));
            }
            Ok(Action::Drag { x, y, path: pts, button })
        }
        "scroll" => {
            let dx = v["deltaX"].as_i64().unwrap_or(0);
            let dy = v["deltaY"].as_i64().unwrap_or(0);
            if !(-100..=100).contains(&dx) || !(-100..=100).contains(&dy) {
                bail!("INVALID : scroll deltas hors ±100");
            }
            Ok(Action::Scroll { delta_x: dx as i32, delta_y: dy as i32 })
        }
        "keypress" => {
            let keys = v["keys"].as_array().ok_or_else(|| anyhow::anyhow!("INVALID : keypress sans keys"))?;
            if keys.is_empty() || keys.len() > 8 {
                bail!("INVALID : keypress 1-8 touches");
            }
            let mut names = Vec::with_capacity(keys.len());
            for k in keys {
                let s = k.as_str().ok_or_else(|| anyhow::anyhow!("INVALID : touche non texte"))?;
                if s.chars().count() > 32 {
                    bail!("INVALID : nom de touche > 32 caractères");
                }
                names.push(s.to_string());
            }
            Ok(Action::KeyPress { keys: names })
        }
        "type" => {
            let text = v["text"].as_str().ok_or_else(|| anyhow::anyhow!("INVALID : type sans text"))?;
            if text.chars().count() > 2000 {
                bail!("INVALID : type > 2000 caractères");
            }
            Ok(Action::Type { text: text.to_string() })
        }
        "wait" => {
            let ms = v["ms"].as_u64().ok_or_else(|| anyhow::anyhow!("INVALID : wait sans ms"))?;
            if !(1..=5000).contains(&ms) {
                bail!("INVALID : wait hors 1-5000 ms");
            }
            Ok(Action::Wait { ms: ms as u32 })
        }
        other => bail!("INVALID : type d'action inconnu {other:?}"),
    }
}
