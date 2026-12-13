// TestAppContext uniquement. Un point par glyphe dans la scène après masque et opacité.
#[cfg(feature="test-support")]
thread_local! {
    static TEST_TEXT: std::cell::RefCell<Option<Vec<(String, Bounds<Pixels>)>>> = Default::default();
    static TEST_FRAMES: std::cell::RefCell<Vec<Vec<(f32, f32, char)>>> = Default::default();
}
#[cfg(feature="test-support")]
impl Window {
    pub(crate) fn trace_test_text(bounds: Bounds<Pixels>, text: &str) {
        TEST_TEXT.with(|slot| {
            if let Some(labels) = slot.borrow_mut().as_mut() {
                labels.push((text.to_owned(), bounds));
            }
        });
    }
    /// Observer une seule trame, sans conserver les textes des autres parcours.
    pub fn test_text(record: bool) -> Vec<(String, Bounds<Pixels>)> {
        TEST_TEXT.with(|slot| slot.replace(record.then(Vec::new)).unwrap_or_default())
    }
    fn trace_glyphs(&self) {
        let scale = self.scale_factor();
        let marks = self.rendered_frame.scene.monochrome_sprites.iter().filter_map(|s| {
            if s.tile.padding == 0 || s.color.a <= 0. || !s.bounds.intersects(&s.content_mask.bounds) { return None; }
            let p = s.bounds.origin;
            Some(((p.x.0 + 0.5) / scale, (p.y.0 + 0.5) / scale, char::from_u32(s.tile.padding)?))
        }).collect();
        TEST_FRAMES.with(|f| f.borrow_mut().push(marks));
    }
    /// TestWindow ignore on_request_frame. Déclencher les mêmes rappels seulement
    /// après observation de la scène, sans provoquer de dessin supplémentaire.
    pub fn test_next_frame(&mut self, cx: &mut App) {
        for callback in self.next_frame_callbacks.take() { callback(self, cx); }
    }
    /// Drain all scenes since the previous test observation, no redraw.
    pub fn take_test_frames() -> Vec<Vec<(f32, f32, char)>> {
        TEST_FRAMES.with(|f| std::mem::take(&mut *f.borrow_mut()))
    }
}
