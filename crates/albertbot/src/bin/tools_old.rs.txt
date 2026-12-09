//! albertbot-tools — app compagnon : édition de albertbot.toml, surveillance
//! du JSONL de latence, viewer des frames dumpées, injection de prompts UDP.
//! Second binaire du package albertbot (même stack gpui, zéro nouveau Cargo.toml).
//! Édition texte : clic sur une valeur = ligne éditée, frappe = saisie, Entrée = ok.

#[path = "../config.rs"]
mod config;

use gpui::*;
use gpui::InteractiveElement;
use std::path::{Path, PathBuf};
use std::time::Duration;

const UDP_PORT: u16 = 39017;

struct Tools {
    cfg: config::Config,
    cfg_path: PathBuf,
    edit_key: Option<String>,
    inject_text: String,
    events: Vec<String>,
    frames: Vec<PathBuf>,
    note: String,
    fresh: String,
}

fn repo_root() -> PathBuf {
    if let Ok(v) = std::env::var("ALBERTBOT_ROOT") {
        return PathBuf::from(v);
    }
    let exe = std::env::current_exe().unwrap_or_default();
    exe.parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn jsonl_path() -> PathBuf {
    repo_root().join("logs/albertbot-latency.jsonl")
}

fn hhmmss(epoch_ms: u64) -> String {
    let s = (epoch_ms / 1000) % 86_400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

impl Tools {
    fn refresh(&mut self) {
        let (events, frames, fresh) = snapshot(&self.cfg.dump_frames);
        self.events = events;
        self.frames = frames;
        self.fresh = fresh;
    }
}

fn snapshot(dump_dir_cfg: &str) -> (Vec<String>, Vec<PathBuf>, String) {
    let mut events: Vec<String> = Vec::new();
    {
        if let Ok(text) = std::fs::read_to_string(jsonl_path()) {
            let lines: Vec<&str> = text.lines().rev().take(25).collect();
            for l in lines.into_iter().rev() {
                let v: serde_json::Value = serde_json::from_str(l).unwrap_or_default();
                let ev = v.get("event").and_then(|e| e.as_str()).unwrap_or("?");
                let ms = v.get("epoch_ms").and_then(|e| e.as_u64()).unwrap_or(0);
                let rest: Vec<String> = v
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .filter(|(k, _)| !matches!(k.as_str(), "event" | "epoch_ms" | "t_rel_ms" | "root"))
                            .map(|(k, val)| format!("{k}:{val}"))
                            .collect()
                    })
                    .unwrap_or_default();
                let line = format!("{} {} {}", hhmmss(ms), ev, rest.join(" "));
                events.push(line.chars().take(170).collect());
            }
        }
        let mut frames: Vec<PathBuf> = Vec::new();
        let dir = std::env::var("ALBERTBOT_DUMP_FRAMES")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| dump_dir_cfg.to_string());
        if !dir.is_empty() {
            if let Ok(rd) = std::fs::read_dir(dir) {
                let mut v: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).collect();
                v.sort_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH));
                v.reverse();
                frames = v.into_iter().take(8).collect();
            }
        }
        let fresh = std::fs::metadata(jsonl_path())
            .and_then(|m| m.modified())
            .map(|m| {
                let e = std::time::SystemTime::now().duration_since(m).unwrap_or_default();
                format!("JSONL il y a {} s", e.as_secs())
            })
            .unwrap_or_else(|_| "JSONL introuvable".into());
        (events, frames, fresh)
    }
}

impl Tools {
    fn save(&mut self) {
        let c = &self.cfg;
        let text = format!(
            "# Configuration AlbertBot — lue au démarrage par albertbot.exe, éditée par albertbot-tools.\n\
             # Format plat : clef = valeur (chaînes entre guillemets). Commentaires sur leur propre ligne.\n\
             \n\
             brain.base_url = \"{}\"\n\
             brain.model = \"{}\"\n\
             brain.effort = \"{}\"\n\
             hud.corner = \"{}\"\n\
             agent.max_tool_iters = {}\n\
             agent.action_gap_ms = {}\n\
             agent.dump_frames = \"{}\"\n\
             audio.preroll_s = {}\n",
            c.brain_base_url, c.brain_model, c.brain_effort, c.hud_corner,
            c.max_tool_iters, c.action_gap_ms, c.dump_frames, c.preroll_s
        );
        match std::fs::write(&self.cfg_path, text) {
            Ok(()) => self.note = "config sauvegardée — relancer albertbot pour appliquer".into(),
            Err(e) => self.note = format!("erreur sauvegarde : {e}"),
        }
    }

