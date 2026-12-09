//! The "Créer" tab and the uploads of this session: queueing the photos and videos the shell picked or captured,
//! sending them off the UI thread, showing their progress on the transfers screen and retrying a failed one. The
//! library is reloaded once every transfer has ended.

use kubuno_mobile_account::spawn;
use kubuno_mobile_render::{post_ui, Scope};

use crate::actions::flag;
use crate::net::fmt_size;
use crate::upload::{self, CaptureKind, PickedFile, UploadError};
use crate::{api, begin_sign_in, load_current, publish, session_expired_error, set_screen, Screen, State, STATE};

/// Where a transfer stands.
#[derive(Clone, Debug, PartialEq)]
pub enum TState {
    Running,
    Done,
    Failed(String),
}

/// One upload.
#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: u64,
    pub file: PickedFile,
    pub sent: u64,
    pub state: TState,
}

/// What the Créer tab and the transfers screen bind to.
pub fn extend(base: Scope, s: &State) -> Scope {
    let status = if !s.transfers_note.is_empty() {
        s.transfers_note.clone()
    } else if s.transfers.is_empty() {
        "Aucun transfert pour le moment.".to_string()
    } else {
        String::new()
    };
    let rows = s
        .transfers
        .iter()
        .map(|t| {
            let (line, running, done, failed) = match &t.state {
                TState::Running => (format!("Envoi · {} / {}", fmt_size(t.sent as i64), fmt_size(t.file.size as i64)), true, false, false),
                TState::Done => ("Terminé".to_string(), false, true, false),
                TState::Failed(why) => (format!("{why} Touchez pour réessayer."), false, false, true),
            };
            Scope::new()
                .set("name", t.file.name.clone())
                .set("line", line)
                .set("is_running", flag(running))
                .set("is_done", flag(done))
                .set("is_failed", flag(failed))
        })
        .collect();
    let running = s.transfers.iter().filter(|t| t.state == TState::Running).count();
    let transfers_label = if running > 0 { format!("{running} envoi{} en cours", if running > 1 { "s" } else { "" }) } else { "Voir les transferts".to_string() };
    base.set("has_transfers_status", flag(!status.is_empty()))
        .set("transfers_status", status)
        .list("transfers", rows)
        .set("has_transfers", flag(!s.transfers.is_empty()))
        .set("transfers_label", transfers_label)
        .set("has_create_note", flag(!s.create_note.is_empty()))
        .set("create_note", s.create_note.clone())
}

/// The Créer tab.
pub fn show_create() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        s.create_note.clear();
    });
    set_screen(Screen::Create);
}

/// The transfers screen.
pub fn show_transfers() {
    set_screen(Screen::Transfers);
}

fn unavailable(what: &str) -> String {
    format!("{what} n'est pas encore disponible dans cette version.")
}

/// "Prendre une photo" / "Filmer une vidéo": the shell's camera, or a note saying there is none yet.
pub fn capture(kind: CaptureKind) {
    let note = if upload::open_capture(kind) {
        String::new()
    } else {
        unavailable(match kind {
            CaptureKind::Photo => "La prise de photo",
            CaptureKind::Video => "L'enregistrement vidéo",
        })
    };
    STATE.with(|s| s.borrow_mut().create_note = note);
    publish();
}

/// "Importer depuis l'appareil": the shell's picker, or a note saying there is none yet.
pub fn start_import() {
    let note = if upload::open_picker() { String::new() } else { unavailable("Le sélecteur de photos de l'appareil") };
    STATE.with(|s| s.borrow_mut().create_note = note);
    publish();
}

/// Queue the files the shell picked or captured (callable from any thread: the shell's callbacks). Shows the transfers.
pub fn upload_files(files: Vec<PickedFile>) {
    post_ui(move || enqueue(files));
}

fn enqueue(files: Vec<PickedFile>) {
    if files.is_empty() || api().is_none() {
        return;
    }
    let ids: Vec<u64> = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.transfers_note.clear();
        files
            .into_iter()
            .map(|file| {
                s.next_transfer += 1;
                let id = s.next_transfer;
                s.transfers.push(Transfer { id, file, sent: 0, state: TState::Running });
                id
            })
            .collect()
    });
    set_screen(Screen::Transfers);
    for id in ids {
        start(id);
    }
}

