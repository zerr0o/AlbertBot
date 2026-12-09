//! Computer use (phase 2) — portage condensé de PrimeAgentGUI (spikes/p2/port-spec.md).
//! Bail mono-détenteur : seul AlbertBot pilote le bureau. Latch stop + générations
//! de frames + inputs taggés + relâchement ciblé. Garde-fous T0/T1/T2 (perms) et
//! hotkey d'urgence viennent aux étapes C/E — voir port-spec.
//! ponytail: capture synchronisée à la demande (DesktopDup créé par appel, ~50-100 ms
//! de setup device) — si trop lent en phase 2, thread dédié avec duplication persistante.
pub mod capture;
pub mod frames;
pub mod input;
pub mod lease;
pub mod nudge;
pub mod windows;

use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub use frames::{Frame, FrameMeta, Rect};
pub use input::Button;

use frames::{FrameStore, to_physical};
use input::InputSession;
use lease::Lease;

/// Scope de capture : sortie complète (option : région locale) ou fenêtre.
#[derive(Clone, Debug)]
pub enum ObserveScope {
    Fullscreen {
        output: Option<u32>,
        region: Option<(u32, u32, u32, u32)>,
        max_width: u32,
    },
    Window {
        hwnd: i64,
        max_width: u32,
    },
}

/// Action normalisée (coords 0-1000 décision D2, converties en px physiques).
#[derive(Clone, Debug)]
pub enum Action {
    Click { x: f64, y: f64, button: Button },
    DoubleClick { x: f64, y: f64, button: Button },
    Move { x: f64, y: f64 },
    Drag { x: f64, y: f64, path: Vec<(f64, f64)>, button: Button },
    Scroll { delta_x: i32, delta_y: i32 },
    KeyPress { keys: Vec<String> },
    Type { text: String },
    Wait { ms: u32 },
}

pub struct ActOutcome {
    pub executed: usize,
    pub stopped_early: bool,
}

/// Intervalle minimal entre deux actions d'un même act (demande utilisateur
/// 09/12/2026) : les UI ont besoin de temps pour réagir à un clic/touche — sinon
/// le re-observe suivant capture un écran pas encore à jour. Pour les délais plus
/// longs (chargement de page), le modèle a l'action wait explicite (1-5000 ms).


pub struct Desktop {
    lease: Lease,
    frames: Mutex<FrameStore>,
    input: Mutex<InputSession>,
    nudge: Option<nudge::Nudge>,
}

/// Sortie par défaut de computer_observe : celle qui contient la fenêtre au
/// premier plan (c'est là que vit la cible), sinon le moniteur primaire (celui
/// qui contient (0,0)), sinon la première sortie attachée. Multi-écran : sans
/// ça le modèle regardait un mauvais moniteur — YouTube à gauche, capture au
/// centre (vu 09/12/2026).
fn default_output() -> u32 {
    if let Some(hwnd) = windows::foreground_hwnd() {
        if let Some(r) = windows::window_rect(hwnd) {
            if let Ok(o) = capture::output_containing(r.x + r.w / 2, r.y + r.h / 2) {
                return o;
            }
        }
    }
    let outs = capture::list_outputs().unwrap_or_default();
    if let Some(o) = outs.iter().find(|o| {
        o.attached && o.left <= 0 && o.right > 0 && o.top <= 0 && o.bottom > 0
    }) {
        return o.output_index;
    }
    outs.iter()
        .find(|o| o.attached)
        .map(|o| o.output_index)
        .unwrap_or(0)
}

