//! Albums: the Albums tab (cards with their cover), opening an album as a grid, creating, renaming and deleting one, and
//! the curation done from the viewer (add the photo on screen to an album, take it out of the open album, make it the
//! cover). Every change is an album call run off the UI thread; the lists on screen follow the server's answer.

use std::collections::BTreeSet;

use kubuno_mobile_account::{spawn, ApiError};
use kubuno_mobile_render::{input_focus, input_set_value, post_ui, register_dynamic_image, Scope};

use crate::actions::{close_dialog, flag, remove_photo, Removal};
use crate::net::{self, Album, Photo};
use crate::{api, begin_sign_in, publish, session_expired_error, set_screen, sync_grid, Confirm, Dialog, Screen, State, STATE};

/// The name field of the text dialog (shared with the description dialog).
const DIALOG_FIELD: &str = "dialog_text";

/// The longest album name accepted.
const NAME_MAX: usize = 255;

/// Albums per row of the Albums tab.
const PER_ROW: usize = 2;

/// The state of the albums screens.
pub struct AlbumsState {
    pub list: Vec<Album>,
    pub status: String,
    /// Bumped on every albums load, so a late answer for a superseded one is ignored.
    pub gen: u64,
    /// The album open full screen, and its photos.
    pub open: Option<Album>,
    pub photos: Vec<Photo>,
    pub photos_status: String,
    pub photos_gen: u64,
    /// The cover thumbnails already requested (their image keys), so each is fetched once.
    covers: BTreeSet<String>,
    /// The covers whose thumbnail is registered with the renderer, so a card can show them.
    ready: BTreeSet<String>,
}

impl AlbumsState {
    pub const fn new() -> Self {
        AlbumsState {
            list: Vec::new(),
            status: String::new(),
            gen: 0,
            open: None,
            photos: Vec::new(),
            photos_status: String::new(),
            photos_gen: 0,
            covers: BTreeSet::new(),
            ready: BTreeSet::new(),
        }
    }

    /// Forget everything (the user signed out).
    pub fn reset(&mut self) {
        self.list.clear();
        self.status.clear();
        self.gen = self.gen.wrapping_add(1);
        self.open = None;
        self.photos.clear();
        self.photos_status.clear();
        self.photos_gen = self.photos_gen.wrapping_add(1);
        self.covers.clear();
        self.ready.clear();
    }
}

/// The image key of a cover (the thumbnail of the cover photo, registered with the renderer).
fn cover_key(photo_id: &str) -> String {
    format!("cover-{photo_id}")
}

/// What the albums screens bind to.
pub fn extend(base: Scope, s: &State) -> Scope {
    let a = &s.albums;
    let rows: Vec<Scope> = a
        .list
        .chunks(PER_ROW)
        .map(|pair| {
            (0..PER_ROW).fold(Scope::new(), |row, i| match pair.get(i) {
                Some(album) => {
                    let cover = album.cover_photo_id.as_deref().map(cover_key).filter(|key| a.ready.contains(key)).unwrap_or_default();
                    row.set(format!("a{i}_has"), "1")
                        .set(format!("a{i}_name"), album.name.clone())
                        .set(format!("a{i}_count"), net::count_text(album.photo_count))
                        .set(format!("a{i}_no_cover"), flag(cover.is_empty()))
                        .set(format!("a{i}_cover"), cover)
                }
                None => row
                    .set(format!("a{i}_has"), "")
                    .set(format!("a{i}_name"), "")
                    .set(format!("a{i}_count"), "")
                    .set(format!("a{i}_no_cover"), "")
                    .set(format!("a{i}_cover"), ""),
            })
        })
        .collect();
    let picker: Vec<Scope> =
        a.list.iter().map(|al| Scope::new().set("name", al.name.clone()).set("count", net::count_text(al.photo_count))).collect();
    let n = a.photos.len();
    base.set("albums_has_status", flag(!a.status.is_empty()))
        .set("albums_status", a.status.clone())
        .list("album_rows", rows)
        .list("picker_rows", picker)
        .set("album_title", a.open.as_ref().map(|al| al.name.clone()).unwrap_or_default())
        .set("album_has_status", flag(!a.photos_status.is_empty()))
        .set("album_status", a.photos_status.clone())
        .set("album_footer", match n {
            0 => String::new(),
            1 => "1 élément".to_string(),
            n => format!("{n} éléments"),
        })
        .set("v_in_album", flag(s.view_return == Screen::Album && s.viewed().is_some_and(|p| !p.is_trashed)))
}

