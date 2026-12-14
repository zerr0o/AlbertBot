//! Pilotage de l'ordinateur : capture d'écran, souris, clavier, fenêtres.
//! Le modèle agit sur la dernière capture : toute action ou tout changement de
//! premier plan la périme, et il doit reobserver.
//! ponytail: la duplication DXGI est recréée à chaque capture (50 à 100 ms) ;
//! la garder ouverte sur un thread dédié si les captures deviennent le goulot.
pub mod capture;
pub mod dxgi;
pub mod frames;
pub mod input;
pub mod nudge;
pub mod overlay;
pub(crate) mod selection;
pub mod windows;

use anyhow::{bail, Result};
use std::sync::{Arc, Mutex};

pub use frames::{Frame, FrameMeta, Rect};
pub use input::Button;

use frames::to_physical;
use input::InputSession;

/// Action demandée par le modèle ; coordonnées 0-1000 sur la capture.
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

#[derive(Debug)]
pub struct ActOutcome {
    /// Actions terminées. Si le lot s'arrête, l'action suivante a pu commencer.
    pub executed: usize,
    pub foreground_changed: bool,
}

/// Un changement de premier plan arrête le lot sans erreur : rien n'est
/// rejoué ni tapé dans la nouvelle fenêtre. L'annulation reste une erreur.
fn run_batch(len: usize, cancelled: &dyn Fn() -> bool, moved: &dyn Fn() -> bool,
    mut step: impl FnMut(usize, &dyn Fn() -> bool) -> Result<()>) -> Result<ActOutcome> {
    let stop = || cancelled() || moved();
    for idx in 0..len {
        if let Err(e) = step(idx, &stop) {
            if cancelled() || !moved() { return Err(e); }
            return Ok(ActOutcome { executed: idx, foreground_changed: true });
        }
    }
    Ok(ActOutcome { executed: len, foreground_changed: false })
}

impl Action {
    fn is_click(&self) -> bool {
        matches!(self, Action::Click { .. } | Action::DoubleClick { .. })
    }
    fn is_keyboard(&self) -> bool {
        matches!(self, Action::KeyPress { .. } | Action::Type { .. })
    }
}

/// Pause avant une action. Une interface a besoin de temps pour réagir à
/// l'action précédente. Après un clic, le champ visé doit avoir pris le focus
/// avant la première touche, sinon le début du texte est perdu (« ttps://… »).
fn gap_before(prev: &Action, next: &Action, cfg: &crate::config::Agent) -> u64 {
    if prev.is_click() && next.is_keyboard() {
        cfg.action_gap_ms.max(cfg.focus_settle_ms)
    } else {
        cfg.action_gap_ms
    }
}

/// Les tâches de frappe et de pilotage se sérialisent entre elles, jamais
/// avec la boucle PTT. Chaque lot relâche lui-même ses touches à la sortie.
fn try_lift(input: &Mutex<()>, keys: &[u16]) -> bool {
    let Ok(_slot) = input.try_lock() else { return false };
    InputSession::new().lift(keys);
    true
}

pub struct Desktop {
    /// Dernière capture, tant qu'elle est valide, et numéro de la prochaine.
    frame: Mutex<(Option<FrameMeta>, u64)>,
    input: Mutex<()>,
    nudge: Option<nudge::Nudge>,
    overlay: overlay::Overlay,
}

/// Écran capturé par défaut : celui qui contient la fenêtre au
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

/// Les identifiants de capture repartent de f1 au démarrage. Même en cas
/// de collision temporelle, ne jamais remplacer un fichier du dossier choisi.
fn export_image(dir: &std::path::Path, stamp: i64, id: &str, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let mut file = std::fs::File::create_new(dir.join(format!("{stamp}-{id}.jpg")))?;
    file.write_all(data)
}