impl Desktop {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            lease: Lease::new(),
            frames: Mutex::new(FrameStore::new()),
            input: Mutex::new(InputSession::new()),
            nudge: nudge::Nudge::spawn(),
        })
    }

    pub fn lease(&self) -> &Lease {
        &self.lease
    }

    /// computer_windows focus — danse AttachThreadInput + invalidation des frames
    /// (règle référence : le focus change le premier plan → les frames capturées
    /// avant sont périmées).
    pub fn focus_window(&self, hwnd: i64) -> Result<()> {
        self.lease.touch();
        let frame_gen = self.lease.frame_generation();
        self.lease
            .check_mutating(frame_gen)
            .map_err(|code| anyhow::anyhow!("{code} : focus sur génération périmée"))?;
        windows::focus_window(hwnd).map_err(|e| anyhow::anyhow!("{e}"))?;
        self.frames.lock().expect("frames mutex").invalidate_all();
        self.lease.bump_frame_generation();
        Ok(())
    }

    /// computer_status — lecture seule, jamais de pixels ni d'input.
    pub fn status(&self) -> Value {
        let frames = self.frames.lock().expect("frames mutex");
        let mut wins = windows::list_windows().unwrap_or_default();
        wins.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        json!({
            "enabled": self.lease.is_enabled(),
            "stop_latched": self.lease.is_latched(),
            "frame_generation": self.lease.frame_generation(),
            "idle_secs": (self.lease.idle_secs() * 10.0).round() / 10.0,
            "foreground_window": windows::foreground_hwnd(),
            "frames": frames.list_summary(),
            "windows": wins.iter().take(30).map(|w| json!({
                "hwnd": w.hwnd, "title": w.title.chars().take(80).collect::<String>(),
                "rect": [w.rect.x, w.rect.y, w.rect.w, w.rect.h], "minimized": w.minimized,
            })).collect::<Vec<_>>(),
            "limits": {
                "max_actions_per_act": 12, "max_text_chars": 2000, "max_keys_per_press": 8,
                "max_drag_points": 20, "scroll_ticks": 100, "max_image_px": capture::HARD_MAX_PX,
                "default_max_width": capture::DEFAULT_MAX_WIDTH, "max_frames_stored": 4,
            },
        })
    }

    /// computer_observe — capture + stockage borné ; renvoie la frame (jpeg/base64).
    pub fn observe(&self, scope: ObserveScope) -> Result<Frame> {
        self.lease.touch();
        let (output, region, max_width, window_id) = match scope {
            ObserveScope::Fullscreen { output, region, max_width } => {
                let out = match output {
                    Some(o) => o,
                    None => default_output(),
                };
                (out, region, max_width, None)
            }
            ObserveScope::Window { hwnd, max_width } => {
                let wr = windows::window_rect(hwnd)
                    .ok_or_else(|| anyhow::anyhow!("fenêtre {hwnd} : géométrie illisible"))?;
                let out = capture::output_containing(wr.x + wr.w / 2, wr.y + wr.h / 2)?;
                let outputs = capture::list_outputs()?;
                let o = outputs.iter().find(|o| o.output_index == out)
                    .ok_or_else(|| anyhow::anyhow!("sortie {out} introuvable"))?;
                // intersection fenêtre × sortie → région locale sortie
                let ix0 = wr.x.max(o.left);
                let iy0 = wr.y.max(o.top);
                let ix1 = (wr.x + wr.w).min(o.right);
                let iy1 = (wr.y + wr.h).min(o.bottom);
                if ix1 <= ix0 || iy1 <= iy0 {
                    bail!("fenêtre {hwnd} hors de la sortie {out}");
                }
                let region = (
                    (ix0 - o.left) as u32,
                    (iy0 - o.top) as u32,
                    (ix1 - ix0) as u32,
                    (iy1 - iy0) as u32,
                );
                (out, Some(region), max_width, Some(hwnd))
            }
        };
        let cap = capture::capture_output(output, region, max_width, self.nudge.as_ref())?;
        let frame_gen = self.lease.frame_generation();
        let foreground = windows::foreground_hwnd();
        let mut store = self.frames.lock().expect("frames mutex");
        let frame = store.put(
            frame_gen, cap.width, cap.height, cap.bounds, window_id, foreground, cap.jpeg, cap.base64,
        );
        // Debug : ALBERTBOT_DUMP_FRAMES=<dir> sauve chaque frame observée en JPEG
        // (analyse de grounding des tests automatisés).
        let dump_dir = std::env::var("ALBERTBOT_DUMP_FRAMES")
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                let c = crate::config::get().dump_frames;
                (!c.is_empty()).then_some(c)
            });
        if let Some(dir) = dump_dir {
            let name = match window_id {
                Some(w) => format!("f{gen}_win{w}.jpg", gen = frame_gen, w = window_id.unwrap()),
                None => format!("f{gen}_out{o}.jpg", gen = frame_gen, o = output),
            };
            if std::fs::create_dir_all(&dir).is_ok() {
                let _ = std::fs::write(std::path::Path::new(&dir).join(name), &frame.jpeg);
            }
        }
        Ok(frame)
    }

    /// computer_act — validation frame + latch + attendus, conversion coordonnées,
    /// exécution séquentielle, invalidation des frames après coup (règle référence).
    pub fn act(&self, frame_id: &str, actions: Vec<Action>) -> Result<ActOutcome> {
        self.lease.touch();
        if actions.is_empty() || actions.len() > 12 {
            bail!("INVALID : 1 à 12 actions par act");
        }
        // frame + génération courante
        let (frame_meta, frame_win_rect) = {
            let store = self.frames.lock().expect("frames mutex");
            let f = store
                .get(frame_id)
                .ok_or_else(|| anyhow::anyhow!("STALE_FRAME : {frame_id} inconnue ou invalidée"))?;
            let win_rect = f.meta.window_id.and_then(windows::window_rect);
            (f.meta.clone(), win_rect)
        };
        let generation = frame_meta.generation;
        self.lease.check_mutating(generation).map_err(|code| {
            anyhow::anyhow!("{code} : commande mutante sur génération périmée")
        })?;
        let needs_foreground = actions
            .iter()
            .any(|a| matches!(a, Action::KeyPress { .. } | Action::Type { .. }));
        windows::validate_expected(
            frame_meta.window_id,
            frame_win_rect,
            frame_meta.foreground_window_id,
            needs_foreground,
        )
        .map_err(|code| anyhow::anyhow!("{code} : expectedFrame non satisfait"))?;

        let mut inp = self.input.lock().expect("input mutex");
        let stop = || self.lease.is_latched();
        let mut executed = 0usize;
        let mut stopped_early = false;
        for (idx, action) in actions.iter().enumerate() {
            if stop() {
                stopped_early = true;
                break;
            }
            if idx > 0 {
                std::thread::sleep(std::time::Duration::from_millis(
                    crate::config::get().action_gap_ms
                ));
            }
            match action {
                Action::Click { x, y, button } => {
                    let (px, py) = to_physical(*x, *y, &frame_meta);
                    inp.click(px, py, *button)?;
                }
                Action::DoubleClick { x, y, button } => {
                    let (px, py) = to_physical(*x, *y, &frame_meta);
                    inp.double_click(px, py, *button)?;
                }
                Action::Move { x, y } => {
                    let (px, py) = to_physical(*x, *y, &frame_meta);
                    inp.move_to(px, py)?;
                }
                Action::Drag { x, y, path, button } => {
                    if path.len() > 20 {
                        bail!("INVALID : drag > 20 points");
                    }
                    let (px, py) = to_physical(*x, *y, &frame_meta);
                    let phys: Vec<(i32, i32)> = path
                        .iter()
                        .map(|(a, b)| to_physical(*a, *b, &frame_meta))
                        .collect();
                    inp.drag(px, py, &phys, *button)?;
                }
                Action::Scroll { delta_x, delta_y } => {
                    inp.scroll(*delta_x, *delta_y)?;
                }
                Action::KeyPress { keys } => {
                    if keys.len() > 8 {
                        bail!("INVALID : keypress > 8 touches");
                    }
                    let mut vks = Vec::with_capacity(keys.len());
                    for k in keys {
                        if k.chars().count() > 32 {
                            bail!("INVALID : nom de touche > 32 caractères");
                        }
                        let vk = input::name_to_vk(k)
                            .ok_or_else(|| anyhow::anyhow!("INVALID : touche inconnue {k:?}"))?;
                        vks.push(vk);
                    }
                    inp.key_press(&vks)?;
                }
                Action::Type { text } => {
                    inp.type_text(text, &stop)?;
                }
                Action::Wait { ms } => {
                    if !(1..=5000).contains(ms) {
                        bail!("INVALID : wait hors 1-5000 ms");
                    }
                    inp.wait(*ms, &stop)?;
                }
            }
            executed += 1;
        }
        // Règle référence : après act, TOUTES les frames sont invalidées.
        drop(inp);
        self.frames.lock().expect("frames mutex").invalidate_all();
        self.lease.bump_frame_generation();
        Ok(ActOutcome { executed, stopped_early })
    }

    /// Latch d'arrêt + relâchement immédiat des inputs tenus.
    pub fn stop(&self, reason: &str) {
        self.lease.stop();
        self.input.lock().expect("input mutex").release_held();
        self.frames.lock().expect("frames mutex").invalidate_all();
        eprintln!("[desktop] STOP ({reason})");
    }

    /// computer_release — idempotent, best-effort ; fin de tour.
    pub fn release(&self) {
        self.input.lock().expect("input mutex").release_held();
        self.frames.lock().expect("frames mutex").invalidate_all();
        self.lease.touch();
    }
}