    fn relaunch(&mut self) {
        self.save();
        let _ = std::process::Command::new("taskkill").args(["/F", "/IM", "albertbot.exe"]).status();
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x00000008;
        let exe_dir = repo_root().join("target/release");
        match std::process::Command::new(exe_dir.join("albertbot.exe"))
            .current_dir(&exe_dir)
            .creation_flags(DETACHED_PROCESS)
            .spawn()
        {
            Ok(_) => self.note = "albertbot relancé — config appliquée".into(),
            Err(e) => self.note = format!("relance impossible : {e}"),
        }
    }

    fn inject(&mut self) {
        let text = std::mem::take(&mut self.inject_text);
        if text.trim().is_empty() {
            self.note = "injection vide".into();
            return;
        }
        match std::net::UdpSocket::bind("127.0.0.1:0") {
            Ok(sock) => {
                let _ = sock.send_to(text.as_bytes(), ("127.0.0.1", UDP_PORT));
                self.note = format!("prompt injecté : « {text} »");
            }
            Err(e) => self.note = format!("udp : {e}"),
        }
    }

    fn on_key(&mut self, key: &str) {
        let Some(k) = self.edit_key.clone() else { return };
        if key == "enter" {
            self.edit_key = None;
            return;
        }
        if key == "backspace" {
            if k == "injecter" {
                self.inject_text.pop();
            } else {
                self.set_str(&k, |s| { s.pop(); });
            }
            return;
        }
        if key.chars().count() == 1 {
            let ch = key.chars().next().unwrap();
            if k == "injecter" {
                self.inject_text.push(ch);
            } else {
                self.set_str(&k, |s| s.push(ch));
            }
        }
    }

    fn set_str(&mut self, key: &str, f: impl FnOnce(&mut String)) {
        match key {
            "brain.effort" => f(&mut self.cfg.brain_effort),
            "brain.model" => f(&mut self.cfg.brain_model),
            "brain.base_url" => f(&mut self.cfg.brain_base_url),
            "hud.corner" => f(&mut self.cfg.hud_corner),
            "agent.dump_frames" => f(&mut self.cfg.dump_frames),
            _ => {}
        }
    }

    fn cycle(&mut self, key: &str) {
        match key {
            "brain.effort" => {
                self.cfg.brain_effort = match self.cfg.brain_effort.as_str() {
                    "none" => "low".into(),
                    "low" => "medium".into(),
                    "medium" => "high".into(),
                    _ => "none".into(),
                };
            }
            "hud.corner" => {
                self.cfg.hud_corner = match self.cfg.hud_corner.as_str() {
                    "tl" => "tr".into(),
                    "tr" => "bl".into(),
                    "bl" => "br".into(),
                    _ => "tl".into(),
                };
            }
            _ => {}
        }
    }

    fn bump(&mut self, key: &str, delta: f64) {
        match key {
            "agent.max_tool_iters" => {
                self.cfg.max_tool_iters = (self.cfg.max_tool_iters as f64 + delta).clamp(1.0, 24.0) as u32;
            }
            "agent.action_gap_ms" => {
                self.cfg.action_gap_ms = (self.cfg.action_gap_ms as f64 + delta).clamp(0.0, 2000.0) as u64;
            }
            "audio.preroll_s" => {
                self.cfg.preroll_s = (self.cfg.preroll_s + delta).clamp(0.0, 2.0);
            }
            _ => {}
        }
    }
}

fn scroll_box(w: f32, h: f32, content: Div) -> Div {
    let mut d = div()
        .w(px(w))
        .h(px(h))
        .border_1()
        .border_color(hsla(0.0, 0.0, 1.0, 0.25))
        .rounded_md()
        .p_2()
        .flex()
        .flex_col()
        .gap_1()
        .child(content);
    d.interactivity().base_style.overflow.y = Some(Overflow::Scroll);
    d
}

fn action_btn(entity: Entity<Tools>, label: &str, action: impl Fn(&mut Tools) + 'static) -> Div {
    div()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(hsla(0.55, 0.6, 0.6, 0.55))
        .bg(hsla(0.55, 0.5, 0.5, 0.28))
        .text_sm()
        .text_color(gpui::white())
        .on_mouse_down(MouseButton::Left, move |_e: &MouseDownEvent, _w: &mut Window, cx: &mut App| {
            entity.update(cx, |this, cx| {
                action(this);
                cx.notify();
            });
        })
        .child(label.to_string())
}