/// Run (or re-run) the upload of transfer `id`.
fn start(id: u64) {
    let Some(api) = api() else { return };
    let Some(t) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let t = s.transfers.iter_mut().find(|t| t.id == id)?;
        t.state = TState::Running;
        t.sent = 0;
        Some(t.clone())
    }) else {
        return;
    };
    publish();
    spawn(async move {
        let progress = move |sent: u64| post_ui(move || on_progress(id, sent));
        let result = upload::send(&api, &t.file, &progress).await;
        post_ui(move || finish(id, result));
    });
}

fn on_progress(id: u64, sent: u64) {
    STATE.with(|s| {
        if let Some(t) = s.borrow_mut().transfers.iter_mut().find(|t| t.id == id && t.state == TState::Running) {
            t.sent = sent;
        }
    });
    publish();
}

fn finish(id: u64, result: Result<(), UploadError>) {
    let state = match result {
        Ok(()) => TState::Done,
        Err(UploadError::Api(e)) if session_expired_error(&e) => return begin_sign_in(),
        Err(UploadError::Api(e)) => {
            log::warn!("KUBUNO: upload failed: {e}");
            TState::Failed(match e.status() {
                Some(413) => "Fichier trop volumineux pour le serveur.".to_string(),
                Some(507) => "Espace insuffisant.".to_string(),
                Some(422) => "Format non pris en charge par le serveur.".to_string(),
                _ => "Envoi interrompu.".to_string(),
            })
        }
        Err(UploadError::TooLarge) => TState::Failed(format!("Fichier trop volumineux ({} au plus).", fmt_size(upload::MAX_FILE_BYTES as i64))),
        Err(UploadError::Read(why)) => {
            log::warn!("KUBUNO: cannot read the picked file: {why}");
            TState::Failed("Lecture du fichier impossible.".to_string())
        }
    };
    let finished_all = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let Some(t) = s.transfers.iter_mut().find(|t| t.id == id) {
            t.state = state.clone();
        }
        if state == TState::Done {
            s.library_stale = true;
        }
        s.transfers.iter().all(|t| t.state != TState::Running)
    });
    publish();
    if finished_all {
        refresh_library();
    }
}

/// Every transfer has ended: show what was uploaded. The library reloads at once when the user is on a screen that is not
/// over a photo (the viewer would be closed by a reload), and when they are back on the Photos tab otherwise.
fn refresh_library() {
    let reload = STATE.with(|s| {
        let s = s.borrow();
        s.library_stale && matches!(s.screen, Screen::Gallery | Screen::Create | Screen::Transfers)
    });
    if reload {
        STATE.with(|s| s.borrow_mut().library_stale = false);
        load_current();
    }
}

/// A tap on a failed transfer: send it again.
pub fn retry(item: Option<usize>) {
    let id = STATE.with(|s| {
        let s = s.borrow();
        let t = item.and_then(|i| s.transfers.get(i))?;
        matches!(t.state, TState::Failed(_)).then_some(t.id)
    });
    if let Some(id) = id {
        start(id);
    }
}