// ── The Albums tab ────────────────────────────────────────────────────────────────────────────────────────────────

/// Show the Albums tab and (re)load the albums.
pub fn show() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        s.screen = Screen::Albums;
    });
    publish();
    load();
}

/// Load the albums; the covers follow.
pub fn load() {
    let Some(api) = api() else { return };
    let gen = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.albums.gen = s.albums.gen.wrapping_add(1);
        if s.albums.list.is_empty() {
            s.albums.status = "Chargement…".into();
        }
        s.albums.gen
    });
    publish();
    spawn(async move {
        let result = net::list_albums(&api).await;
        post_ui(move || finish_load(gen, result));
    });
}

fn finish_load(gen: u64, result: Result<Vec<Album>, ApiError>) {
    if STATE.with(|s| s.borrow().albums.gen) != gen {
        return;
    }
    match result {
        Ok(list) => {
            STATE.with(|s| {
                let mut s = s.borrow_mut();
                s.albums.status = if list.is_empty() { "Aucun album pour le moment. Touchez + pour en créer un.".into() } else { String::new() };
                if let Some(open) = s.albums.open.as_mut() {
                    if let Some(fresh) = list.iter().find(|a| a.id == open.id) {
                        *open = fresh.clone();
                    }
                }
                s.albums.list = list;
            });
            fetch_covers();
        }
        Err(e) if session_expired_error(&e) => return begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: albums failed: {e}");
            STATE.with(|s| s.borrow_mut().albums.status = "Impossible de charger les albums. Touchez pour réessayer.".into());
        }
    }
    publish();
}

/// Download the cover thumbnails not fetched yet and register them with the renderer under their image key.
fn fetch_covers() {
    let Some(api) = api() else { return };
    let wanted: Vec<String> = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let ids: Vec<String> = s.albums.list.iter().filter_map(|a| a.cover_photo_id.clone()).collect();
        ids.into_iter().filter(|id| s.albums.covers.insert(cover_key(id))).collect()
    });
    for id in wanted {
        let api = api.clone();
        spawn(async move {
            let result = net::thumbnail(&api, &id).await;
            post_ui(move || match result {
                Ok(bytes) => {
                    let key = cover_key(&id);
                    register_dynamic_image(&key, &bytes);
                    STATE.with(|s| s.borrow_mut().albums.ready.insert(key));
                    publish();
                }
                Err(e) => {
                    log::warn!("KUBUNO: cover {id} failed: {e}");
                    // Allow a later load to try again.
                    STATE.with(|s| s.borrow_mut().albums.covers.remove(&cover_key(&id)));
                }
            });
        });
    }
}

// ── An album ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// A card of the Albums tab was tapped (`item` = the row, `col` = the card of the row): open that album.
pub fn open(item: Option<usize>, col: usize) {
    let album = STATE.with(|s| item.and_then(|row| s.borrow().albums.list.get(row * PER_ROW + col).cloned()));
    if let Some(album) = album {
        open_album(album);
    }
}

fn open_album(album: Album) {
    let Some(api) = api() else { return };
    let (gen, id) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        s.albums.photos_gen = s.albums.photos_gen.wrapping_add(1);
        s.albums.photos.clear();
        s.albums.photos_status = "Chargement…".into();
        let id = album.id.clone();
        s.albums.open = Some(album);
        s.screen = Screen::Album;
        (s.albums.photos_gen, id)
    });
    sync_grid();
    publish();
    spawn(async move {
        let result = net::album_photos(&api, &id).await;
        post_ui(move || finish_photos(gen, result));
    });
}

