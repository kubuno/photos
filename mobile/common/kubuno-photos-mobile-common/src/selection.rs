//! The selection mode of the photo grids (the library, a search, an album): a button of the top bar turns it on, a tap on
//! a tile selects or unselects it instead of opening it, and the action bar acts on the whole selection - add to an
//! album, take out of the open album, move to the trash, or (in the trash) restore and delete for good. The server has
//! no bulk endpoint, so a bulk action is one call per photo, run one after the other off the UI thread; the photos it
//! changed leave the lists, the ones it could not change stay selected and are counted in a message.

use kubuno_mobile_account::{spawn, ApiClient, ApiError};
use kubuno_mobile_render::{post_ui, Scope};

use crate::actions::{flag, Removal};
use crate::net::{self, Category};
use crate::{albums, api, begin_sign_in, publish, session_expired_error, sync_grid, Confirm, Screen, State, STATE};

/// What a bulk action does to each photo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Trash,
    Restore,
    Delete,
    /// Take the photo out of the album with this id.
    Unalbum(String),
}

/// The selected photos that are still in the grid on screen, in grid order.
fn selected_ids(s: &State) -> Vec<String> {
    s.grid().iter().filter(|p| s.selected.contains(&p.id)).map(|p| p.id.clone()).collect()
}

/// `3 photos` / `1 photo`: how a count of photos reads in a message.
fn photos_text(n: usize) -> String {
    format!("{n} photo{}", if n > 1 { "s" } else { "" })
}

/// What the selection bar binds to: the mode, the count, and which actions the grid on screen offers.
pub fn extend(base: Scope, s: &State) -> Scope {
    let on = s.selection_on();
    let n = if on { selected_ids(s).len() } else { 0 };
    let owner = s.grid_owner();
    let in_trash = owner == Screen::Search && s.search.category == Some(Category::Trashed);
    let in_album = owner == Screen::Album;
    let text = match n {
        0 => "Sélectionnez des photos".to_string(),
        1 => "1 sélectionnée".to_string(),
        n => format!("{n} sélectionnées"),
    };
    base.set("sel_on", flag(on))
        .set("sel_off", flag(!on))
        .set("sel_text", text)
        .set("sel_can_album", flag(n > 0 && !in_trash))
        .set("sel_can_unalbum", flag(n > 0 && in_album))
        .set("sel_can_trash", flag(n > 0 && !in_trash))
        .set("sel_can_restore", flag(n > 0 && in_trash))
        .set("sel_can_delete", flag(n > 0 && in_trash))
}

/// Turn the selection mode on for the grid on screen.
pub fn enter() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if !matches!(s.screen, Screen::Gallery | Screen::Search | Screen::Album) {
            return;
        }
        s.selecting = true;
        s.sel_owner = s.screen;
        s.selected.clear();
        s.note.clear();
    });
    sync_grid();
    publish();
}

/// Leave the selection mode.
pub fn cancel() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.selecting = false;
        s.selected.clear();
        s.note.clear();
    });
    sync_grid();
    publish();
}

/// Select or unselect the photo at `index` of the grid.
pub fn toggle(index: usize) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(id) = s.grid().get(index).map(|p| p.id.clone()) else { return };
        if !s.selected.remove(&id) {
            s.selected.insert(id);
        }
        s.note.clear();
    });
    sync_grid();
    publish();
}

/// "Ajouter à un album": the picker for the selection.
pub fn add_to_album() {
    let ids = STATE.with(|s| selected_ids(&s.borrow()));
    if !ids.is_empty() {
        albums::open_picker_for(ids);
    }
}

fn ask(make: impl FnOnce(Vec<String>, String) -> Confirm) {
    let asked = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let ids = selected_ids(&s);
        if ids.is_empty() {
            return false;
        }
        let label = photos_text(ids.len());
        s.confirm = Some(make(ids, label));
        s.base = s.screen;
        s.screen = Screen::Confirm;
        true
    });
    if asked {
        publish();
    }
}

