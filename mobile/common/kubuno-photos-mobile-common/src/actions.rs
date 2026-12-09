//! Acting on a photo from the viewer: the favourite flag, the description, the trash and its restore / delete for good.
//! A change is a Photos call run off the UI thread; the lists on screen are updated when the server has said yes (the
//! favourite flag is the one optimistic change, rolled back when the server refuses).

use kubuno_mobile_account::{spawn, ApiClient, ApiError};
use kubuno_mobile_render::{input_blur, input_focus, input_set_value, input_value, post_ui, Scope};

use crate::net::{self, Photo};
use crate::{albums, selection, api, begin_sign_in, close_viewer, publish, session_expired_error, start_preview, sync_grid, Confirm, Dialog, Screen, State, STATE};

/// The text field of the text dialog.
const DIALOG_FIELD: &str = "dialog_text";

/// The longest description the dialog accepts.
const DESCRIPTION_MAX: usize = 2000;

/// The text of a boolean a view tests with `Visible="{Bind …}"`: `1` when on, empty when off.
pub fn flag(on: bool) -> &'static str {
    if on {
        "1"
    } else {
        ""
    }
}

/// Which lists a removed photo leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Removal {
    /// Every list: the photo was trashed, restored or deleted.
    Everywhere,
    /// The open album and the viewer only: the photo stays in the library.
    AlbumOnly,
}

/// What the viewer's action row and the dialogs bind to.
pub fn extend(base: Scope, s: &State) -> Scope {
    let photo = s.viewed();
    let trashed = photo.is_some_and(|p| p.is_trashed);
    let starred = photo.is_some_and(|p| p.is_starred);
    // A confirmation raised from a grid in selection mode is about the selection; from the viewer, about one photo.
    let bulk = s.base != Screen::Viewer;
    let (title, message, trash_button, delete_button) = match &s.confirm {
        Some(Confirm::DeleteAlbum { name, .. }) => (
            "Supprimer l'album ?".to_string(),
            format!("« {name} » sera supprimé. Les photos qu'il contient restent dans votre photothèque."),
            false,
            true,
        ),
        Some(Confirm::Trash { label, .. }) => (
            "Mettre à la corbeille ?".to_string(),
            if bulk {
                format!("La sélection ({label}) sera placée dans la corbeille. Vous pourrez la restaurer.")
            } else {
                format!("« {label} » sera placé dans la corbeille. Vous pourrez le restaurer.")
            },
            true,
            false,
        ),
        Some(Confirm::DeleteForever { label, .. }) => (
            "Supprimer définitivement ?".to_string(),
            if bulk {
                format!("La sélection ({label}) sera supprimée pour toujours. Cette action est irréversible.")
            } else {
                format!("« {label} » sera supprimé pour toujours. Cette action est irréversible.")
            },
            false,
            true,
        ),
        None => (String::new(), String::new(), false, false),
    };
    let dialog_title = match &s.dialog {
        Some(Dialog::Description { .. }) => "Description de la photo",
        Some(Dialog::AlbumNew { .. }) => "Nouvel album",
        Some(Dialog::AlbumRename { .. }) => "Renommer l'album",
        None => "",
    };
    let (ok_save, ok_create, ok_rename) = (
        matches!(s.dialog, Some(Dialog::Description { .. })),
        matches!(s.dialog, Some(Dialog::AlbumNew { .. })),
        matches!(s.dialog, Some(Dialog::AlbumRename { .. })),
    );
    base.set("v_live", flag(photo.is_some() && !trashed))
        .set("v_trash", flag(trashed))
        .set("v_star_on", flag(starred && !trashed))
        .set("v_star_off", flag(!starred && photo.is_some() && !trashed))
        .set("v_note", s.note.clone())
        .set("confirm_title", title)
        .set("confirm_message", message)
        .set("ok_trash", flag(trash_button))
        .set("ok_delete", flag(delete_button))
        .set("dialog_title", dialog_title)
        .set("ok_save", flag(ok_save))
        .set("ok_create", flag(ok_create))
        .set("ok_rename", flag(ok_rename))
        .set("has_dialog_error", flag(!s.dialog_error.is_empty()))
        .set("dialog_error", s.dialog_error.clone())
}