fn finish_photos(gen: u64, result: Result<Vec<Photo>, ApiError>) {
    if STATE.with(|s| s.borrow().albums.photos_gen) != gen {
        return;
    }
    match result {
        Ok(photos) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.albums.photos_status = if photos.is_empty() { "Cet album est vide.".into() } else { String::new() };
            s.albums.photos = photos;
        }),
        Err(e) if session_expired_error(&e) => return begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: album photos failed: {e}");
            STATE.with(|s| s.borrow_mut().albums.photos_status = "Impossible de charger l'album. Touchez pour réessayer.".into());
        }
    }
    sync_grid();
    publish();
}

/// Reload the open album's photos (a tap on its status line).
pub fn reload_open() {
    if let Some(album) = STATE.with(|s| s.borrow().albums.open.clone()) {
        open_album(album);
    }
}

/// Back from the open album to the Albums tab (whose counts and covers may have changed).
pub fn close() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        s.albums.photos_gen = s.albums.photos_gen.wrapping_add(1);
        s.albums.open = None;
        s.albums.photos.clear();
        s.screen = Screen::Albums;
    });
    sync_grid();
    publish();
    load();
}

// ── Creating, renaming, deleting ──────────────────────────────────────────────────────────────────────────────────

fn open_name_dialog(dialog: Dialog, prefill: &str) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.dialog = Some(dialog);
        s.dialog_error.clear();
        s.base = s.screen;
        s.screen = Screen::TextDialog;
    });
    input_set_value(DIALOG_FIELD, prefill);
    publish();
    input_focus(DIALOG_FIELD);
}

/// "Nouvel album" (from the Albums tab): ask for its name.
pub fn start_new() {
    open_name_dialog(Dialog::AlbumNew { with_photos: Vec::new() }, "");
}

/// "Nouvel album" from the album picker: the photos being added go into it.
pub fn start_new_with_photo() {
    let ids = STATE.with(|s| s.borrow().pick_ids.clone());
    if !ids.is_empty() {
        open_name_dialog(Dialog::AlbumNew { with_photos: ids }, "");
    }
}

/// Rename the open album.
pub fn start_rename() {
    let Some(album) = STATE.with(|s| s.borrow().albums.open.clone()) else { return };
    open_name_dialog(Dialog::AlbumRename { id: album.id }, &album.name);
}

/// Ask before deleting the open album.
pub fn ask_delete() {
    let Some(album) = STATE.with(|s| s.borrow().albums.open.clone()) else { return };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.confirm = Some(Confirm::DeleteAlbum { id: album.id, name: album.name });
        s.base = s.screen;
        s.screen = Screen::Confirm;
    });
    publish();
}

/// The album name typed in the dialog: trimmed, not empty, not too long.
fn clean_name(typed: &str) -> Result<String, &'static str> {
    let name = typed.trim();
    if name.is_empty() {
        Err("Donnez un nom à l'album.")
    } else if name.chars().count() > NAME_MAX {
        Err("Ce nom est trop long.")
    } else {
        Ok(name.to_string())
    }
}

fn dialog_failed(e: &ApiError) {
    if session_expired_error(e) {
        return begin_sign_in();
    }
    log::warn!("KUBUNO: album change failed: {e}");
    STATE.with(|s| s.borrow_mut().dialog_error = "L'action a échoué. Réessayez.".into());
    publish();
}

