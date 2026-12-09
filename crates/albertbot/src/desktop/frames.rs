//! Store de frames borné (≤4) + conversion de coordonnées 0-1000 -> px physiques.
//! Règles de la référence (port-spec §2) : frameId `f{seq}` + generation, invalidation
//! après tout act, jamais d'upscale, coordonnées normalisées (décision D2 AlbertBot).
use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug)]
pub struct FrameMeta {
    pub frame_id: String,
    pub generation: u64,
    /// Dimensions de l'image émise (px, ≤ maxWidth).
    pub width: u32,
    pub height: u32,
    /// Rectangle physique couvert par la capture (repère bureau virtuel, origines négatives OK).
    pub bounds: Rect,
    /// bounds / image (échelle px physiques par px image).
    pub scale_x: f64,
    pub scale_y: f64,
    pub captured_at_ms: u128,
    pub window_id: Option<i64>,
    pub foreground_window_id: Option<i64>,
}

/// Une frame : pixels JPEG uniquement en RAM — JAMAIS loggés (port-spec §1).
#[derive(Clone)]
pub struct Frame {
    pub meta: FrameMeta,
    pub jpeg: Vec<u8>,
    pub base64: String,
}

pub struct FrameStore {
    frames: VecDeque<Frame>,
    seq: u64,
    max_frames: usize,
}

impl Default for FrameStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameStore {
    pub fn new() -> Self {
        Self {
            frames: VecDeque::new(),
            seq: 0,
            max_frames: 4,
        }
    }

    /// Stocke une frame (attribue f{seq}) ; borne le store à max_frames (FIFO).
    pub fn put(
        &mut self,
        generation: u64,
        width: u32,
        height: u32,
        bounds: Rect,
        window_id: Option<i64>,
        foreground_window_id: Option<i64>,
        jpeg: Vec<u8>,
        base64: String,
    ) -> Frame {
        self.seq += 1;
        let frame = Frame {
            meta: FrameMeta {
                frame_id: format!("f{}", self.seq),
                generation,
                width,
                height,
                bounds,
                scale_x: bounds.w as f64 / width as f64,
                scale_y: bounds.h as f64 / height as f64,
                captured_at_ms: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0),
                window_id,
                foreground_window_id,
            },
            jpeg,
            base64,
        };
        self.frames.push_back(frame);
        while self.frames.len() > self.max_frames {
            self.frames.pop_front();
        }
        // Clone ponctuel (~1 Mo par observe) : l'appelant reçoit la frame stockée.
        self.frames.back().cloned().expect("frame venant d'être poussée")
    }

    pub fn get(&self, frame_id: &str) -> Option<&Frame> {
        self.frames.iter().find(|f| f.meta.frame_id == frame_id)
    }

    /// Invalide toutes les frames (appelé après tout act, changement de focus, stop).
    pub fn invalidate_all(&mut self) {
        self.frames.clear();
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Liste compacte pour computer_status.
    pub fn list_summary(&self) -> Vec<String> {
        self.frames
            .iter()
            .map(|f| {
                format!(
                    "{} ({}x{} @ ({},{}), gen {})",
                    f.meta.frame_id, f.meta.width, f.meta.height, f.meta.bounds.x, f.meta.bounds.y,
                    f.meta.generation
                )
            })
            .collect()
    }
}

/// Conversion coordonnées normalisées 0-1000 -> px physiques dans bounds (clamp bounds-1).
pub fn to_physical(x_norm: f64, y_norm: f64, meta: &FrameMeta) -> (i32, i32) {
    let x = meta.bounds.x as f64 + (x_norm / 1000.0) * meta.bounds.w as f64;
    let y = meta.bounds.y as f64 + (y_norm / 1000.0) * meta.bounds.h as f64;
    let xi = (x.round() as i32).clamp(meta.bounds.x, meta.bounds.x + meta.bounds.w - 1);
    let yi = (y.round() as i32).clamp(meta.bounds.y, meta.bounds.y + meta.bounds.h - 1);
    (xi, yi)
}
