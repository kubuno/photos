//! `PhotoView` - the picture of the photo viewer, a host control of the shared renderer.
//!
//! It shows the one photo the viewer is on: a "loading" line while the preview downloads, the picture fitted inside
//! its box (the whole photo, never cropped, centred on black), or a short note when there is no picture to show. Only
//! one decoded preview is ever held (at most [`crate::imaging::MAX_DECODE_PIXELS`] pixels); it is replaced when the
//! viewer moves to another photo and dropped when the viewer closes.

use std::cell::{Cell, RefCell};

use kubuno_mobile_render::tiny_skia::Pixmap;
use kubuno_mobile_render::{HostCanvas, HostControl, HostElement, HostRect, Rgba};

/// What the viewer's picture box shows.
#[derive(Debug)]
pub enum Preview {
    /// Nothing (the viewer is closed).
    Empty,
    /// The preview is being downloaded.
    Loading,
    /// The decoded preview.
    Image(Pixmap),
    /// Why there is no picture.
    Note(String),
}

thread_local! {
    static PREVIEW: RefCell<Preview> = const { RefCell::new(Preview::Empty) };
    static VERSION: Cell<u64> = const { Cell::new(0) };
}

fn set(preview: Preview) {
    PREVIEW.with(|p| *p.borrow_mut() = preview);
    VERSION.with(|v| v.set(v.get().wrapping_add(1)));
}

/// Show the "loading" line (the previous picture, if any, is dropped).
pub fn show_loading() {
    set(Preview::Loading);
}

/// Show a decoded preview.
pub fn show_image(image: Pixmap) {
    set(Preview::Image(image));
}

/// Show a note instead of a picture.
pub fn show_note(note: impl Into<String>) {
    set(Preview::Note(note.into()));
}

/// Show nothing and release the picture.
pub fn clear() {
    set(Preview::Empty);
}

/// A short description of what the box holds, for tests and logs.
#[cfg(test)]
pub fn state_name() -> &'static str {
    PREVIEW.with(|p| match &*p.borrow() {
        Preview::Empty => "empty",
        Preview::Loading => "loading",
        Preview::Image(_) => "image",
        Preview::Note(_) => "note",
    })
}

/// The scale and the top-left corner at which an `iw` x `ih` picture is drawn to fit, centred, inside the `w` x `h` box
/// at `(x, y)`. The whole picture shows (contain), and a small one is not enlarged beyond 2x.
pub fn fit_contain(iw: f32, ih: f32, x: f32, y: f32, w: f32, h: f32) -> Option<(f32, f32, f32)> {
    if iw <= 0.0 || ih <= 0.0 || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let scale = (w / iw).min(h / ih).min(2.0);
    Some((scale, x + (w - iw * scale) / 2.0, y + (h - ih * scale) / 2.0))
}

/// The `PhotoView` element: `<PhotoView Dock="Fill"/>`.
pub struct PhotoView;

impl HostControl for PhotoView {
    fn paint(&self, canvas: &mut HostCanvas<'_, '_>, _el: &HostElement<'_>, rect: HostRect) {
        canvas.fill_rect(rect.x, rect.y, rect.x + rect.w, rect.y + rect.h, 0.0, Rgba::rgb(0, 0, 0));
        PREVIEW.with(|p| match &*p.borrow() {
            Preview::Image(image) => {
                if let Some((scale, sx, sy)) =
                    fit_contain(image.width() as f32, image.height() as f32, rect.x, rect.y, rect.w, rect.h)
                {
                    canvas.draw_image(image, sx, sy, scale);
                }
            }
            Preview::Loading => centred_line(canvas, rect, "Chargement…"),
            Preview::Note(note) => centred_line(canvas, rect, note),
            Preview::Empty => {}
        });
    }

    fn version(&self) -> u64 {
        VERSION.with(Cell::get)
    }
}

/// One line of light text centred in the box (nothing when no font is loaded).
fn centred_line(canvas: &mut HostCanvas<'_, '_>, rect: HostRect, text: &str) {
    if !canvas.has_font() {
        return;
    }
    let px = 15.0 * canvas.dpr();
    let width = canvas.text_width(text, px, false);
    canvas.draw_text(text, rect.x + (rect.w - width) / 2.0, rect.y + rect.h / 2.0 + px * 0.35, px, Rgba::rgb(0xC8, 0xC8, 0xC8), false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_inside_its_box_centred() {
        // A landscape picture in a tall box: limited by the width, centred vertically.
        let (scale, x, y) = fit_contain(1200.0, 800.0, 0.0, 100.0, 1080.0, 1500.0).expect("fit");
        assert!((scale - 0.9).abs() < 1e-6);
        assert!((x - 0.0).abs() < 1e-3);
        assert!((y - (100.0 + (1500.0 - 720.0) / 2.0)).abs() < 1e-3);
        // A portrait picture in a wide box: limited by the height.
        let (scale, x, _) = fit_contain(600.0, 1200.0, 0.0, 0.0, 1000.0, 600.0).expect("fit");
        assert!((scale - 0.5).abs() < 1e-6);
        assert!((x - 350.0).abs() < 1e-3);
        // A tiny picture is not blown up more than twice.
        let (scale, _, _) = fit_contain(100.0, 100.0, 0.0, 0.0, 1000.0, 1000.0).expect("fit");
        assert!((scale - 2.0).abs() < 1e-6);
        assert!(fit_contain(0.0, 100.0, 0.0, 0.0, 10.0, 10.0).is_none());
        assert!(fit_contain(100.0, 100.0, 0.0, 0.0, 0.0, 10.0).is_none());
    }

    #[test]
    fn the_box_holds_one_state_at_a_time_and_bumps_its_version() {
        let v0 = PhotoView.version();
        show_loading();
        assert_eq!(state_name(), "loading");
        show_image(Pixmap::new(4, 4).expect("pixmap"));
        assert_eq!(state_name(), "image");
        show_note("Aperçu indisponible");
        assert_eq!(state_name(), "note");
        clear();
        assert_eq!(state_name(), "empty");
        assert_eq!(PhotoView.version(), v0.wrapping_add(4), "every change asks for a repaint");
    }
}