/// Confirm the text dialog when it is about an album (`typed` is what the field holds).
pub fn dialog_ok(dialog: Dialog, typed: &str) {
    let name = match clean_name(typed) {
        Ok(n) => n,
        Err(why) => {
            STATE.with(|s| s.borrow_mut().dialog_error = why.to_string());
            publish();
            return;
        }
    };
    let Some(api) = api() else { return };
    match dialog {
        Dialog::AlbumNew { with_photos } => spawn(async move {
            // The album, then the photos into it, the first of which also becomes its cover so the card is not blank.
            let result = async {
                let album = net::create_album(&api, &name).await?;
                if let Some(first) = with_photos.first() {
                    net::add_to_album(&api, &album.id, &with_photos).await?;
                    // Best effort: an album without a cover is still an album.
                    if let Err(e) = net::set_cover(&api, &album.id, first).await {
                        log::warn!("KUBUNO: cover not set: {e}");
                    }
                }
                Ok::<_, ApiError>((album, !with_photos.is_empty()))
            }
            .await;
            post_ui(move || match result {
                Ok((album, with)) => {
                    close_dialog();
                    if with {
                        leave_picker(format!("Ajouté à « {} ».", album.name));
                    }
                    load();
                }
                Err(e) => dialog_failed(&e),
            });
        }),
        Dialog::AlbumRename { id } => spawn(async move {
            let result = net::rename_album(&api, &id, &name).await;
            post_ui(move || match result {
                Ok(()) => {
                    STATE.with(|s| {
                        let mut s = s.borrow_mut();
                        if let Some(open) = s.albums.open.as_mut().filter(|a| a.id == id) {
                            open.name = name.clone();
                        }
                        if let Some(a) = s.albums.list.iter_mut().find(|a| a.id == id) {
                            a.name = name.clone();
                        }
                    });
                    close_dialog();
                }
                Err(e) => dialog_failed(&e),
            });
        }),
        Dialog::Description { .. } => {}
    }
}

/// The user confirmed deleting album `id`.
pub fn delete_confirmed(id: String) {
    let Some(api) = api() else { return };
    spawn(async move {
        let result = net::delete_album(&api, &id).await;
        post_ui(move || match result {
            Ok(()) => {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.albums.list.retain(|a| a.id != id);
                    s.albums.open = None;
                    s.albums.photos.clear();
                    s.screen = Screen::Albums;
                });
                sync_grid();
                publish();
                load();
            }
            Err(e) if session_expired_error(&e) => begin_sign_in(),
            Err(e) => {
                log::warn!("KUBUNO: album not deleted: {e}");
                STATE.with(|s| s.borrow_mut().albums.photos_status = "Impossible de supprimer l'album. Réessayez.".into());
                publish();
            }
        });
    });
}

// ── From the viewer ───────────────────────────────────────────────────────────────────────────────────────────────

/// "Ajouter à un album": the picker for the photo on screen.
pub fn open_picker() {
    let Some(id) = STATE.with(|s| s.borrow().viewed().map(|p| p.id.clone())) else { return };
    open_picker_for(vec![id]);
}

/// The picker for `ids`, going back to the screen on display (the viewer, or a grid in selection mode).
pub fn open_picker_for(ids: Vec<String>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.pick_ids = ids;
        s.picker_return = s.screen;
    });
    set_screen(Screen::AlbumPicker);
    load();
}

/// Back from the picker to where it was opened.
pub fn close_picker() {
    let back = STATE.with(|s| s.borrow().picker_return);
    set_screen(back);
}

/// Leave the picker after the photos went into an album: say so and end the selection.
fn leave_picker(note: String) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.note = note;
        s.selecting = false;
        s.selected.clear();
        s.pick_ids.clear();
        s.screen = s.picker_return;
    });
    sync_grid();
    publish();
}

/// An album of the picker was tapped: add the photos being picked to it.
pub fn pick(item: Option<usize>) {
    let chosen = STATE.with(|s| {
        let s = s.borrow();
        Some((s.albums.list.get(item?)?.clone(), s.pick_ids.clone()))
    });
    let (Some((album, photos)), Some(api)) = (chosen, api()) else { return };
    if photos.is_empty() {
        return;
    }
    spawn(async move {
        let result = net::add_to_album(&api, &album.id, &photos).await;
        post_ui(move || match result {
            Ok(added) => {
                STATE.with(|s| {
                    if let Some(a) = s.borrow_mut().albums.list.iter_mut().find(|a| a.id == album.id) {
                        a.photo_count += added as i64;
                    }
                });
                leave_picker(if added == 0 { format!("Déjà dans « {} ».", album.name) } else { format!("Ajouté à « {} ».", album.name) });
            }
            Err(e) if session_expired_error(&e) => begin_sign_in(),
            Err(e) => {
                log::warn!("KUBUNO: not added to the album: {e}");
                STATE.with(|s| s.borrow_mut().note = "Impossible d'ajouter à l'album. Réessayez.".into());
                close_picker();
            }
        });
    });
}