/// Ask before moving the selection to the trash.
pub fn ask_trash() {
    ask(|ids, label| Confirm::Trash { ids, label });
}

/// Ask before deleting the selection (in the trash) for good.
pub fn ask_delete() {
    ask(|ids, label| Confirm::DeleteForever { ids, label });
}

/// Take the selection out of the trash.
pub fn restore() {
    let ids = STATE.with(|s| selected_ids(&s.borrow()));
    if !ids.is_empty() {
        run(Op::Restore, ids);
    }
}

/// Take the selection out of the open album.
pub fn unalbum() {
    let found = STATE.with(|s| {
        let s = s.borrow();
        Some((s.albums.open.as_ref()?.id.clone(), selected_ids(&s)))
    });
    if let Some((album, ids)) = found.filter(|(_, ids)| !ids.is_empty()) {
        run(Op::Unalbum(album), ids);
    }
}

async fn apply(api: &ApiClient, op: &Op, id: &str) -> Result<(), ApiError> {
    match op {
        Op::Trash => net::trash(api, id).await,
        Op::Restore => net::restore(api, id).await,
        Op::Delete => net::delete_forever(api, id).await,
        Op::Unalbum(album) => net::remove_from_album(api, album, id).await,
    }
}

/// Run `op` on `ids` off the UI thread, one photo after the other; the outcome is posted back when all were tried.
pub fn run(op: Op, ids: Vec<String>) {
    let Some(api) = api() else { return };
    STATE.with(|s| s.borrow_mut().note = "En cours…".into());
    publish();
    spawn(async move {
        let mut done = Vec::new();
        let mut failed = 0usize;
        let mut last = None;
        for id in ids {
            match apply(&api, &op, &id).await {
                Ok(()) => done.push(id),
                Err(e) => {
                    failed += 1;
                    last = Some(e);
                }
            }
        }
        post_ui(move || finish(&op, &done, failed, last));
    });
}