fn set_note(text: &str) {
    STATE.with(|s| s.borrow_mut().note = text.to_string());
    publish();
}

/// Change the photo `id` wherever it is listed.
fn patch_local(id: &str, edit: impl Fn(&mut Photo)) {
    STATE.with(|s| {
        s.borrow_mut().each_list(|list| {
            if let Some(p) = list.iter_mut().find(|p| p.id == id) {
                edit(p);
            }
        });
    });
}

/// Run a Photos call off the UI thread and post its result to `then` on the UI thread.
fn run<F, Fut>(call: F, then: impl FnOnce(Result<(), ApiError>) + Send + 'static)
where
    F: FnOnce(ApiClient) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), ApiError>> + Send + 'static,
{
    let Some(api) = api() else { return };
    spawn(async move {
        let result = call(api).await;
        post_ui(move || then(result));
    });
}

// ── The favourite flag ────────────────────────────────────────────────────────────────────────────────────────────

/// Toggle the favourite flag of the photo on screen: shown at once, sent to the server, rolled back if it refuses.
pub fn toggle_star() {
    let Some((id, next)) = STATE.with(|s| s.borrow().viewed().map(|p| (p.id.clone(), !p.is_starred))) else { return };
    patch_local(&id, |p| p.is_starred = next);
    STATE.with(|s| s.borrow_mut().note.clear());
    sync_grid();
    publish();
    let sent = id.clone();
    run(move |api| async move { net::set_starred(&api, &sent, next).await }, move |result| match result {
        Ok(()) => {}
        Err(e) if session_expired_error(&e) => begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: favourite not saved: {e}");
            patch_local(&id, |p| p.is_starred = !next);
            sync_grid();
            set_note("Impossible de modifier le favori. Réessayez.");
        }
    });
}

// ── The trash ─────────────────────────────────────────────────────────────────────────────────────────────────────

fn ask(confirm: impl FnOnce(&Photo) -> Confirm) {
    let asked = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let confirm = confirm(s.viewed()?);
        s.confirm = Some(confirm);
        s.base = s.screen;
        s.screen = Screen::Confirm;
        Some(())
    });
    if asked.is_some() {
        publish();
    }
}

/// "Corbeille": ask before moving the photo on screen to the trash.
pub fn ask_trash() {
    ask(|p| Confirm::Trash { ids: vec![p.id.clone()], label: p.display_name().to_string() });
}

/// Ask before deleting the (trashed) photo on screen for good.
pub fn ask_delete() {
    ask(|p| Confirm::DeleteForever { ids: vec![p.id.clone()], label: p.display_name().to_string() });
}

/// The user said yes to the confirmation on screen.
pub fn confirm_yes() {
    let (confirm, from_viewer) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let from_viewer = s.base == Screen::Viewer;
        (s.confirm.take(), from_viewer)
    });
    close_dialog();
    match confirm {
        // From the selection mode of a grid: the whole selection at once.
        Some(Confirm::Trash { ids, .. }) if !from_viewer => selection::run(selection::Op::Trash, ids),
        Some(Confirm::DeleteForever { ids, .. }) if !from_viewer => selection::run(selection::Op::Delete, ids),
        Some(Confirm::Trash { ids, .. }) => {
            let id = ids.first().cloned().unwrap_or_default();
            let sent = id.clone();
            run(move |api| async move { net::trash(&api, &sent).await }, move |r| finish_removal(&id, r, "Impossible de mettre à la corbeille. Réessayez."));
        }
        Some(Confirm::DeleteForever { ids, .. }) => {
            let id = ids.first().cloned().unwrap_or_default();
            let sent = id.clone();
            run(move |api| async move { net::delete_forever(&api, &sent).await }, move |r| finish_removal(&id, r, "Impossible de supprimer. Réessayez."));
        }
        Some(Confirm::DeleteAlbum { id, .. }) => albums::delete_confirmed(id),
        None => {}
    }
}