/// "Retirer de l'album": take the photo on screen out of the open album (it stays in the library).
pub fn remove_current() {
    let found = STATE.with(|s| {
        let s = s.borrow();
        Some((s.albums.open.as_ref()?.id.clone(), s.viewed()?.id.clone()))
    });
    let (Some((album, photo)), Some(api)) = (found, api()) else { return };
    spawn(async move {
        let result = net::remove_from_album(&api, &album, &photo).await;
        post_ui(move || match result {
            Ok(()) => {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if let Some(open) = s.albums.open.as_mut() {
                        open.photo_count = (open.photo_count - 1).max(0);
                    }
                });
                remove_photo(&photo, Removal::AlbumOnly);
            }
            Err(e) if session_expired_error(&e) => begin_sign_in(),
            Err(e) => {
                log::warn!("KUBUNO: not removed from the album: {e}");
                STATE.with(|s| s.borrow_mut().note = "Impossible de retirer de l'album. Réessayez.".into());
                publish();
            }
        });
    });
}

/// "Définir comme couverture": the photo on screen becomes the cover of the open album.
pub fn set_cover_current() {
    let found = STATE.with(|s| {
        let s = s.borrow();
        Some((s.albums.open.as_ref()?.id.clone(), s.viewed()?.id.clone()))
    });
    let (Some((album, photo)), Some(api)) = (found, api()) else { return };
    spawn(async move {
        let result = net::set_cover(&api, &album, &photo).await;
        post_ui(move || match result {
            Ok(()) => {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    if let Some(open) = s.albums.open.as_mut() {
                        open.cover_photo_id = Some(photo.clone());
                    }
                    if let Some(a) = s.albums.list.iter_mut().find(|a| a.id == album) {
                        a.cover_photo_id = Some(photo.clone());
                    }
                    s.note = "Couverture définie.".into();
                });
                publish();
            }
            Err(e) if session_expired_error(&e) => begin_sign_in(),
            Err(e) => {
                log::warn!("KUBUNO: cover not set: {e}");
                STATE.with(|s| s.borrow_mut().note = "Impossible de définir la couverture. Réessayez.".into());
                publish();
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{on_event, testing, view_index, IDX_ALBUM, IDX_ALBUMS, IDX_ALBUM_PICKER, IDX_CONFIRM, IDX_GALLERY, IDX_TEXT_DIALOG, IDX_VIEWER};
    use kubuno_mobile_render::{input_set_value, TapEvent};

    fn tap(handler: &str, item: Option<usize>) -> TapEvent {
        TapEvent { name: None, handler: handler.into(), x: 0.0, y: 0.0, text: None, key: None, item }
    }

    fn photo_json(id: &str) -> String {
        format!(r#"{{"id":"{id}","original_name":"{id}.jpg","mime_type":"image/jpeg","size_bytes":10,"created_at":"2026-10-10T08:00:00Z","has_thumbnail":false,"has_preview":false}}"#)
    }

    fn mock() -> testing::Mock {
        testing::serve(|method, path, _| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") => (200, format!(r#"{{"photos":[{},{}]}}"#, photo_json("p0"), photo_json("p1"))),
            ("GET", "/api/v1/photos/albums") => (
                200,
                r#"{"albums":[{"id":"a1","name":"Vacances","photo_count":2,"cover_photo_id":"p0"},{"id":"a2","name":"Famille","photo_count":0},{"id":"a3","name":"Rando","photo_count":1}]}"#.into(),
            ),
            ("GET", "/api/v1/photos/p0/thumbnail") => (200, "not a jpeg".into()),
            ("GET", "/api/v1/photos/albums/a1/photos") => (200, format!(r#"{{"photos":[{},{}]}}"#, photo_json("p0"), photo_json("p1"))),
            ("POST", "/api/v1/photos/albums") => (201, r#"{"album":{"id":"a9","name":"Neuf","photo_count":0}}"#.into()),
            ("POST", "/api/v1/photos/albums/a2/photos") => (200, r#"{"added":1}"#.into()),
            ("POST", "/api/v1/photos/albums/a9/photos") => (200, r#"{"added":1}"#.into()),
            _ => (200, "{}".into()),
        })
    }

    fn begin(mock: &testing::Mock) {
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 2));
    }

    fn seen(mock: &testing::Mock, method: &str, target: &str) -> Option<testing::Seen> {
        mock.seen().into_iter().find(|r| r.method == method && r.target == target)
    }

    fn open_first_album(mock: &testing::Mock) {
        on_event(&tap("show_albums", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.list.len() == 3));
        on_event(&tap("open_album_0", Some(0)));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.photos.len() == 2));
        assert_eq!(view_index(), IDX_ALBUM);
        let _ = mock;
    }

    #[test]
    fn the_albums_tab_lists_cards_two_per_row_with_their_counts() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        on_event(&tap("show_albums", None));
        assert_eq!(view_index(), IDX_ALBUMS);
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.list.len() == 3));
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        let rows = scope.items("album_rows").expect("rows");
        assert_eq!(rows.len(), 2, "three albums make two rows of two");
        assert_eq!((rows[0].text("a0_name"), rows[0].text("a0_count")), (Some("Vacances"), Some("2 éléments")));
        assert_eq!((rows[0].text("a1_name"), rows[0].text("a1_count")), (Some("Famille"), Some("Vide")));
        assert_eq!(rows[1].text("a1_has"), Some(""), "the last row has an empty second card");
        assert_eq!(rows[1].text("a0_no_cover"), Some("1"));
        // The cover thumbnail of the first album is requested (once its bytes are registered the card shows it).
        testing::wait_until(|| seen(&mock, "GET", "/api/v1/photos/p0/thumbnail").is_some());
        on_event(&tap("show_photos", None));
        assert_eq!(view_index(), IDX_GALLERY);
    }

    #[test]
    fn a_card_opens_its_album_and_the_viewer_pages_over_it() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        open_first_album(&mock);
        assert_eq!(STATE.with(|s| s.borrow().albums.photos_status.clone()), "");
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!((scope.text("album_title"), scope.text("album_footer")), (Some("Vacances"), Some("2 éléments")));
        crate::open_photo(Some(0), 1);
        assert_eq!(view_index(), IDX_VIEWER);
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.text("v_in_album"), Some("1"));
        assert_eq!(scope.text("v_counter"), Some("2 / 2"));
        crate::close_viewer();
        assert_eq!(view_index(), IDX_ALBUM);
        on_event(&tap("close_album", None));
        assert_eq!(view_index(), IDX_ALBUMS);
    }

    #[test]
    fn a_new_album_is_named_in_a_dialog() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        on_event(&tap("show_albums", None));
        on_event(&tap("new_album", None));
        assert_eq!(view_index(), IDX_TEXT_DIALOG);
        input_set_value(DIALOG_FIELD, "   ");
        on_event(&tap("dialog_ok", None));
        assert!(STATE.with(|s| s.borrow().dialog_error.contains("nom")), "an empty name is refused before any call");
        assert!(seen(&mock, "POST", "/api/v1/photos/albums").is_none());
        input_set_value(DIALOG_FIELD, " Neuf ");
        on_event(&tap("dialog_ok", None));
        testing::wait_until(|| view_index() == IDX_ALBUMS);
        assert_eq!(seen(&mock, "POST", "/api/v1/photos/albums").expect("create").json()["name"], "Neuf");
    }

    #[test]
    fn an_album_is_renamed_and_deleted_after_confirmation() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        open_first_album(&mock);
        on_event(&tap("rename_album", None));
        assert_eq!(view_index(), IDX_TEXT_DIALOG);
        input_set_value(DIALOG_FIELD, "Été");
        on_event(&tap("dialog_ok", None));
        testing::wait_until(|| view_index() == IDX_ALBUM);
        assert_eq!(seen(&mock, "PATCH", "/api/v1/photos/albums/a1").expect("rename").json()["name"], "Été");
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.text("album_title"), Some("Été"));
        on_event(&tap("delete_album", None));
        assert_eq!(view_index(), IDX_CONFIRM);
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.text("confirm_title"), Some("Supprimer l'album ?"));
        on_event(&tap("close_dialog", None));
        assert!(seen(&mock, "DELETE", "/api/v1/photos/albums/a1").is_none(), "cancelling deletes nothing");
        on_event(&tap("delete_album", None));
        on_event(&tap("confirm_yes", None));
        testing::wait_until(|| view_index() == IDX_ALBUMS);
        assert!(seen(&mock, "DELETE", "/api/v1/photos/albums/a1").is_some());
    }

    #[test]
    fn the_viewer_adds_the_photo_to_an_album_through_the_picker() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        crate::open_photo(Some(0), 0);
        on_event(&tap("add_to_album", None));
        assert_eq!(view_index(), IDX_ALBUM_PICKER);
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.list.len() == 3));
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.items("picker_rows").map(<[_]>::len), Some(3));
        on_event(&tap("pick_album", Some(1)));
        testing::wait_until(|| view_index() == IDX_VIEWER);
        assert_eq!(seen(&mock, "POST", "/api/v1/photos/albums/a2/photos").expect("add").json()["photo_ids"][0], "p0");
        assert_eq!(STATE.with(|s| s.borrow().note.clone()), "Ajouté à « Famille ».");
        // Leaving the picker with the back button changes nothing.
        on_event(&tap("add_to_album", None));
        on_event(&tap("close_picker", None));
        assert_eq!(view_index(), IDX_VIEWER);
    }

    #[test]
    fn a_new_album_can_be_made_from_the_picker_with_the_photo_in_it() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        crate::open_photo(Some(0), 0);
        on_event(&tap("add_to_album", None));
        on_event(&tap("new_album_with_photo", None));
        assert_eq!(view_index(), IDX_TEXT_DIALOG);
        input_set_value(DIALOG_FIELD, "Neuf");
        on_event(&tap("dialog_ok", None));
        testing::wait_until(|| view_index() == IDX_VIEWER);
        assert_eq!(seen(&mock, "POST", "/api/v1/photos/albums/a9/photos").expect("add").json()["photo_ids"][0], "p0");
        let cover = seen(&mock, "PATCH", "/api/v1/photos/albums/a9").expect("cover");
        assert_eq!(cover.json()["cover_photo_id"], "p0");
        assert_eq!(STATE.with(|s| s.borrow().note.clone()), "Ajouté à « Neuf ».");
    }

    #[test]
    fn a_photo_leaves_an_album_without_leaving_the_library_and_can_become_its_cover() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        open_first_album(&mock);
        crate::open_photo(Some(0), 1); // p1
        on_event(&tap("set_cover", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().note == "Couverture définie."));
        assert_eq!(seen(&mock, "PATCH", "/api/v1/photos/albums/a1").expect("cover").json()["cover_photo_id"], "p1");
        on_event(&tap("remove_from_album", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.photos.len() == 1));
        assert!(seen(&mock, "DELETE", "/api/v1/photos/albums/a1/photos/p1").is_some());
        assert_eq!(STATE.with(|s| s.borrow().photos.len()), 2, "the library still has it");
        assert_eq!(STATE.with(|s| s.borrow().viewed().map(|p| p.id.clone())), Some("p0".into()), "the viewer moves on");
        assert_eq!(STATE.with(|s| s.borrow().albums.open.as_ref().map(|a| a.photo_count)), Some(1));
    }

    #[test]
    fn a_failing_albums_call_says_so_and_names_are_validated() {
        assert_eq!(clean_name("  Été 2026 "), Ok("Été 2026".to_string()));
        assert!(clean_name("").is_err());
        assert!(clean_name(&"x".repeat(NAME_MAX + 1)).is_err());
        let _ui = testing::ui_lock();
        let mock = testing::serve(|method, path, _| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") => (200, r#"{"photos":[]}"#.into()),
            ("GET", "/api/v1/photos/albums") => (500, "{}".into()),
            _ => (200, "{}".into()),
        });
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        on_event(&tap("show_albums", None));
        testing::wait_until(|| STATE.with(|s| s.borrow().albums.status.starts_with("Impossible de charger")));
        assert_eq!(view_index(), IDX_ALBUMS);
    }
}
