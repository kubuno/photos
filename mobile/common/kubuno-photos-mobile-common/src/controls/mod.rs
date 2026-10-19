//! The app's own controls, host controls of the shared renderer (`kubuno_mobile_render::HostControl`).
//!
//! The renderer draws only the images an app embeds (`Image="key"`), and a `.kbview` cannot bind an image to the row
//! of a list. The photos that come from the server are therefore painted by the app: [`thumbs::PhotoThumb`] (one tile
//! of the gallery grid) and [`photo_view::PhotoView`] (the picture of the viewer). Both are registered by [`register`],
//! hold their pixels in bounded, UI-thread caches, and ask the renderer to repaint when a picture arrives.

pub mod photo_view;
pub mod thumbs;

use kubuno_mobile_render::register_host_control;

/// Register the host controls the app's screens use. Called from the app's `setup`, on the UI thread, before the first
/// frame.
pub fn register() {
    register_host_control("PhotoThumb", thumbs::PhotoThumb);
    register_host_control("PhotoView", photo_view::PhotoView);
}