impl Render for Tools {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let mut rows = Vec::new();
        for (key, value, ctrl) in self.rows_spec(entity.clone()) {
            let editing = self.edit_key.as_deref() == Some(key.as_str());
            let ent = entity.clone();
            let k = key.clone();
            let val_row = div()
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .border_1().border_color(hsla(0.0, 0.0, 1.0, 0.25)).bg(if editing { hsla(0.55, 0.8, 0.5, 0.35) } else { hsla(0.0, 0.0, 1.0, 0.14) })
                .on_mouse_down(MouseButton::Left, move |_e: &MouseDownEvent, _w: &mut Window, cx: &mut App| {
                    ent.update(cx, |this, cx| {
                        this.edit_key = Some(k.clone());
                        cx.notify();
                    });
                })
                .child(if editing { format!("{value}▏") } else { value });
            let mut r = div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(200.)).text_sm().text_color(hsla(0.0, 0.0, 1.0, 0.6)).child(key.clone()))
                .child(val_row);
            if let Some(c) = ctrl {
                r = r.child(c);
            }
            rows.push(r);
        }

        let mut events_col = div().flex().flex_col().gap_1();
        for e in &self.events {
            events_col = events_col.child(div().text_sm().text_color(hsla(0.0, 0.0, 1.0, 0.7)).child(e.clone()));
        }
        let mut frames_col = div().flex().flex_col().gap_1();
        for f in &self.frames {
            let ent = entity.clone();
            let path = f.clone();
            let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            frames_col = frames_col.child(
                div()
                    .text_sm()
                    .text_color(hsla(0.0, 0.0, 1.0, 0.7))
                    .on_mouse_down(MouseButton::Left, move |_e: &MouseDownEvent, _w: &mut Window, _cx: &mut App| {
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", "", &path.to_string_lossy().to_string()])
                            .spawn();
                    })
                    .child(name),
            );
        }
        let ent_key = entity.clone();
        div()
            .size_full()
            .bg(hsla(0.0, 0.0, 0.1, 1.0))
            .on_key_down(move |ev: &KeyDownEvent, _w: &mut Window, cx: &mut App| {
                let key = ev.keystroke.key.to_string();
                entity_key(ent_key.clone(), key, cx);
            })
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .child(div().text_xl().text_color(gpui::white()).child("AlbertBot — outils"))
            .child(div().text_sm().text_color(hsla(0.0, 0.0, 1.0, 0.5)).child(match self.note.is_empty() {
                false => format!("{} · {} · {}", self.cfg_path.display(), self.fresh, self.note),
                true => format!("{} · {}", self.cfg_path.display(), self.fresh),
            }))
            .child(div().text_sm().text_color(hsla(0.0, 0.0, 1.0, 0.4)).child("clic sur une valeur = édition · frappe = saisie · Entrée = ok"))
            .child(div().flex().flex_row().gap_2()
                .child(action_btn(entity.clone(), "Enregistrer", |t| t.save()))
                .child(action_btn(entity.clone(), "Rafraîchir", |t| t.refresh()))
                .child(action_btn(entity.clone(), "Envoyer (UDP)", |t| t.inject()))
                .child(action_btn(entity.clone(), "Relancer albertbot", |t| t.relaunch())))
            .child(div().flex().flex_col().gap_1().children(rows))
            .child(div().flex().flex_row().gap_3()
                .child(
                    div()
                        .flex().flex_col().gap_1()
                        .child(div().text_sm().text_color(hsla(0.0, 0.0, 1.0, 0.6)).child("Événements (25 derniers)"))
                        .child(scroll_box(640.0, 300.0, events_col)),
                )
                .child(
                    div()
                        .flex().flex_col().gap_1()
                        .child(div().text_sm().text_color(hsla(0.0, 0.0, 1.0, 0.6)).child("Frames dumpées (clic = ouvrir)"))
                        .child(scroll_box(320.0, 300.0, frames_col)),
                ))
            .into_any_element()
    }
}

