//! Sharing the photo on screen: a public link (created on the server, copied through the shell's clipboard hook) and the
//! original file handed to the OS share sheet / saved to the device through the shell's share hook.

use std::sync::Mutex;

use kubuno_mobile_account::{spawn, ApiError};
use kubuno_mobile_render::{post_ui, Scope};

use crate::actions::flag;
use crate::{api, begin_sign_in, net, publish, session_expired_error, set_screen, Screen, State, STATE};

/// What the shell offers to put text on the clipboard.
pub type ClipboardHook = fn(&str) -> bool;
/// What the shell offers to hand a file (name, MIME type, bytes) to the OS share sheet or save it to the device.
pub type ShareHook = fn(&str, &str, Vec<u8>) -> bool;

static CLIPBOARD: Mutex<Option<ClipboardHook>> = Mutex::new(None);
static SHARE: Mutex<Option<ShareHook>> = Mutex::new(None);

/// Install the OS-specific clipboard writer (the shell's, once it has one).
pub fn set_clipboard_hook(hook: ClipboardHook) {
    if let Ok(mut c) = CLIPBOARD.lock() {
        *c = Some(hook);
    }
}

/// Install the OS-specific "share / save this file" action (the shell's, once it has one).
pub fn set_share_hook(hook: ShareHook) {
    if let Ok(mut c) = SHARE.lock() {
        *c = Some(hook);
    }
}

/// Forget the hooks (tests only: they are process-wide).
#[cfg(test)]
pub fn clear_hooks() {
    if let (Ok(mut a), Ok(mut b)) = (CLIPBOARD.lock(), SHARE.lock()) {
        *a = None;
        *b = None;
    }
}

/// The share screen's state.
#[derive(Default)]
pub struct ShareState {
    pub link: String,
    pub status: String,
    pub gen: u64,
}

impl ShareState {
    pub const fn new() -> Self {
        ShareState { link: String::new(), status: String::new(), gen: 0 }
    }
}

/// What the share screen binds to.
pub fn extend(base: Scope, s: &State) -> Scope {
    base.set("share_link", s.share.link.clone())
        .set("has_share_link", flag(!s.share.link.is_empty()))
        .set("share_status", s.share.status.clone())
}

/// Open the share screen on the photo on screen and create its link.
pub fn start() {
    let Some(api) = api() else { return };
    let Some(photo) = STATE.with(|s| s.borrow().viewed().cloned()).filter(|p| !p.is_trashed) else { return };
    let gen = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.share.gen += 1;
        s.share.link.clear();
        s.share.status = "Création du lien…".into();
        s.share.gen
    });
    set_screen(Screen::Share);
    spawn(async move {
        let result = net::share_link(&api, &photo).await;
        post_ui(move || finish(gen, result));
    });
}

fn finish(gen: u64, result: Result<String, ApiError>) {
    if STATE.with(|s| s.borrow().share.gen) != gen || STATE.with(|s| s.borrow().screen) != Screen::Share {
        return;
    }
    match result {
        Ok(link) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.share.link = link;
            s.share.status = "Toute personne disposant de ce lien peut voir la photo.".into();
        }),
        Err(e) if session_expired_error(&e) => return begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: share failed: {e}");
            let why = match e.status() {
                Some(403) => "Le partage par lien est désactivé sur ce serveur.",
                _ => "Impossible de créer le lien. Réessayez.",
            };
            STATE.with(|s| s.borrow_mut().share.status = why.into());
        }
    }
    publish();
}

/// Back to the viewer.
pub fn close() {
    STATE.with(|s| s.borrow_mut().share.gen += 1);
    set_screen(Screen::Viewer);
}

fn say(note: &str) {
    STATE.with(|s| s.borrow_mut().share.status = note.to_string());
    publish();
}

/// Copy the link through the shell's clipboard hook.
pub fn copy_link() {
    let link = STATE.with(|s| s.borrow().share.link.clone());
    if link.is_empty() {
        return;
    }
    let hook = CLIPBOARD.lock().ok().and_then(|c| *c);
    say(match hook {
        Some(h) if h(&link) => "Lien copié.",
        Some(_) => "Impossible de copier le lien.",
        None => "La copie n'est pas encore disponible : recopiez le lien ci-dessus.",
    });
}

/// Download the original and hand it to the shell's share hook.
pub fn send_original() {
    let Some(api) = api() else { return };
    let Some(photo) = STATE.with(|s| s.borrow().viewed().cloned()) else { return };
    if SHARE.lock().ok().and_then(|c| *c).is_none() {
        return say("L'envoi du fichier n'est pas encore disponible dans cette version.");
    }
    let gen = STATE.with(|s| s.borrow().share.gen);
    say("Téléchargement de l'original…");
    spawn(async move {
        let result = net::download_original(&api, &photo.id).await;
        post_ui(move || finish_original(gen, photo.display_name().to_string(), photo.mime_type.clone(), result));
    });
}