fn finish(op: &Op, done: &[String], failed: usize, last: Option<ApiError>) {
    if let Some(e) = last {
        if session_expired_error(&e) {
            return begin_sign_in();
        }
        log::warn!("KUBUNO: {failed} photo(s) not changed: {e}");
    }
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let scope = if matches!(op, Op::Unalbum(_)) { Removal::AlbumOnly } else { Removal::Everywhere };
        crate::actions::drop_many(&mut s, done, scope);
        match op {
            Op::Restore if !done.is_empty() => s.library_stale = true,
            Op::Unalbum(_) => {
                if let Some(open) = s.albums.open.as_mut() {
                    open.photo_count = (open.photo_count - done.len() as i64).max(0);
                }
            }
            _ => {}
        }
        for id in done {
            s.selected.remove(id);
        }
        if failed == 0 {
            s.selecting = false;
            s.selected.clear();
            s.note.clear();
        } else {
            s.note = format!("{} n'a pas pu être modifiée. Réessayez.", photos_text(failed));
        }
    });
    sync_grid();
    publish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{on_event, testing, view_index, IDX_ALBUM, IDX_ALBUM_PICKER, IDX_CONFIRM, IDX_GALLERY, IDX_VIEWER};
    use kubuno_mobile_render::TapEvent;

    fn tap(handler: &str, item: Option<usize>) -> TapEvent {
        TapEvent { name: None, handler: handler.into(), x: 0.0, y: 0.0, text: None, key: None, item }
    }

    fn photo_json(i: usize) -> String {
        format!(r#"{{"id":"p{i}","original_name":"IMG_{i}.jpg","mime_type":"image/jpeg","size_bytes":10,"created_at":"2026-10-10T08:00:00Z","has_thumbnail":false,"has_preview":false}}"#)
    }

    fn mock(fail_trash_of: Option<&'static str>) -> testing::Mock {
        testing::serve(move |method, path, _| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") => (200, format!(r#"{{"photos":[{},{},{},{},{}]}}"#, photo_json(0), photo_json(1), photo_json(2), photo_json(3), photo_json(4))),
            ("GET", "/api/v1/photos/albums") => (200, r#"{"albums":[{"id":"a1","name":"Vacances","photo_count":5}]}"#.into()),
            ("GET", "/api/v1/photos/albums/a1/photos") => (200, format!(r#"{{"photos":[{},{}]}}"#, photo_json(0), photo_json(1))),
            ("POST", p) if p.ends_with("/trash") && fail_trash_of.is_some_and(|f| p.contains(f)) => (500, "{}".into()),
            ("POST", "/api/v1/photos/albums/a1/photos") => (200, r#"{"added":2}"#.into()),
            _ => (200, "{}".into()),
        })
    }

    fn begin(mock: &testing::Mock) {
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 5));
    }

    fn scope() -> Scope {
        STATE.with(|s| crate::build_scope(&s.borrow()))
    }

    fn selected() -> Vec<String> {
        STATE.with(|s| s.borrow().selected.iter().cloned().collect())
    }

    #[test]
    fn a_tap_selects_instead_of_opening_while_the_mode_is_on() {
        let _ui = testing::ui_lock();
        let mock = mock(None);
        begin(&mock);
        assert_eq!((scope().text("sel_on"), scope().text("sel_off")), (Some(""), Some("1")));
        on_event(&tap("select_mode", None));
        assert_eq!(scope().text("sel_text"), Some("Sélectionnez des photos"));
        assert_eq!(scope().text("sel_can_trash"), Some(""), "nothing selected, nothing to act on");
        crate::open_photo(Some(0), 1);
        crate::open_photo(Some(1), 0);
        assert_eq!(view_index(), IDX_GALLERY, "no viewer in selection mode");
        assert_eq!(selected(), vec!["p1", "p4"]);
        assert_eq!(scope().text("sel_text"), Some("2 sélectionnées"));
        assert_eq!(scope().text("sel_can_trash"), Some("1"));
        crate::open_photo(Some(0), 1); // a second tap unselects
        assert_eq!(selected(), vec!["p4"]);
        on_event(&tap("sel_cancel", None));
        assert!(selected().is_empty());
        crate::open_photo(Some(0), 0);
        assert_eq!(view_index(), IDX_VIEWER, "the viewer is back once the mode is off");
    }

    #[test]
    fn the_selection_is_trashed_after_a_confirmation() {
        let _ui = testing::ui_lock();
        let mock = mock(None);
        begin(&mock);
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 0);
        crate::open_photo(Some(0), 2);
        on_event(&tap("sel_trash", None));
        assert_eq!(view_index(), IDX_CONFIRM);
        assert_eq!(scope().text("confirm_message"), Some("La sélection (2 photos) sera placée dans la corbeille. Vous pourrez la restaurer."));
        on_event(&tap("close_dialog", None));
        assert!(!mock.seen().iter().any(|r| r.target.ends_with("/trash")));
        assert_eq!(selected().len(), 2, "cancelling keeps the selection");
        on_event(&tap("sel_trash", None));
        on_event(&tap("confirm_yes", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 3));
        assert!(mock.seen().iter().any(|r| r.target == "/api/v1/photos/p0/trash"));
        assert!(mock.seen().iter().any(|r| r.target == "/api/v1/photos/p2/trash"));
        assert_eq!(view_index(), IDX_GALLERY);
        assert!(!STATE.with(|s| s.borrow().selecting), "the mode ends when everything went through");
    }

    #[test]
    fn a_photo_that_could_not_be_changed_stays_selected_and_is_counted() {
        let _ui = testing::ui_lock();
        let mock = mock(Some("p1"));
        begin(&mock);
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 0);
        crate::open_photo(Some(0), 1);
        on_event(&tap("sel_trash", None));
        on_event(&tap("confirm_yes", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 4));
        assert_eq!(selected(), vec!["p1"]);
        assert!(STATE.with(|s| s.borrow().selecting));
        assert_eq!(STATE.with(|s| s.borrow().note.clone()), "1 photo n'a pas pu être modifiée. Réessayez.");
    }

    #[test]
    fn the_selection_goes_into_an_album_through_the_picker() {
        let _ui = testing::ui_lock();
        let mock = mock(None);
        begin(&mock);
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 0);
        crate::open_photo(Some(0), 3);
        on_event(&tap("sel_album", None));
        assert_eq!(view_index(), IDX_ALBUM_PICKER);
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.list.len() == 1));
        on_event(&tap("pick_album", Some(0)));
        testing::wait_until(|| view_index() == IDX_GALLERY);
        let req = mock.seen().into_iter().find(|r| r.target == "/api/v1/photos/albums/a1/photos" && r.method == "POST").expect("add");
        assert_eq!(req.json()["photo_ids"], serde_json::json!(["p0", "p3"]));
        assert!(!STATE.with(|s| s.borrow().selecting));
        assert_eq!(STATE.with(|s| s.borrow().note.clone()), "Ajouté à « Vacances ».");
    }

    #[test]
    fn photos_leave_an_album_without_leaving_the_library() {
        let _ui = testing::ui_lock();
        let mock = mock(None);
        begin(&mock);
        on_event(&tap("show_albums", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.list.len() == 1));
        on_event(&tap("open_album_0", Some(0)));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.photos.len() == 2));
        assert_eq!(view_index(), IDX_ALBUM);
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 1);
        assert_eq!(scope().text("sel_can_unalbum"), Some("1"));
        on_event(&tap("sel_unalbum", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.photos.len() == 1));
        assert!(mock.seen().iter().any(|r| r.method == "DELETE" && r.target == "/api/v1/photos/albums/a1/photos/p1"));
        assert_eq!(STATE.with(|s| s.borrow().photos.len()), 5, "the library still has it");
    }

    #[test]
    fn in_the_trash_the_selection_is_restored_or_deleted_for_good() {
        let _ui = testing::ui_lock();
        let mock = testing::serve(|method, path, query| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") if query.contains("trashed=true") => (200, format!(r#"{{"photos":[{},{}]}}"#, photo_json(7), photo_json(8))),
            ("GET", "/api/v1/photos/") => (200, format!(r#"{{"photos":[{}]}}"#, photo_json(0))),
            _ => (200, "{}".into()),
        });
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 1));
        on_event(&tap("open_search", None));
        on_event(&tap("cat_trash", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.len() == 2));
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 0);
        let sc = scope();
        assert_eq!((sc.text("sel_can_restore"), sc.text("sel_can_delete"), sc.text("sel_can_trash")), (Some("1"), Some("1"), Some("")));
        on_event(&tap("sel_restore", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.len() == 1));
        assert!(mock.seen().iter().any(|r| r.target == "/api/v1/photos/p7/restore"));
        assert!(STATE.with(|s| s.borrow().library_stale));
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 0);
        on_event(&tap("sel_delete", None));
        assert_eq!(STATE.with(|s| s.borrow().confirm.clone()), Some(Confirm::DeleteForever { ids: vec!["p8".into()], label: "1 photo".into() }));
        on_event(&tap("confirm_yes", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.is_empty()));
        assert!(mock.seen().iter().any(|r| r.method == "DELETE" && r.target == "/api/v1/photos/p8"));
    }

    #[test]
    fn the_selection_ends_when_the_user_leaves_the_grid() {
        let _ui = testing::ui_lock();
        let mock = mock(None);
        begin(&mock);
        on_event(&tap("select_mode", None));
        crate::open_photo(Some(0), 0);
        on_event(&tap("open_search", None));
        assert_eq!(scope().text("sel_on"), Some(""), "the search grid is not in selection mode");
        on_event(&tap("close_search", None));
        assert_eq!(scope().text("sel_on"), Some(""), "and the gallery is not either any more");
        assert!(STATE.with(|s| s.borrow().selected.is_empty()));
    }
}