impl Tools {
    fn rows_spec(&self, entity: Entity<Tools>) -> Vec<(String, String, Option<Div>)> {
        let cyc = |ent: Entity<Tools>, key: &'static str| action_btn(ent, "⟳", move |t| t.cycle(key));
        let minus = |ent: Entity<Tools>, key: &'static str, d: f64| {
            action_btn(ent, "−", move |t| t.bump(key, d))
        };
        let plus = |ent: Entity<Tools>, key: &'static str, d: f64| {
            action_btn(ent, "+", move |t| t.bump(key, d))
        };
        let pair = |a: Div, b: Div| div().flex().flex_row().gap_1().child(a).child(b);
        vec![
            (
                "brain.effort".into(),
                self.cfg.brain_effort.clone(),
                Some(cyc(entity.clone(), "brain.effort")),
            ),
            ("brain.model".into(), self.cfg.brain_model.clone(), None),
            ("brain.base_url".into(), self.cfg.brain_base_url.clone(), None),
            (
                "hud.corner".into(),
                self.cfg.hud_corner.clone(),
                Some(cyc(entity.clone(), "hud.corner")),
            ),
            (
                "agent.max_tool_iters".into(),
                self.cfg.max_tool_iters.to_string(),
                Some(pair(
                    minus(entity.clone(), "agent.max_tool_iters", 1.0),
                    plus(entity.clone(), "agent.max_tool_iters", 1.0),
                )),
            ),
            (
                "agent.action_gap_ms".into(),
                self.cfg.action_gap_ms.to_string(),
                Some(pair(
                    minus(entity.clone(), "agent.action_gap_ms", 10.0),
                    plus(entity.clone(), "agent.action_gap_ms", 10.0),
                )),
            ),
            ("agent.dump_frames".into(), self.cfg.dump_frames.clone(), None),
            (
                "audio.preroll_s".into(),
                format!("{:.2}", self.cfg.preroll_s),
                Some(pair(
                    minus(entity.clone(), "audio.preroll_s", 0.02),
                    plus(entity.clone(), "audio.preroll_s", 0.02),
                )),
            ),
            ("injecter".into(), self.inject_text.clone(), None),
        ]
    }
}

fn entity_key(entity: Entity<Tools>, key: String, cx: &mut App) {
    entity.update(cx, |this, cx| {
        this.on_key(&key);
        cx.notify();
    });
}

impl Tools {
    fn new(cfg_path: PathBuf) -> Self {
        let mut t = Self {
            cfg: config::get(),
            cfg_path,
            edit_key: None,
            inject_text: String::new(),
            events: Vec::new(),
            frames: Vec::new(),
            note: String::new(),
            fresh: String::new(),
        };
        t.refresh();
        t
    }
}

fn spawn_bridge(
    window: &mut Window,
    cx: &mut App,
    tools: Entity<Tools>,
    rx: std::sync::mpsc::Receiver<(Vec<String>, Vec<PathBuf>, String)>,
) {
    window.spawn(cx, async move |cx| {
        loop {
            Timer::after(Duration::from_millis(500)).await;
            while let Ok((events, frames, fresh)) = rx.try_recv() {
                let tools = tools.clone();
                let _ = cx.update(move |_w, app| {
                    tools.update(app, |t, cx| {
                        t.events = events;
                        t.frames = frames;
                        t.fresh = fresh;
                        cx.notify();
                    });
                });
            }
        }
    });
}

fn main() {
    let cfg_path = match std::env::var("ALBERTBOT_CONFIG") {
        Ok(p) => PathBuf::from(p),
        Err(_) => repo_root().join("albertbot.toml"),
    };
    config::init(Some(&cfg_path));
    // auto-refresh : thread de snapshot chaque seconde, pont gpui comme le HUD
    let (tx, rx) = std::sync::mpsc::channel::<(Vec<String>, Vec<PathBuf>, String)>();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let _ = tx.send(snapshot(&config::get().dump_frames));
    });
    let rx_arc = std::sync::Arc::new(std::sync::Mutex::new(Some(rx)));
    Application::new().run(move |cx: &mut App| {
        let bounds = Bounds {
            origin: point(px(160.0), px(60.0)),
            size: size(px(1020.0), px(1300.0)),
        };
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                focus: true,
                show: true,
                kind: WindowKind::Normal,
                is_resizable: true,
                ..Default::default()
            },
            move |window, cx| {
                let tools = cx.new(|_| Tools::new(cfg_path.clone()));
                if let Ok(mut g) = rx_arc.lock() {
                    if let Some(r) = g.take() {
                        spawn_bridge(window, cx, tools.clone(), r);
                    }
                }
                tools
            },
        );
    });
}