fn finish_original(gen: u64, name: String, mime: String, result: Result<Vec<u8>, ApiError>) {
    if STATE.with(|s| s.borrow().share.gen) != gen || STATE.with(|s| s.borrow().screen) != Screen::Share {
        return;
    }
    match result {
        Ok(bytes) => {
            let hook = SHARE.lock().ok().and_then(|c| *c);
            say(match hook {
                Some(h) if h(&name, &mime, bytes) => "Fichier transmis.",
                _ => "Impossible de transmettre le fichier.",
            });
        }
        Err(e) if session_expired_error(&e) => begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: original download failed: {e}");
            say("Téléchargement impossible. Réessayez.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{on_event, testing, view_index, IDX_SHARE, IDX_VIEWER};
    use kubuno_mobile_render::TapEvent;

    fn tap(handler: &str) -> TapEvent {
        TapEvent { name: None, handler: handler.into(), x: 0.0, y: 0.0, text: None, key: None, item: None }
    }

    fn mock() -> testing::Mock {
        testing::serve(|method, path, _| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") => (
                200,
                r#"{"photos":[{"id":"p1","original_name":"a.jpg","mime_type":"image/jpeg","size_bytes":3}]}"#.into(),
            ),
            ("POST", "/api/v1/photos/shares") => (201, r#"{"share":{"token":"tok-1_A"}}"#.into()),
            ("GET", "/api/v1/photos/p1/download") => (200, "abc".into()),
            _ => (200, "{}".into()),
        })
    }

    fn open_viewer(mock: &testing::Mock) {
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 1));
        let mut ev = tap("open_0");
        ev.item = Some(0);
        on_event(&ev);
        assert_eq!(view_index(), IDX_VIEWER);
    }

    #[test]
    fn a_public_link_is_created_shown_and_copied() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static COPIED: AtomicBool = AtomicBool::new(false);
        let _ui = testing::ui_lock();
        clear_hooks();
        let mock = mock();
        open_viewer(&mock);
        on_event(&tap("share_photo"));
        assert_eq!(view_index(), IDX_SHARE);
        testing::wait_until(|| STATE.with(|s| !s.borrow().share.link.is_empty()));
        let link = STATE.with(|s| s.borrow().share.link.clone());
        assert_eq!(link, format!("{}/api/v1/photos/share/tok-1_A/preview", mock.base.trim_end_matches('/')));
        let body = mock.seen().into_iter().find(|r| r.target == "/api/v1/photos/shares").expect("share request").json();
        assert_eq!(body["photo_id"], "p1");
        on_event(&tap("copy_link"));
        assert!(STATE.with(|s| s.borrow().share.status.contains("pas encore disponible")));
        set_clipboard_hook(|text| {
            COPIED.store(text.contains("tok-1_A"), Ordering::SeqCst);
            true
        });
        on_event(&tap("copy_link"));
        assert!(COPIED.load(Ordering::SeqCst));
        assert_eq!(STATE.with(|s| s.borrow().share.status.clone()), "Lien copié.");
        clear_hooks();
        on_event(&tap("close_share"));
        assert_eq!(view_index(), IDX_VIEWER);
    }

    #[test]
    fn the_original_goes_to_the_share_hook_or_says_there_is_none() {
        use std::sync::Mutex as M;
        static GOT: M<Vec<u8>> = M::new(Vec::new());
        let _ui = testing::ui_lock();
        clear_hooks();
        let mock = mock();
        open_viewer(&mock);
        on_event(&tap("share_photo"));
        testing::wait_until(|| STATE.with(|s| !s.borrow().share.link.is_empty()));
        on_event(&tap("send_original"));
        assert!(STATE.with(|s| s.borrow().share.status.contains("pas encore disponible")));
        set_share_hook(|name, _, bytes| {
            if let Ok(mut g) = GOT.lock() {
                *g = bytes;
            }
            name == "a.jpg"
        });
        on_event(&tap("send_original"));
        testing::wait_until(|| STATE.with(|s| s.borrow().share.status == "Fichier transmis."));
        assert_eq!(GOT.lock().expect("lock").as_slice(), b"abc");
        clear_hooks();
    }

    #[test]
    fn a_link_token_that_is_not_url_safe_is_refused() {
        assert!(net::is_safe_token("aZ09-_"));
        assert!(!net::is_safe_token("a/b"));
        assert!(!net::is_safe_token(""));
    }
}