impl Desktop {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            frame: Mutex::new((None, 0)),
            input: Mutex::new(()),
            nudge: nudge::Nudge::spawn(),
            overlay: overlay::Overlay::spawn(),
        })
    }

    /// Sans fil de fenêtre, capture ni entrée Windows. Seul `release` est exercé.
    #[cfg(test)]
    pub(crate) fn simulated() -> Arc<Self> {
        Arc::new(Self {
            frame: Mutex::new((None, 0)),
            input: Mutex::new(()),
            nudge: None,
            overlay: Default::default(),
        })
    }

    /// Seule la dernière capture encore valide peut servir à agir.
    pub fn frame_meta(&self) -> Option<FrameMeta> {
        self.frame.lock().expect("frame").0.clone()
    }

    fn invalidate_frame(&self) {
        self.frame.lock().expect("frame").0 = None;
    }

    /// Met une fenêtre au premier plan ; la capture en cours est périmée.
    pub fn focus_window(&self, hwnd: i64, stop: &dyn Fn() -> bool) -> Result<()> {
        self.invalidate_frame();
        windows::focus_window(hwnd, stop).map_err(|e| anyhow::anyhow!("{e}"))
    }

    /// Capture en mémoire uniquement, sans ticket d’action ni export de diagnostic.
    pub(crate) fn grab_client(&self, focus: windows::Focus, stop: &dyn Fn() -> bool) -> Option<String> {
        let clear = || !stop() && overlay::clear_for_capture(focus, self.nudge.as_ref().map(nudge::Nudge::hwnd));
        if !clear() { return None; }
        let image = self.grab(Some(focus.client), stop).ok()?;
        (image.bounds == focus.client && clear()).then_some(image.base64)
    }

    fn grab(&self, area: Option<Rect>, stop: &dyn Fn() -> bool) -> Result<capture::CaptureResult> {
        let (output, region) = match area {
            None => (default_output(), None),
            Some(wr) => {
                let out = capture::output_containing(wr.x + wr.w / 2, wr.y + wr.h / 2)?;
                let outputs = capture::list_outputs()?;
                let o = outputs
                    .iter()
                    .find(|o| o.output_index == out)
                    .ok_or_else(|| anyhow::anyhow!("sortie {out} introuvable"))?;
                // Partie de la fenêtre visible sur cet écran, en coordonnées de l'écran.
                let (x0, y0) = (wr.x.max(o.left), wr.y.max(o.top));
                let (x1, y1) = ((wr.x + wr.w).min(o.right), (wr.y + wr.h).min(o.bottom));
                if x1 <= x0 || y1 <= y0 {
                    bail!("fenêtre hors de la sortie {out}");
                }
                (out, Some(((x0 - o.left) as u32, (y0 - o.top) as u32, (x1 - x0) as u32, (y1 - y0) as u32)))
            }
        };
        if stop() { bail!("STOPPED"); }
        capture::capture_output(output, region, capture::DEFAULT_MAX_WIDTH, self.nudge.as_ref())
    }

    /// Capture une fenêtre, ou sans `window` l'écran de la fenêtre au premier plan.
    pub fn observe(&self, window: Option<i64>, stop: &dyn Fn() -> bool) -> Result<Frame> {
        if stop() { bail!("STOPPED"); }
        self.invalidate_frame();
        let window_rect = window.map(|id| windows::window_rect(id)
            .ok_or_else(|| anyhow::anyhow!("fenêtre {id} : géométrie illisible"))).transpose()?;
        let cap = self.grab(window_rect, stop)?;
        let mut slot = self.frame.lock().expect("frame");
        // La capture native peut finir après Échap ou une révocation. Dans ce
        // cas, ne rien réinstaller dans le slot et ne rien exporter.
        if stop() || window.is_some_and(|id| windows::window_rect(id) != window_rect) {
            bail!("STOPPED");
        }
        slot.1 += 1;
        let meta = FrameMeta {
            frame_id: format!("f{}", slot.1),
            width: cap.width,
            height: cap.height,
            bounds: cap.bounds,
            window_id: window,
            window_rect,
            foreground_window_id: windows::foreground_hwnd(),
        };
        slot.0 = Some(meta.clone());
        drop(slot);
        let cfg = crate::config::get();
        let dump_dir = &cfg.agent.dump_frames;
        if cfg.agent.keep_history && cfg.agent.keep_images && !dump_dir.is_empty() && !stop() {
            let _ = export_image(std::path::Path::new(dump_dir), chrono::Utc::now().timestamp_micros(), &meta.frame_id, &cap.jpeg);
        }
        Ok(Frame { meta, jpeg: cap.jpeg, base64: cap.base64 })
    }

    /// Exécute des actions sur la capture `frame_id`, qui doit être la dernière.
    /// `cancelled` (Échap, nouvelle demande) interrompt la séquence entre deux
    /// actions, pendant une frappe et pendant une attente. Un changement de
    /// premier plan l'arrête aussi, sans erreur : voir `run_batch`.
    pub fn act(&self, frame_id: &str, actions: Vec<Action>, cancelled: &dyn Fn() -> bool) -> Result<ActOutcome> {
        if actions.is_empty() || actions.len() > 12 {
            bail!("INVALID : 1 à 12 actions par act");
        }
        // Consommer la capture dès la première tentative, même si le lot
        // s’arrête à mi-chemin. Ne jamais rejouer un préfixe déjà exécuté.
        let frame_meta = self.frame.lock().expect("frame").0
            .take_if(|m| m.frame_id == frame_id)
            .ok_or_else(|| anyhow::anyhow!("STALE_FRAME : {frame_id} n'est plus la dernière capture, reobserve"))?;
        let _slot = self.input.lock().expect("input mutex");
        let mut inp = InputSession::new();
        let moved = || windows::foreground_hwnd() != frame_meta.foreground_window_id;
        let cfg = &crate::config::get().agent;
        run_batch(actions.len(), cancelled, &moved, |idx, stop| {
            let action = &actions[idx];
            if idx > 0 {
                inp.wait(gap_before(&actions[idx - 1], action, cfg) as u32, stop)?;
            }
            if stop() { bail!("STOPPED"); }
            // La capture, et non le rectangle courant, sert de référence.
            windows::validate_expected(frame_meta.window_id, frame_meta.window_rect, frame_meta.foreground_window_id, true)
                .map_err(|code| anyhow::anyhow!("{code} : l'écran a changé depuis la capture, reobserve"))?;
            match action {
                Action::Click { x, y, button } => {
                    let (px, py) = to_physical(*x, *y, &frame_meta);
                    inp.click(px, py, *button, stop)?;
                }
                Action::DoubleClick { x, y, button } => {
                    let (px, py) = to_physical(*x, *y, &frame_meta);
                    inp.double_click(px, py, *button, stop)?;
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
                    inp.drag(px, py, &phys, *button, stop)?;
                }
                Action::Scroll { delta_x, delta_y } => {
                    inp.scroll(*delta_x, *delta_y, stop)?;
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
                    inp.type_text(text, cfg.type_delay_ms, stop)?;
                }
                Action::Wait { ms } => {
                    if !(1..=5000).contains(ms) {
                        bail!("INVALID : wait hors 1-5000 ms");
                    }
                    inp.wait(*ms, stop)?;
                }
            }
            Ok(())
        })
    }

    /// Le modèle prend la main : affiche la bordure orange jusqu'à `release`.
    pub fn engage(&self) {
        self.overlay.show();
    }

    /// Vérifier à chaque caractère que la dictée vise toujours la fenêtre initiale.
    pub(crate) fn type_dictation(&self, text: &str, char_delay_ms: u64, stopped: &dyn Fn() -> bool) -> Result<()> {
        let _slot = self.input.lock().expect("input mutex");
        InputSession::new().type_text(text, char_delay_ms, stopped)
    }

    /// Relâche pour Windows des touches que l'utilisateur tient encore.
    pub fn lift_keys(&self, vks: &[u16]) -> bool {
        try_lift(&self.input, vks)
    }

    /// Fin de tour ou annulation : ne jamais attendre la tâche de frappe
    /// depuis la boucle qui reçoit Échap. InputSession libère ses touches.
    pub fn release(&self) {
        self.overlay.hide();
        self.invalidate_frame();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_busy_input_batch_cannot_block_the_escape_listener() {
        // Aucun appel Windows : combinaison vide. Le verrou est occupé comme
        // pendant une longue attente de computer_act.
        let input = Mutex::new(());
        let batch = input.lock().unwrap();
        assert!(!try_lift(&input, &[]));
        drop(batch);
        assert!(try_lift(&input, &[]));
        let mut session = InputSession::new();
        // Le test d’arrêt précède la première attente et la première frappe.
        assert!(session.wait(5000, &|| true).is_err());
    }

    #[test]
    fn diagnostic_export_never_overwrites_an_existing_file() {
        let stamp = chrono::Utc::now().timestamp_micros();
        let dir = std::env::temp_dir().join(format!("albert-export-{}-{stamp}", std::process::id()));
        export_image(&dir, stamp, "f1", b"first").unwrap();
        assert_eq!(export_image(&dir, stamp, "f1", b"second").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(dir.join(format!("{stamp}-f1.jpg"))).unwrap(), b"first");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Win+R, wait 800, type, Enter : le lot s'arrête sans erreur dès que la
    /// boîte Exécuter prend le premier plan. Le texte et Enter ne partent jamais.
    #[test]
    fn a_foreground_change_stops_the_batch_without_typing_the_rest() {
        use std::cell::Cell;
        let moved = Cell::new(false);
        let steps = Cell::new(0);
        let out = run_batch(4, &|| false, &|| moved.get(), |idx, stop| {
            if idx > 0 { InputSession::new().wait(800, stop)?; }
            steps.set(steps.get() + 1);
            moved.set(true); // la première touche ouvre une autre fenêtre
            Ok(())
        }).unwrap();
        assert_eq!((out.executed, out.foreground_changed, steps.get()), (1, true, 1));
        // Sans changement, le lot va jusqu'au bout.
        let out = run_batch(4, &|| false, &|| false, |_, _| Ok(())).unwrap();
        assert_eq!((out.executed, out.foreground_changed), (4, false));
        // Échap reste une erreur, même si la fenêtre a aussi changé.
        assert!(run_batch(4, &|| true, &|| true, |_, stop| InputSession::new().wait(1, stop)).is_err());
        // Une autre erreur, sans changement de fenêtre, n'est pas masquée.
        assert!(run_batch(2, &|| false, &|| false, |_, _| bail!("INVALID")).is_err());
    }

    #[test]
    fn typing_after_a_click_waits_for_focus() {
        let cfg = crate::config::Agent { action_gap_ms: 150, focus_settle_ms: 350, ..Default::default() };
        let click = Action::Click { x: 0.0, y: 0.0, button: Button::Left };
        let typing = Action::Type { text: "https://www".into() };
        let key = Action::KeyPress { keys: vec!["enter".into()] };
        assert_eq!(gap_before(&click, &typing, &cfg), 350);
        assert_eq!(gap_before(&click, &key, &cfg), 350);
        assert_eq!(gap_before(&typing, &key, &cfg), 150);
        assert_eq!(gap_before(&click, &click, &cfg), 150);
    }

    /// Capture réelle, sans souris ni clavier :
    /// `cargo test --lib capture_live -- --ignored`.
    #[test]
    #[ignore = "capture l'écran de la machine"]
    fn capture_live() {
        let desktop = Desktop::new();
        std::thread::sleep(std::time::Duration::from_millis(300)); // le temps que la fenêtre d'appoint existe
        let first = desktop.observe(None, &|| false).unwrap();
        assert!(first.meta.width <= capture::DEFAULT_MAX_WIDTH && first.jpeg.len() > 1000);
        let wait = || vec![Action::Wait { ms: 1 }];
        assert!(desktop.act("f999", wait(), &|| false).unwrap_err().to_string().contains("STALE_FRAME"));
        assert_eq!(desktop.act(&first.meta.frame_id, wait(), &|| false).unwrap().executed, 1);
        // Une action périme la capture.
        assert!(desktop.act(&first.meta.frame_id, wait(), &|| false).is_err());
        let second = desktop.observe(None, &|| false).unwrap();
        assert_ne!(first.meta.frame_id, second.meta.frame_id);
    }
}
