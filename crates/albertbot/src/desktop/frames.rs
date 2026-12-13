//! Capture d'écran observée par le modèle, et conversion de ses coordonnées
//! normalisées (0-1000 sur la capture) en pixels physiques.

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
    /// Dimensions de l'image envoyée au modèle.
    pub width: u32,
    pub height: u32,
    /// Rectangle physique couvert, dans le repère du bureau (origine négative possible).
    pub bounds: Rect,
    /// Fenêtre capturée, si la capture visait une fenêtre.
    pub window_id: Option<i64>,
    /// Géométrie réelle au moment de la capture, avant rognage.
    pub window_rect: Option<Rect>,
    /// Fenêtre au premier plan au moment de la capture.
    pub foreground_window_id: Option<i64>,
}

/// Les pixels ne restent qu'en mémoire.
#[derive(Clone)]
pub struct Frame {
    pub meta: FrameMeta,
    pub jpeg: Vec<u8>,
    pub base64: String,
}

/// Coordonnées 0-1000 → pixel physique, borné au rectangle capturé.
pub fn to_physical(x_norm: f64, y_norm: f64, meta: &FrameMeta) -> (i32, i32) {
    let b = meta.bounds;
    let x = b.x as f64 + (x_norm / 1000.0) * b.w as f64;
    let y = b.y as f64 + (y_norm / 1000.0) * b.h as f64;
    ((x.round() as i32).clamp(b.x, b.x + b.w - 1), (y.round() as i32).clamp(b.y, b.y + b.h - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_coordinates_map_into_the_captured_rectangle() {
        let meta = FrameMeta {
            frame_id: "f1".into(),
            width: 1280,
            height: 640,
            bounds: Rect { x: -2000, y: 100, w: 2000, h: 1000 },
            window_id: None,
            window_rect: None,
            foreground_window_id: None,
        };
        assert_eq!(to_physical(0.0, 0.0, &meta), (-2000, 100));
        assert_eq!(to_physical(500.0, 500.0, &meta), (-1000, 600));
        // Le bord 1000 reste dans le rectangle.
        assert_eq!(to_physical(1000.0, 1000.0, &meta), (-1, 1099));
    }
}