/// Forget the finished transfers.
pub fn clear_done() {
    STATE.with(|s| s.borrow_mut().transfers.retain(|t| t.state != TState::Done));
    publish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{on_event, testing, view_index, IDX_CREATE, IDX_GALLERY, IDX_TRANSFERS};
    use kubuno_mobile_render::TapEvent;
    use std::sync::Arc;

    fn tap(handler: &str, item: Option<usize>) -> TapEvent {
        TapEvent { name: None, handler: handler.into(), x: 0.0, y: 0.0, text: None, key: None, item }
    }

    fn picked(name: &str, size: u64) -> PickedFile {
        PickedFile {
            name: name.into(),
            mime: "image/jpeg".into(),
            size,
            read: Arc::new(move |offset, len| {
                let end = (offset as usize + len).min(size as usize);
                Ok(vec![b'x'; end - offset as usize])
            }),
        }
    }

    fn mock(upload_status: u16) -> testing::Mock {
        testing::serve(move |method, path, _| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") => (200, r#"{"photos":[]}"#.into()),
            ("POST", "/api/v1/photos/") => (upload_status, r#"{"photo":{"id":"n"}}"#.into()),
            _ => (200, "{}".into()),
        })
    }

    fn begin(mock: &testing::Mock) {
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().status == "Aucune photo pour le moment."));
    }

    fn listings(mock: &testing::Mock) -> usize {
        mock.seen().iter().filter(|r| r.method == "GET" && r.target.starts_with("/api/v1/photos/?")).count()
    }

    #[test]
    fn a_picked_photo_goes_up_in_one_multipart_request_and_the_library_reloads() {
        let _ui = testing::ui_lock();
        upload::clear_hooks();
        let mock = mock(201);
        begin(&mock);
        let before = listings(&mock);
        upload_files(vec![picked("IMG_1.jpg", 5)]);
        testing::wait_until(|| STATE.with(|s| s.borrow().transfers.first().is_some_and(|t| t.state == TState::Done)));
        assert_eq!(view_index(), IDX_TRANSFERS);
        let req = mock.seen().into_iter().find(|r| r.method == "POST" && r.target == "/api/v1/photos/").expect("an upload");
        assert!(req.body.contains("name=\"photo\"; filename=\"IMG_1.jpg\"") && req.body.contains("Content-Type: image/jpeg"));
        assert!(req.idempotency_key.is_some());
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.items("transfers").expect("rows")[0].text("line"), Some("Terminé"));
        testing::wait_until(|| listings(&mock) > before);
        on_event(&tap("clear_done", None));
        assert!(STATE.with(|s| s.borrow().transfers.is_empty()));
        on_event(&tap("close_transfers", None));
        assert_eq!(view_index(), IDX_CREATE);
    }

    #[test]
    fn a_refused_upload_says_why_and_can_be_retried() {
        let _ui = testing::ui_lock();
        let mock = mock(413);
        begin(&mock);
        upload_files(vec![picked("big.jpg", 5)]);
        testing::wait_until(|| STATE.with(|s| matches!(s.borrow().transfers.first().map(|t| t.state.clone()), Some(TState::Failed(_)))));
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert!(scope.items("transfers").expect("rows")[0].text("line").is_some_and(|l| l.starts_with("Fichier trop volumineux pour le serveur.")));
        on_event(&tap("retry_transfer", Some(0)));
        assert_eq!(STATE.with(|s| s.borrow().transfers[0].state.clone()), TState::Running);
        testing::wait_until(|| STATE.with(|s| matches!(s.borrow().transfers[0].state, TState::Failed(_))));
        let posts = mock.seen().iter().filter(|r| r.method == "POST").count();
        assert_eq!(posts, 2, "the retry sent it again");
    }

    #[test]
    fn a_file_too_big_for_the_phone_or_unreadable_is_not_sent() {
        let _ui = testing::ui_lock();
        let mock = mock(201);
        begin(&mock);
        let broken = PickedFile { name: "x.jpg".into(), mime: String::new(), size: 3, read: Arc::new(|_, _| Err("permission refusée".into())) };
        upload_files(vec![picked("huge.mp4", upload::MAX_FILE_BYTES + 1), broken]);
        testing::wait_until(|| STATE.with(|s| s.borrow().transfers.len() == 2 && s.borrow().transfers.iter().all(|t| matches!(t.state, TState::Failed(_)))));
        let lines: Vec<String> = STATE.with(|s| s.borrow().transfers.iter().map(|t| format!("{:?}", t.state)).collect());
        assert!(lines[0].contains("trop volumineux") && lines[1].contains("Lecture"), "{lines:?}");
        assert!(!mock.seen().iter().any(|r| r.method == "POST"), "nothing reached the server");
    }

    #[test]
    fn the_create_tab_without_the_shell_hooks_says_so_and_with_them_calls_them() {
        use std::sync::atomic::{AtomicU8, Ordering};
        static CALLS: AtomicU8 = AtomicU8::new(0);
        let _ui = testing::ui_lock();
        upload::clear_hooks();
        STATE.with(|s| *s.borrow_mut() = State::new());
        STATE.with(|s| s.borrow_mut().screen = Screen::Gallery);
        on_event(&tap("show_create", None));
        assert_eq!(view_index(), IDX_CREATE);
        on_event(&tap("create_photo", None));
        assert!(STATE.with(|s| s.borrow().create_note.contains("pas encore disponible")));
        on_event(&tap("create_import", None));
        assert!(STATE.with(|s| s.borrow().create_note.starts_with("Le sélecteur")));
        upload::set_picker(|| {
            CALLS.fetch_or(1, Ordering::SeqCst);
        });
        upload::set_capture_hook(|kind| {
            CALLS.fetch_or(if kind == CaptureKind::Video { 4 } else { 2 }, Ordering::SeqCst);
        });
        on_event(&tap("create_import", None));
        on_event(&tap("create_photo", None));
        on_event(&tap("create_video", None));
        assert_eq!(CALLS.load(Ordering::SeqCst), 7);
        assert!(STATE.with(|s| s.borrow().create_note.is_empty()));
        upload::clear_hooks();
        on_event(&tap("show_photos", None));
        assert_eq!(view_index(), IDX_GALLERY);
    }
}
