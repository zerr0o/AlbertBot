//! Outils de pilotage de l'ordinateur : capture, actions souris et clavier, fenêtres.
//! Coordonnées normalisées 0-1000 sur la frame observée.
use anyhow::{bail, Result};
use serde_json::{json, Value};

use std::sync::{Arc, atomic::Ordering};
use crate::i18n::tr;
use super::Output;
use crate::desktop::{windows, Action, Button, Desktop};

pub fn schemas() -> Vec<Value> {
    vec![
        json!({
            "type": "function",
            "function": {
                "name": "computer_observe",
                "description": crate::i18n::tr("Capture l'écran et renvoie l'image avec son frameId. Sans paramètre : l'écran de la fenêtre au premier plan. windowId : seulement cette fenêtre.", "Captures the screen and returns an image with its frameId. With no arguments: the display of the foreground window. windowId: only that window."),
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
                "description": crate::i18n::tr("Exécute 1-12 actions sur la frame donnée. Coordonnées normalisées 0-1000 (0,0 = coin haut-gauche de la frame ; 1000,1000 = bas-droite). Une pause est insérée automatiquement entre deux actions, et une plus longue entre un clic et une frappe ; pour tout ce qui charge (navigation, vidéo, application), ajoute une action wait explicite de 800-2000 ms avant de reobserver, sinon la capture ne reflétera pas le résultat du clic. Actions : click/double_click/move {x,y,button?}, drag {x,y,path[{x,y}≤20],button?}, scroll {deltaX?,deltaY? ±100, positif=bas/droite}, keypress {keys≤8 noms}, type {text≤2000}, wait {ms 1-5000}. Noms de touches : enter, escape, tab, space, backspace, delete, up, down, left, right, home, end, pageup, pagedown, ctrl, alt, shift, win, f1-f24, a-z, 0-9. Un changement de fenêtre au premier plan (menu, boîte de dialogue, Alt+Tab, Win+R) arrête le lot sans rien rejouer : mets l'action qui change de fenêtre en dernier, puis observe à nouveau. N'utilise pas Win+R pour lancer une application. Après act, la capture est périmée : reobserve pour agir à nouveau.", "Executes 1–12 actions on the latest foreground frame. Coordinates are normalized from 0 to 1000, top-left to bottom-right. Actions: click/double_click/move {x,y,button?}, drag {x,y,path up to 20 points,button?}, scroll {deltaX?,deltaY? ±100, positive = down/right}, keypress {up to 8 keys}, type {text up to 2000 characters}, wait {ms 1-5000}. Allow 800–2000 ms for loading. A foreground window change (menu, dialog, Alt+Tab, Win+R) stops the batch and replays nothing: put the action that changes windows last, then observe again. Do not use Win+R to launch apps. The frame expires after an attempt: observe again."),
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
                "description": crate::i18n::tr("Gère les fenêtres. action=list : top 30 des fenêtres (windowId, title, rect, minimized) + foregroundWindowId. action=focus : met une fenêtre au premier plan (danse AttachThreadInput, restaure si minimized ; échec = FOCUS_REFUSED) — filtre windowId exact OU title (sous-chaîne insensible à la casse). action=wait : attend l'apparition d'une fenêtre (polling 250 ms, timeoutMs 100-20000 défaut 10000) — exige windowId ou title ; found ≠ application prête. WORKFLOW clavier : pour taper dans une fenêtre qui n'est pas au premier plan, focus d'abord, puis computer_observe, puis computer_act.", "Manage windows. list: up to 30 windows with windowId, title, rect, minimized and foregroundWindowId. focus: bring a window to the front by windowId or a case-insensitive title substring. wait: wait for a matching window (timeoutMs 100–20000, default 10000). Found does not mean ready. For keyboard input, focus first, then computer_observe, then computer_act."),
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

/// Partie du bureau utilisée par le contrôle ; remplacée par un faux dans les tests.
pub(super) trait Seen: Send + Sync + 'static {
    fn enabled(&self) -> bool;
    fn unlocked(&self) -> bool;
    fn title(&self, hwnd: i64) -> String;
    fn foreground(&self) -> Option<i64>;
    fn find(&self, needle: &str) -> Option<i64>;
    fn frame(&self) -> Option<crate::desktop::FrameMeta>;
    fn perform(&self, name: &str, args: &Value, stop: &dyn Fn() -> bool) -> Result<Output>;
}

impl Seen for Desktop {
    fn enabled(&self) -> bool { crate::config::get().agent.computer_use }
    fn unlocked(&self) -> bool { crate::hud::session_unlocked() }
    fn title(&self, hwnd: i64) -> String { windows::title_of(hwnd) }
    fn foreground(&self) -> Option<i64> { windows::foreground_hwnd() }
    fn find(&self, needle: &str) -> Option<i64> { windows::find_by_title(needle).map(|w| w.hwnd) }
    fn frame(&self) -> Option<crate::desktop::FrameMeta> { self.frame_meta() }
    fn perform(&self, name: &str, args: &Value, stop: &dyn Fn() -> bool) -> Result<Output> {
        execute(self, name, args, stop)
    }
}

/// Une recherche par titre ne doit pas viser une autre fenêtre dans la file.
fn pin_focus(seen: &impl Seen, name: &str, args: &mut Value) -> Result<()> {
    if args.get("windowId").is_some() && !args["windowId"].as_i64().is_some_and(|id| id > 0) {
        bail!("INVALID : windowId");
    }
    if name == "computer_windows" && args["action"] == "focus" && args.get("windowId").is_none() {
        let id = args["title"].as_str().filter(|s| !s.trim().is_empty()).and_then(|s| seen.find(s))
            .ok_or_else(|| anyhow::anyhow!(tr("Fenêtre cible introuvable.", "Target window not found.")))?;
        args["windowId"] = json!(id);
    }
    Ok(())
}

/// Seule la cible est conservée pendant l’attente, jamais un texte de confirmation.
fn target(seen: &impl Seen, name: &str, args: &Value) -> Result<Option<(i64, String)>> {
    let window = args["windowId"].as_i64();
    let hwnd = match name {
        "computer_observe" => window.or_else(|| seen.foreground()),
        "computer_act" => {
            let id = args["frameId"].as_str().ok_or_else(|| anyhow::anyhow!("INVALID : frameId"))?;
            let frame = seen.frame().filter(|f| f.frame_id == id)
                .ok_or_else(|| anyhow::anyhow!(tr("STALE_FRAME : nouvelle capture requise.", "STALE_FRAME: capture again.")))?;
            if frame.foreground_window_id.is_none() || seen.foreground() != frame.foreground_window_id
                || (frame.window_id.is_some() && frame.window_id != frame.foreground_window_id) {
                bail!(tr("Fenêtre au premier plan modifiée. Nouvelle capture requise.", "Foreground window changed. Capture again."));
            }
            frame.foreground_window_id
        }
        "computer_windows" => match args["action"].as_str().unwrap_or("list") {
            "list" => return Ok(None),
            "focus" => window,
            "wait" if window.is_some() || args["title"].as_str().is_some_and(|s| !s.trim().is_empty()) => return Ok(None),
            _ => bail!(tr("Action de fenêtre ou cible invalide.", "Invalid window action or target.")),
        },
        _ => bail!(tr("Outil de bureau inconnu.", "Unknown desktop tool.")),
    }.ok_or_else(|| anyhow::anyhow!(tr("Aucune fenêtre cible.", "No target window.")))?;
    let title = seen.title(hwnd);
    if !crate::confirm::safe_text(&title) {
        bail!(tr("Titre sensible ou illisible.", "Sensitive or unreadable window title."));
    }
    Ok(Some((hwnd, title)))
}

/// L’interrupteur vaut pour les seuls outils du bureau de l’agent principal.
/// Aucun accès, même aux titres, avant le contrôle initial. Une révocation
/// pendant un appel interdit également de renvoyer son résultat au modèle.
pub(super) async fn dispatch(desktop: Arc<impl Seen>, name: &str, mut args: Value, ctx: &super::Ctx) -> Result<Output> {
    if ctx.background || ctx.stopped() || !desktop.enabled() || !desktop.unlocked() {
        ctx.deny();
        bail!(tr("Contrôle du PC désactivé ou indisponible.", "Computer use is off or unavailable."));
    }
    pin_focus(&*desktop, name, &mut args)?;
    let expected = target(&*desktop, name, &args)?;
    if name == "computer_act" {
        let batch = args["actions"].as_array().filter(|a| (1..=12).contains(&a.len()))
            .ok_or_else(|| anyhow::anyhow!(tr("INVALID : 1 à 12 actions.", "INVALID: 1 to 12 actions.")))?;
        let mut run_dialog = false;
        for (i, step) in batch.iter().enumerate() {
            match parse_action(step)? {
                Action::Type { text } if !crate::confirm::safe_text(&text) => {
                    ctx.deny();
                    bail!(tr("Saisie sensible ou illisible refusée.", "Sensitive or unreadable input refused."));
                }
                Action::KeyPress { keys } if i + 1 < batch.len() => {
                    let has = |vk| keys.iter().any(|k| crate::desktop::input::name_to_vk(k) == Some(vk));
                    run_dialog |= has(0x5B) && has(b'R' as u16);
                }
                _ => (),
            }
        }
        // Aucun préfixe exécuté : il reste possible d'utiliser l'outil PowerShell autorisé.
        if run_dialog {
            bail!(tr("Rien exécuté. Win+R change de fenêtre. Pour lancer, appelle process_start (ou shell pour une commande courte), pas le clavier.",
                "Nothing executed. Win+R changes windows. Launch via process_start (or shell for a short command), not the keyboard."));
        }
    }
    let cancel = ctx.cancel.clone();
    let confirm = ctx.confirm.clone();
    let name = name.to_owned();
    let result = tokio::task::spawn_blocking(move || {
        let changed = || !target(&*desktop, &name, &args).is_ok_and(|now| now == expected);
        let halted = std::cell::Cell::new(false);
        let stop = || {
            if halted.get() || cancel.load(Ordering::Acquire) || confirm.audio_failed() || !desktop.enabled() || !desktop.unlocked() {
                halted.set(true);
            }
            halted.get()
        };
        if stop() || changed() { return None; }
        // Une action consomme la capture et peut changer le titre ; une
        // observation ou une mise au premier plan garde la cible résolue.
        let interrupted = || {
            if !stop() && name != "computer_act" && changed() { halted.set(true); }
            halted.get()
        };
        let out = desktop.perform(&name, &args, &interrupted);
        (!interrupted()).then_some(out)
    }).await?;
    result.unwrap_or_else(|| {
        ctx.deny();
        Err(anyhow::anyhow!(tr("Cible modifiée ou action interrompue.", "Target changed or action interrupted.")))
    })
}

/// Exécution bloquante (captures, pauses entre actions) : à lancer hors du
/// runtime async. `stop` interrompt une séquence d'actions en cours.
fn execute(desktop: &Desktop, name: &str, args: &Value, stop: &dyn Fn() -> bool) -> Result<Output> {
    if stop() { bail!("STOPPED"); }
    desktop.engage();
    if stop() { desktop.release(); bail!("STOPPED"); }
    match name {
        "computer_observe" => {
            let frame = desktop.observe(args["windowId"].as_i64(), stop)?;
            let meta = json!({
                "frameId": frame.meta.frame_id,
                "imageWidth": frame.meta.width,
                "imageHeight": frame.meta.height,
                "windowId": frame.meta.window_id,
                "foregroundWindowId": frame.meta.foreground_window_id,
                "note": tr("Coordonnées 0-1000 sur cette capture.", "Coordinates 0-1000 on this capture."),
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
            let total = actions.len();
            let out = desktop.act(frame_id, actions, stop)?;
            // Jamais de reprise automatique : le modèle observe la nouvelle fenêtre.
            let note = if out.foreground_changed {
                let (done, next) = (out.executed, out.executed + 1);
                crate::tr_fmt!("Le premier plan a changé : {done}/{total} actions faites, action {next} interrompue (peut-être en partie), suite non exécutée et jamais rejouée. Observer la nouvelle fenêtre avant d’agir.",
                    "The foreground changed: {done}/{total} actions done, action {next} interrupted (maybe partly), the rest not run and never replayed. Observe the new window before acting.")
            } else {
                tr("Capture consommée. Observer à nouveau avant d’agir.", "Frame consumed. Observe again before acting.").to_string()
            };
            Ok(Output::Text(json!({
                "executed": out.executed,
                "stoppedEarly": out.foreground_changed,
                "foregroundChanged": out.foreground_changed,
                "note": note,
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
                    let hwnd = args["windowId"].as_i64().ok_or_else(|| anyhow::anyhow!("INVALID : windowId"))?;
                    let label = windows::title_of(hwnd);
                    desktop.focus_window(hwnd, stop)?;
                    Ok(Output::Text(json!({
                        "focused": true, "windowId": hwnd, "title": label,
                        "note": tr("Nouvelle capture requise avant d’agir.", "Observe again before acting."),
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
                        if stop() { bail!("STOPPED"); }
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
                                "note": tr("Trouvée ne signifie pas prête. Observer à nouveau.", "Found does not mean ready. Observe again."),
                            }).to_string()));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, TEST_CONFIG};
    use crate::confirm::Confirm;
    use crate::desktop::FrameMeta;
    use crate::i18n::Language;
    use crate::tools::Ctx;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    /// Pas de fenêtre, d'entrée ou de modèle. Même appel et même garde que le registre.
    #[derive(Default)]
    struct Fake {
        off: AtomicBool,
        locked: AtomicBool,
        visited: AtomicUsize,
        steps: AtomicUsize,
        events: &'static str,
        cancel: Arc<AtomicBool>,
    }

    impl Seen for Fake {
        fn enabled(&self) -> bool { !self.off.load(Ordering::Acquire) }
        fn unlocked(&self) -> bool { !self.locked.load(Ordering::Acquire) }
        fn title(&self, _: i64) -> String {
            let calls = self.visited.fetch_add(1, Ordering::Relaxed);
            match self.events {
                "title" if calls > 0 => "Autre".into(),
                "hidden" => "A\u{202e}B".into(),
                _ => "Notes".into(),
            }
        }
        fn foreground(&self) -> Option<i64> {
            Some(if self.events == "focus" && self.visited.load(Ordering::Relaxed) != 0 { 8 } else { 7 })
        }
        fn find(&self, needle: &str) -> Option<i64> { (needle == "Notes").then_some(7) }
        fn frame(&self) -> Option<FrameMeta> {
            if self.events == "expired" && self.visited.load(Ordering::Relaxed) > 0 { return None; }
            Some(FrameMeta { frame_id: "f3".into(), width: 90, height: 50, bounds: Default::default(),
                window_id: Some(7), window_rect: None, foreground_window_id: Some(7) })
        }
        fn perform(&self, name: &str, args: &Value, stop: &dyn Fn() -> bool) -> Result<Output> {
            if name == "computer_windows" && args["action"] == "focus" { assert_eq!(args["windowId"], 7); }
            let count = args["actions"].as_array().map_or(1, Vec::len);
            for _ in 0..count {
                if stop() { break; }
                self.steps.fetch_add(1, Ordering::Relaxed);
                match self.events {
                    "revoke" => self.off.store(true, Ordering::Release),
                    "lock" => self.locked.store(true, Ordering::Release),
                    "escape" => self.cancel.store(true, Ordering::Release),
                    _ => (),
                }
            }
            Ok(Output::Text("synthetic".into()))
        }
    }

    fn fixture(events: &'static str) -> (Arc<Fake>, Arc<Confirm>, Ctx) {
        let d = Arc::new(Fake { events, ..Default::default() });
        let c = Arc::new(Confirm::simulated());
        let ctx = Ctx::new(d.cancel.clone(), c.clone());
        (d, c, ctx)
    }

    fn act(actions: Value) -> Value { json!({ "frameId": "f3", "actions": actions }) }

    #[tokio::test]
    async fn run_then_wait_and_type_is_redirected_before_the_first_key() {
        let (d, _, ctx) = fixture("normal");
        let args = act(json!([{"type":"keypress","keys":["Win","R"]}, {"type":"wait","ms":800},
            {"type":"type","text":"test.cmd"}, {"type":"keypress","keys":["enter"]}]));
        let err = dispatch(d.clone(), "computer_act", args, &ctx).await.err().unwrap();
        assert!(err.to_string().contains("process_start") && !ctx.stopped());
        assert_eq!(d.steps.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn enabled_computer_use_never_asks_per_action_in_either_language() {
        for language in [Language::Fr, Language::En] {
            let mut cfg = Config { language, ..Default::default() };
            cfg.agent.computer_use = true;
            TEST_CONFIG.scope(cfg.into(), async {
                let (d, c, ctx) = fixture("normal");
                for (name, args) in [
                    ("computer_windows", json!({"action":"list"})),
                    ("computer_windows", json!({"action":"wait","title":"Notes"})),
                    ("computer_windows", json!({"action":"focus","title":"Notes"})),
                    ("computer_observe", json!({})), ("computer_observe", json!({"windowId":7})),
                    ("computer_act", act(json!([{"type":"click","x":10,"y":20}, {"type":"type","text":"é".repeat(200)}, {"type":"keypress","keys":["enter"]}]))),
                ] {
                    let result = tokio::time::timeout(std::time::Duration::from_secs(2), dispatch(d.clone(), name, args, &ctx)).await.unwrap();
                    assert!(result.is_ok() && !ctx.stopped() && !c.is_pending(), "{name}");
                }
                assert_eq!(d.steps.load(Ordering::Relaxed), 8);
                assert_eq!(schemas().len(), 3);
                // Le commutateur du PC ne répond pas à une demande d'un autre outil.
                let mut other = Box::pin(ctx.confirm("Lire ?", "Lire A ?"));
                assert!(futures::poll!(&mut other).is_pending());
                c.answer(c.simulated_press(), Some(false));
                assert!(!other.await && ctx.blocked());
            }).await;
        }
    }

    #[tokio::test]
    async fn disabled_background_and_locked_calls_cannot_even_read_a_title() {
        for mode in ["off", "background", "locked", "cancelled"] {
            let (d, c, mut ctx) = fixture(mode);
            match mode {
                "off" => d.off.store(true, Ordering::Release),
                "background" => ctx = Ctx::background(d.cancel.clone(), c.clone()),
                "locked" => d.locked.store(true, Ordering::Release),
                _ => d.cancel.store(true, Ordering::Release),
            }
            assert!(dispatch(d.clone(), "computer_observe", json!({}), &ctx).await.is_err());
            assert!(ctx.blocked() && !c.is_pending());
            assert_eq!(d.visited.load(Ordering::Relaxed), 0);
            assert_eq!(d.steps.load(Ordering::Relaxed), 0);
        }
    }

    #[tokio::test]
    async fn invalid_or_stale_requests_never_ask() {
        let (d, c, ctx) = fixture("normal");
        for (name, args) in [
            ("computer_act", json!({"frameId":"f2", "actions":[{"type":"wait", "ms":1}]})),
            ("computer_act", act(json!([{"type":"launch"}]))),
            ("computer_act", act(json!([]))),
            ("computer_observe", json!({"windowId":"7"})),
            ("computer_windows", json!({"action":"close"})),
            ("computer_windows", json!({"action":"focus", "title":"absente"})),
            ("computer_windows", json!({"action":"wait", "title":" "})),
            ("computer_unknown", json!({})),
        ] {
            assert!(dispatch(d.clone(), name, args, &ctx).await.is_err());
            assert!(!c.is_pending());
        }
        assert_eq!(d.steps.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn changed_target_focus_or_frame_cannot_reach_execution() {
        for events in ["title", "focus", "expired", "hidden"] {
            let (d, c, ctx) = fixture(events);
            let args = act(json!([{"type":"keypress","keys":["enter"]}]));
            assert!(dispatch(d.clone(), "computer_act", args, &ctx).await.is_err());
            assert_eq!(d.steps.load(Ordering::Relaxed), 0);
            assert!(!c.is_pending());
        }
        let (d, c, ctx) = fixture("normal");
        let args = act(json!([{"type":"type","text":"token=fake-secret"}]));
        assert!(dispatch(d.clone(), "computer_act", args, &ctx).await.is_err());
        assert!(ctx.blocked() && !c.is_pending());
        assert_eq!(d.steps.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn revocation_lock_and_escape_stop_the_batch_and_discard_late_results() {
        for events in ["revoke", "lock", "escape"] {
            for (name, args) in [
                ("computer_act", act(json!([{"type":"wait","ms":1},{"type":"click","x":1,"y":2}]))),
                ("computer_observe", json!({})),
                ("computer_windows", json!({"action":"list"})),
            ] {
                let (d, c, ctx) = fixture(events);
                assert!(dispatch(d.clone(), name, args, &ctx).await.is_err());
                assert!(ctx.blocked() && !c.is_pending());
                assert_eq!(d.steps.load(Ordering::Relaxed), 1);
            }
        }
    }
}