/// Take a photo out of the trash.
pub fn restore_photo() {
    let Some(id) = STATE.with(|s| s.borrow().viewed().map(|p| p.id.clone())) else { return };
    let sent = id.clone();
    run(move |api| async move { net::restore(&api, &sent).await }, move |r| {
        if r.is_ok() {
            // The photo is back in the library, which was loaded without it.
            STATE.with(|s| s.borrow_mut().library_stale = true);
        }
        finish_removal(&id, r, "Impossible de restaurer. Réessayez.");
    });
}

/// The photo `id` left the list it was in (trashed, restored or deleted): drop it everywhere and move the viewer on.
fn finish_removal(id: &str, result: Result<(), ApiError>, failure: &str) {
    match result {
        Ok(()) => remove_photo(id, Removal::Everywhere),
        Err(e) if session_expired_error(&e) => begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: photo action failed: {e}");
            set_note(failure);
        }
    }
}

/// Remove the photos `ids` from the lists `scope` names (the viewer is not adjusted: see [`remove_photo`]).
pub fn drop_many(s: &mut State, ids: &[String], scope: Removal) {
    let keep = |p: &Photo| !ids.contains(&p.id);
    match scope {
        Removal::Everywhere => s.each_list(|list| list.retain(keep)),
        Removal::AlbumOnly => {
            s.view_list.retain(keep);
            s.albums.photos.retain(keep);
        }
    }
}

/// Remove the photo `id` from the lists `scope` names, then show the photo that took its place in the viewer (or close
/// it).
pub fn remove_photo(id: &str, scope: Removal) {
    let next = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let was_viewed = s.viewed().is_some_and(|p| p.id == id);
        let at = s.viewing;
        drop_many(&mut s, &[id.to_string()], scope);
        s.note.clear();
        if !was_viewed {
            return Some(None);
        }
        match at {
            Some(i) if !s.view_list.is_empty() => {
                let i = i.min(s.view_list.len() - 1);
                s.viewing = Some(i);
                Some(Some(i))
            }
            _ => None,
        }
    });
    match next {
        Some(Some(i)) => start_preview(i),
        Some(None) => {}
        None => return close_viewer(),
    }
    sync_grid();
    publish();
}

/// Close whichever dialog is open and go back to the screen it came from.
pub fn close_dialog() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.dialog_error.clear();
        s.confirm = None;
        s.dialog = None;
        s.screen = s.base;
    });
    input_blur();
    publish();
}

// ── The description ───────────────────────────────────────────────────────────────────────────────────────────────

/// Open the description dialog on the photo on screen.
pub fn start_description() {
    let Some((id, text)) = STATE.with(|s| s.borrow().viewed().map(|p| (p.id.clone(), p.description_text().unwrap_or_default().to_string()))) else {
        return;
    };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.dialog = Some(Dialog::Description { id });
        s.dialog_error.clear();
        s.base = s.screen;
        s.screen = Screen::TextDialog;
    });
    input_set_value(DIALOG_FIELD, &text);
    publish();
    input_focus(DIALOG_FIELD);
}

/// Confirm the text dialog.
pub fn dialog_ok() {
    let typed = input_value(DIALOG_FIELD).unwrap_or_default();
    let text = typed.trim().to_string();
    let dialog = STATE.with(|s| s.borrow().dialog.clone());
    match dialog {
        Some(Dialog::Description { id }) => {
            if text.chars().count() > DESCRIPTION_MAX {
                STATE.with(|s| s.borrow_mut().dialog_error = format!("La description est trop longue ({DESCRIPTION_MAX} caractères au plus)."));
                publish();
                return;
            }
            let sent = (id.clone(), text.clone());
            run(move |api| async move { net::set_description(&api, &sent.0, &sent.1).await }, move |result| match result {
                Ok(()) => {
                    patch_local(&id, |p| p.description = Some(text.clone()));
                    close_dialog();
                }
                Err(e) if session_expired_error(&e) => begin_sign_in(),
                Err(e) => {
                    log::warn!("KUBUNO: description not saved: {e}");
                    STATE.with(|s| s.borrow_mut().dialog_error = "L'enregistrement a échoué. Réessayez.".into());
                    publish();
                }
            });
        }
        Some(d @ (Dialog::AlbumNew { .. } | Dialog::AlbumRename { .. })) => albums::dialog_ok(d, &typed),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{on_event, testing, view_index, IDX_CONFIRM, IDX_GALLERY, IDX_TEXT_DIALOG, IDX_VIEWER};
    use kubuno_mobile_render::TapEvent;

    fn tap(handler: &str) -> TapEvent {
        TapEvent { name: None, handler: handler.into(), x: 0.0, y: 0.0, text: None, key: None, item: None }
    }

    fn photo_json(i: usize) -> String {
        format!(r#"{{"id":"p{i}","original_name":"IMG_{i}.jpg","mime_type":"image/jpeg","size_bytes":10,"created_at":"2026-10-10T08:00:00Z","has_thumbnail":false,"has_preview":false}}"#)
    }

    /// A signed-in session on `mock` with three photos loaded, the viewer on the first.
    fn viewing_first(mock: &testing::Mock) {
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 3));
        crate::open_photo(Some(0), 0);
        assert_eq!(view_index(), IDX_VIEWER);
    }

    fn library(extra: impl Fn(&str, &str) -> Option<(u16, String)> + Send + Sync + 'static) -> testing::Mock {
        testing::serve(move |method, path, _| {
            if let Some(answer) = extra(method, path) {
                return answer;
            }
            match (method, path) {
                ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
                ("GET", "/api/v1/photos/") => (200, format!(r#"{{"photos":[{},{},{}]}}"#, photo_json(0), photo_json(1), photo_json(2))),
                _ => (200, "{}".into()),
            }
        })
    }

    #[test]
    fn the_favourite_is_shown_at_once_and_sent_to_the_server() {
        let _ui = testing::ui_lock();
        let mock = library(|_, _| None);
        viewing_first(&mock);
        on_event(&tap("toggle_star"));
        assert!(STATE.with(|s| s.borrow().view_list[0].is_starred));
        assert!(STATE.with(|s| s.borrow().photos[0].is_starred), "the library shows it too");
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!((scope.text("v_star_on"), scope.text("v_star_off")), (Some("1"), Some("")));
        testing::wait_until(|| mock.seen().iter().any(|r| r.method == "PATCH"));
        let req = mock.seen().into_iter().find(|r| r.method == "PATCH").expect("a patch");
        assert_eq!(req.target, "/api/v1/photos/p0");
        assert_eq!(req.json()["is_starred"], true);
    }

    #[test]
    fn a_refused_favourite_is_rolled_back_and_says_so() {
        let _ui = testing::ui_lock();
        let mock = library(|m, _| (m == "PATCH").then(|| (422, r#"{"error":"NO"}"#.into())));
        viewing_first(&mock);
        on_event(&tap("toggle_star"));
        testing::wait_until(|| STATE.with(|s| !s.borrow().note.is_empty()));
        assert!(!STATE.with(|s| s.borrow().view_list[0].is_starred));
        assert_eq!(view_index(), IDX_VIEWER, "an error keeps the viewer");
    }

    #[test]
    fn trashing_asks_first_then_moves_the_viewer_on() {
        let _ui = testing::ui_lock();
        let mock = library(|_, _| None);
        viewing_first(&mock);
        on_event(&tap("ask_trash"));
        assert_eq!(view_index(), IDX_CONFIRM);
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.text("confirm_title"), Some("Mettre à la corbeille ?"));
        assert_eq!(scope.text("ok_trash"), Some("1"));
        // Cancelling changes nothing.
        on_event(&tap("close_dialog"));
        assert_eq!(view_index(), IDX_VIEWER);
        assert!(!mock.seen().iter().any(|r| r.target.ends_with("/trash")));
        on_event(&tap("ask_trash"));
        on_event(&tap("confirm_yes"));
        assert_eq!(view_index(), IDX_VIEWER);
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 2));
        assert!(mock.seen().iter().any(|r| r.method == "POST" && r.target == "/api/v1/photos/p0/trash"));
        assert_eq!(STATE.with(|s| s.borrow().viewed().map(|p| p.id.clone())), Some("p1".into()), "the next photo takes its place");
    }

    #[test]
    fn removing_the_last_photo_closes_the_viewer() {
        let _ui = testing::ui_lock();
        let mock = library(|_, _| None);
        viewing_first(&mock);
        remove_photo("p0", Removal::Everywhere);
        remove_photo("p1", Removal::Everywhere);
        assert_eq!(view_index(), IDX_VIEWER);
        remove_photo("p2", Removal::Everywhere);
        assert_eq!(view_index(), IDX_GALLERY);
    }

    #[test]
    fn a_trashed_photo_offers_restore_and_delete_for_good() {
        let _ui = testing::ui_lock();
        let mock = library(|_, _| None);
        viewing_first(&mock);
        STATE.with(|s| s.borrow_mut().view_list[0].is_trashed = true);
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!((scope.text("v_live"), scope.text("v_trash")), (Some(""), Some("1")));
        on_event(&tap("ask_delete"));
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.text("ok_delete"), Some("1"));
        on_event(&tap("confirm_yes"));
        testing::wait_until(|| mock.seen().iter().any(|r| r.method == "DELETE"));
        assert_eq!(mock.seen().iter().find(|r| r.method == "DELETE").map(|r| r.target.clone()), Some("/api/v1/photos/p0".into()));
        on_event(&tap("restore_photo"));
        testing::wait_until(|| mock.seen().iter().any(|r| r.target.ends_with("/restore")));
    }

    #[test]
    fn the_description_is_edited_in_a_dialog() {
        let _ui = testing::ui_lock();
        let mock = library(|_, _| None);
        viewing_first(&mock);
        on_event(&tap("edit_desc"));
        assert_eq!(view_index(), IDX_TEXT_DIALOG);
        input_set_value(DIALOG_FIELD, "  Le marché  ");
        on_event(&tap("dialog_ok"));
        testing::wait_until(|| view_index() == IDX_VIEWER);
        let req = mock.seen().into_iter().find(|r| r.method == "PATCH").expect("a patch");
        assert_eq!(req.json()["description"], "Le marché");
        assert_eq!(STATE.with(|s| s.borrow().view_list[0].description.clone()), Some("Le marché".into()));
        assert_eq!(STATE.with(|s| s.borrow().photos[0].description.clone()), Some("Le marché".into()));
    }

    #[test]
    fn a_too_long_description_is_refused_before_any_call() {
        let _ui = testing::ui_lock();
        let mock = library(|_, _| None);
        viewing_first(&mock);
        on_event(&tap("edit_desc"));
        input_set_value(DIALOG_FIELD, &"x".repeat(DESCRIPTION_MAX + 1));
        on_event(&tap("dialog_ok"));
        assert_eq!(view_index(), IDX_TEXT_DIALOG);
        assert!(STATE.with(|s| s.borrow().dialog_error.contains("trop longue")));
        assert!(!mock.seen().iter().any(|r| r.method == "PATCH"));
    }
}
