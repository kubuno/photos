//! Kubuno Photos for mobile - the app, portable (no OS, no window system).
//!
//! The app is a set of `.kbview` screens (`views/`, edited in Visual Studio like every Kubuno view) rendered by the
//! shared Kubuno mobile renderer (`kubuno-mobile-render`, core repository), plus the two controls the renderer does
//! not draw itself: the gallery tile and the viewer's picture ([`controls`], host controls). The account comes from the
//! core: the shared sign-in screens (`kubuno-mobile-signin`) and the session (`kubuno-mobile-account`). The Android and
//! iOS entry points (`../android`, `../ios`) hand [`APP`] to the shared shell of their OS.
//!
//! This module is the view-model: it holds the app state on the UI thread, runs the real Photos server calls off it
//! ([`net`]), and publishes the state to the data-bound screens. The actions that change something (favourite, trash,
//! description, and the following passes) live in [`actions`].
// Clippy on the Android target wrongly reports the (already `const`) thread-local initializers as non-const.
#![allow(clippy::missing_const_for_thread_local)]

mod actions;
mod albums;
mod controls;
mod imaging;
mod net;
mod platform;
mod search;
mod selection;
mod share;
#[cfg(test)]
mod testing;
mod transfers;
mod upload;

use std::cell::RefCell;

use kubuno_mobile_account::{platform_store, spawn, ApiClient, ApiError, ErrorClass, Session};
use kubuno_mobile_render::tiny_skia::Pixmap;
use kubuno_mobile_render::{post_ui, register_image, set_data, App, Scope, TapEvent};

pub use share::{set_clipboard_hook, set_share_hook};
pub use transfers::upload_files;
pub use upload::{set_capture_hook, set_picker, CaptureKind, PickedFile, Reader};

use controls::thumbs::{self, Cell, COLS};
use controls::photo_view;
use imaging::{ImageError, LoadError};
use net::Photo;

/// The `gallery.kbview` screen: the library as a grid of thumbnails.
pub const GALLERY: &str = include_str!("views/gallery.kbview");
/// The `album.kbview` screen.
pub const ALBUM: &str = include_str!("views/album.kbview");
/// The `albums.kbview` screen.
pub const ALBUMS: &str = include_str!("views/albums.kbview");
/// The `create.kbview` screen.
pub const CREATE: &str = include_str!("views/create.kbview");
/// The `onboarding.kbview` screen.
pub const ONBOARDING: &str = include_str!("views/onboarding.kbview");
/// The `search.kbview` screen.
pub const SEARCH: &str = include_str!("views/search.kbview");
/// The `viewer.kbview` screen: one photo, full screen.
pub const VIEWER: &str = include_str!("views/viewer.kbview");
/// The `account.kbview` screen: the signed-in account and sign-out.
pub const ACCOUNT: &str = include_str!("views/account.kbview");

/// The `confirm_dialog.kbview` screen: confirming a destructive action.
pub const CONFIRM_DIALOG: &str = include_str!("views/confirm_dialog.kbview");
/// The `text_dialog.kbview` screen: asking for a short text (a description, a name).
pub const TEXT_DIALOG: &str = include_str!("views/text_dialog.kbview");
/// The `album_picker.kbview` screen: choosing the album a photo goes into.
pub const ALBUM_PICKER: &str = include_str!("views/album_picker.kbview");
/// The `share.kbview` screen: the public link and the original of a photo.
pub const SHARE: &str = include_str!("views/share.kbview");
/// The `transfers.kbview` screen: the uploads of this session.
pub const TRANSFERS: &str = include_str!("views/transfers.kbview");

/// Where each wired screen sits in [`VIEWS`].
const IDX_GALLERY: usize = 0;
const IDX_ALBUM: usize = 1;
const IDX_ALBUMS: usize = 2;
const IDX_CREATE: usize = 3;
const IDX_SEARCH: usize = 5;
const IDX_VIEWER: usize = 6;
const IDX_ACCOUNT: usize = 7;
const IDX_CONFIRM: usize = 8;
const IDX_TEXT_DIALOG: usize = 9;
const IDX_ALBUM_PICKER: usize = 10;
const IDX_TRANSFERS: usize = 11;
const IDX_SHARE: usize = 12;
/// Where the shared sign-in screens start in [`VIEWS`].
const SIGNIN_FIRST: usize = 13;

/// Every screen: the app's own (the gallery first; the screens not wired yet stay for the next passes), then the
/// shared sign-in screens of the core.
pub const VIEWS: &[&str] = &[
    GALLERY,
    ALBUM,
    ALBUMS,
    CREATE,
    ONBOARDING,
    SEARCH,
    VIEWER,
    ACCOUNT,
    CONFIRM_DIALOG,
    TEXT_DIALOG,
    ALBUM_PICKER,
    TRANSFERS,
    SHARE,
    kubuno_mobile_signin::SERVER,
    kubuno_mobile_signin::LOGIN,
    kubuno_mobile_signin::TOTP,
];

/// The sample photos the not-yet-wired design screens show (`Image="…"`), embedded JPEGs (see
/// `assets/photos/README.md`). The gallery and the viewer show the account's own photos instead.
const IMAGES: &[(&str, &[u8])] = &[
    ("hero1", include_bytes!("assets/photos/hero1.jpg")),
    ("hero2", include_bytes!("assets/photos/hero2.jpg")),
    ("p01", include_bytes!("assets/photos/p01.jpg")),
    ("p02", include_bytes!("assets/photos/p02.jpg")),
    ("p03", include_bytes!("assets/photos/p03.jpg")),
    ("p04", include_bytes!("assets/photos/p04.jpg")),
    ("p05", include_bytes!("assets/photos/p05.jpg")),
    ("p06", include_bytes!("assets/photos/p06.jpg")),
    ("p07", include_bytes!("assets/photos/p07.jpg")),
    ("p08", include_bytes!("assets/photos/p08.jpg")),
    ("p09", include_bytes!("assets/photos/p09.jpg")),
    ("p10", include_bytes!("assets/photos/p10.jpg")),
    ("p11", include_bytes!("assets/photos/p11.jpg")),
    ("p12", include_bytes!("assets/photos/p12.jpg")),
];

/// Which full-screen view is shown; the whole-screen navigation is the app's state machine (data bindings fill each
/// screen's dynamic text and lists).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Screen {
    SignIn,
    /// The grid of thumbnails.
    Gallery,
    /// One photo ([`State::viewing`]).
    Viewer,
    Account,
    /// The Créer tab: take a photo, film, import from the device.
    Create,
    /// The uploads of this session.
    Transfers,
    /// The public link and the original of the photo on screen.
    Share,
    /// The Albums tab: the albums as cards.
    Albums,
    /// One album, full screen, as a grid.
    Album,
    /// Choosing the album the photo on screen goes into.
    AlbumPicker,
    /// The search: a keyword, a category and the results as a grid.
    Search,
    /// Confirming a destructive action ([`State::confirm`]).
    Confirm,
    /// Asking for a short text ([`State::dialog`]).
    TextDialog,
}

/// A destructive action waiting for the user's confirmation.
#[derive(Clone, Debug, PartialEq)]
enum Confirm {
    /// Move a photo to the trash.
    Trash { ids: Vec<String>, label: String },
    /// Delete a photo for good.
    DeleteForever { ids: Vec<String>, label: String },
    /// Delete an album (its photos stay in the library).
    DeleteAlbum { id: String, name: String },
}

/// What the text dialog asks for.
#[derive(Clone, Debug, PartialEq)]
enum Dialog {
    /// The description of a photo.
    Description { id: String },
    /// The name of a new album; `with_photo` goes into it.
    AlbumNew { with_photos: Vec<String> },
    /// The new name of an album.
    AlbumRename { id: String },
}

/// The app state, on the UI thread (the shell runs `setup`, the events and the rendering on one thread). Every change
/// is published to the renderer's data context with [`publish`]; background calls post their results back here.
struct State {
    screen: Screen,
    session: Option<Session>,
    account_label: String,
    account_email: String,
    account_username: String,
    account_server: String,

    /// The library loaded so far, newest first (the first page, plus every "load more").
    photos: Vec<Photo>,
    /// The loading / empty / error line above the grid.
    status: String,
    /// Bumped on every (re)load, so a late answer for a library already reloaded (or left) is ignored.
    list_gen: u64,
    /// Whether the server has more photos after the ones loaded.
    has_more: bool,
    /// Whether a "load more" is in flight.
    loading_more: bool,

    /// The photos the viewer pages over: a copy of the list it was opened from (the library, a search, an album).
    view_list: Vec<Photo>,
    /// The photo the viewer is on (an index into [`State::view_list`]).
    viewing: Option<usize>,
    /// The screen the viewer goes back to when it closes.
    view_return: Screen,
    /// Bumped each time the viewer changes photo or closes, so a late preview is ignored.
    preview_gen: u64,
    /// The one-line message of the last action that failed or needs saying, in the viewer.
    note: String,
    /// Whether the grid on screen is in selection mode, and the photos selected in it.
    selecting: bool,
    selected: std::collections::BTreeSet<String>,
    /// The grid screen the selection belongs to (a selection is ignored once another screen is on).
    sel_owner: Screen,
    /// The photos the album picker adds, and the screen it goes back to.
    pick_ids: Vec<String>,
    picker_return: Screen,
    /// The uploads of this session, and the line the transfers screen shows when there is something to say.
    share: share::ShareState,
    transfers: Vec<transfers::Transfer>,
    transfers_note: String,
    next_transfer: u64,
    /// The line of the Créer tab when a shell hook is missing.
    create_note: String,
    /// The albums screens.
    albums: albums::AlbumsState,
    /// The search screen.
    search: search::SearchState,
    /// Something came back from the trash since the library was loaded: reload it when the gallery is back.
    library_stale: bool,

    /// The screen the dialogs go back to.
    base: Screen,
    confirm: Option<Confirm>,
    dialog: Option<Dialog>,
    dialog_error: String,
}

impl State {
    const fn new() -> Self {
        State {
            screen: Screen::SignIn,
            session: None,
            account_label: String::new(),
            account_email: String::new(),
            account_username: String::new(),
            account_server: String::new(),
            photos: Vec::new(),
            status: String::new(),
            list_gen: 0,
            has_more: false,
            loading_more: false,
            view_list: Vec::new(),
            viewing: None,
            view_return: Screen::Gallery,
            preview_gen: 0,
            note: String::new(),
            selecting: false,
            selected: std::collections::BTreeSet::new(),
            sel_owner: Screen::Gallery,
            pick_ids: Vec::new(),
            picker_return: Screen::Viewer,
            share: share::ShareState::new(),
            transfers: Vec::new(),
            transfers_note: String::new(),
            next_transfer: 0,
            create_note: String::new(),
            albums: albums::AlbumsState::new(),
            search: search::SearchState::new(),
            library_stale: false,
            base: Screen::Gallery,
            confirm: None,
            dialog: None,
            dialog_error: String::new(),
        }
    }

    /// The screen whose grid is the one on screen or under the viewer and its dialogs.
    fn grid_owner(&self) -> Screen {
        let under = |screen: Screen| match screen {
            Screen::Viewer | Screen::Share => self.view_return,
            Screen::AlbumPicker if self.picker_return == Screen::Viewer => self.view_return,
            Screen::AlbumPicker => self.picker_return,
            other => other,
        };
        match self.screen {
            Screen::Confirm | Screen::TextDialog => under(self.base),
            other => under(other),
        }
    }

    /// End the selection mode (the user left the grid it was on).
    fn end_selection(&mut self) {
        self.selecting = false;
        self.selected.clear();
    }

    /// Whether the grid on screen is in selection mode.
    fn selection_on(&self) -> bool {
        self.selecting && self.sel_owner == self.grid_owner() && self.screen != Screen::Viewer
    }

    /// The photos the grid on screen shows: the library, or the results of the search.
    fn grid(&self) -> &[Photo] {
        match self.grid_owner() {
            Screen::Search => &self.search.results,
            Screen::Album => &self.albums.photos,
            _ => &self.photos,
        }
    }

    /// The photo the viewer is on.
    fn viewed(&self) -> Option<&Photo> {
        self.viewing.and_then(|i| self.view_list.get(i))
    }

    /// Run `f` on every list that may hold a copy of a photo, so a change shows everywhere at once.
    fn each_list(&mut self, mut f: impl FnMut(&mut Vec<Photo>)) {
        f(&mut self.photos);
        f(&mut self.view_list);
        f(&mut self.search.results);
        f(&mut self.albums.photos);
    }

    /// How many rows of [`COLS`] tiles the grid holds.
    fn rows(&self) -> usize {
        self.grid().len().div_ceil(COLS)
    }

    /// The line under the grid: the loading state, the action to load the next page, or the count.
    fn footer(&self) -> String {
        let n = self.photos.len();
        if self.loading_more {
            "Chargement…".into()
        } else if self.has_more {
            "Charger plus de photos".into()
        } else if n > 0 {
            format!("{n} photo{}", if n > 1 { "s" } else { "" })
        } else {
            String::new()
        }
    }
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State::new()) };
}

fn screen() -> Screen {
    STATE.with(|s| s.borrow().screen)
}

/// The authenticated API client of the current session, if signed in (cheap to clone, `Send`, moved into a worker).
fn api() -> Option<ApiClient> {
    STATE.with(|s| s.borrow().session.as_ref().map(|x| x.api.clone()))
}

/// Whether a transport error means the session is over (the refresh token was rejected): the user must sign in again.
/// Any other failure (offline, a server hiccup) leaves the session intact.
fn session_expired_error(e: &ApiError) -> bool {
    e.class() == ErrorClass::SessionExpired
}

/// The one or two letters an avatar shows for a name (`"Zoe Android"` gives `"ZA"`, `"zzandroid2"` gives `"Z"`).
fn initials(name: &str) -> String {
    let letters: String = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric())).take(2).collect();
    if letters.is_empty() {
        "?".to_string()
    } else {
        letters.to_uppercase()
    }
}

/// The server's host (`dev.kubuno.com`), without its scheme, for the account screen.
fn host_of(server: &str) -> String {
    server.split_once("://").map_or(server.to_string(), |(_, h)| h.to_string())
}

/// The data the screens bind to, built from the state (pure, so it is unit-tested).
fn build_scope(s: &State) -> Scope {
    let mut scope = Scope::new()
        .set("initials", initials(&s.account_label))
        .set("status", s.status.clone())
        .set("footer", s.footer())
        // One empty item per row: the renderer lays the row out, each tile paints itself (see `controls::thumbs`).
        .list("rows", (0..s.rows()).map(|_| Scope::new()).collect())
        // Account.
        .set("account_name", s.account_label.clone())
        .set("account_email", s.account_email.clone())
        .set("account_username", s.account_username.clone())
        .set("account_server", s.account_server.clone());

    scope = share::extend(transfers::extend(selection::extend(albums::extend(search::extend(actions::extend(scope, s), s), s), s), s), s);
    let viewed = s.viewing.and_then(|i| s.view_list.get(i).map(|p| (i, p)));
    if let Some((i, photo)) = viewed {
        let when = photo.instant();
        scope = scope
            .set("v_date", net::fmt_long_date(when).unwrap_or_else(|| "Date inconnue".into()))
            .set("v_time", net::fmt_time(when).unwrap_or_default())
            .set("v_counter", format!("{} / {}", i + 1, s.view_list.len()))
            .set("v_name", photo.display_name())
            .set("v_details", net::details_line(photo))
            .set("v_extra", net::where_line(photo))
            .set("v_desc", photo.description_text().unwrap_or_default())
            .set("prev_label", if i > 0 { "Précédente" } else { "" })
            .set("next_label", if i + 1 < s.view_list.len() { "Suivante" } else { "" });
    }
    scope
}

/// Publish the app state to the views (`{Bind …}` / `Repeater`). While signing in, the shared sign-in publishes its
/// own data instead.
fn publish() {
    if screen() == Screen::SignIn {
        return;
    }
    let scope = STATE.with(|s| build_scope(&s.borrow()));
    set_data(scope);
}

/// Tell the gallery tiles which photos they show (after the library changed).
fn sync_grid() {
    let (cells, slots) = STATE.with(|s| {
        let s = s.borrow();
        let cells: Vec<Cell> = s
            .grid()
            .iter()
            .map(|p| Cell {
                id: p.id.clone(),
                has_thumb: p.has_thumbnail,
                video: p.is_video(),
                starred: p.is_starred,
                selected: s.selection_on().then(|| s.selected.contains(&p.id)),
            })
            .collect();
        (cells, s.rows() * COLS)
    });
    thumbs::set_grid(cells, slots);
}

/// The index into [`VIEWS`] the current screen maps to (the shell renders this).
fn view_index() -> usize {
    match screen() {
        Screen::SignIn => SIGNIN_FIRST + kubuno_mobile_signin::view_index(),
        Screen::Gallery => IDX_GALLERY,
        Screen::Create => IDX_CREATE,
        Screen::Transfers => IDX_TRANSFERS,
        Screen::Share => IDX_SHARE,
        Screen::Albums => IDX_ALBUMS,
        Screen::Album => IDX_ALBUM,
        Screen::AlbumPicker => IDX_ALBUM_PICKER,
        Screen::Search => IDX_SEARCH,
        Screen::Viewer => IDX_VIEWER,
        Screen::Account => IDX_ACCOUNT,
        Screen::Confirm => IDX_CONFIRM,
        Screen::TextDialog => IDX_TEXT_DIALOG,
    }
}

/// Handle an event of the view on screen. While signing in, the shared sign-in handles it; otherwise this is the
/// app's whole interaction: opening a photo by the tile tapped (`open_N` names the column, `ev.item` the row of the
/// grid's repeater), paging through the viewer, reloading and loading more, the account and signing out.
fn on_event(ev: &TapEvent) {
    if screen() == Screen::SignIn {
        kubuno_mobile_signin::handle(ev);
        return;
    }
    match ev.handler.as_str() {
        "open_0" => open_photo(ev.item, 0),
        "open_1" => open_photo(ev.item, 1),
        "open_2" => open_photo(ev.item, 2),
        "open_3" => open_photo(ev.item, 3),
        "refresh" => reload(),
        "load_more" => load_more(),
        "close_viewer" => close_viewer(),
        "view_prev" => step_viewer(-1),
        "view_next" => step_viewer(1),
        "show_photos" => show_photos(),
        "show_albums" => albums::show(),
        "show_create" => transfers::show_create(),
        "show_transfers" => transfers::show_transfers(),
        "close_transfers" => transfers::show_create(),
        "create_photo" => transfers::capture(CaptureKind::Photo),
        "create_video" => transfers::capture(CaptureKind::Video),
        "create_import" => transfers::start_import(),
        "retry_transfer" => transfers::retry(ev.item),
        "clear_done" => transfers::clear_done(),
        "new_album" => albums::start_new(),
        "open_album_0" => albums::open(ev.item, 0),
        "open_album_1" => albums::open(ev.item, 1),
        "close_album" => albums::close(),
        "rename_album" => albums::start_rename(),
        "delete_album" => albums::ask_delete(),
        "refresh_albums" => albums::load(),
        "refresh_album" => albums::reload_open(),
        "add_to_album" => albums::open_picker(),
        "pick_album" => albums::pick(ev.item),
        "close_picker" => albums::close_picker(),
        "new_album_with_photo" => albums::start_new_with_photo(),
        "remove_from_album" => albums::remove_current(),
        "set_cover" => albums::set_cover_current(),
        "select_mode" => selection::enter(),
        "sel_cancel" => selection::cancel(),
        "sel_album" => selection::add_to_album(),
        "sel_unalbum" => selection::unalbum(),
        "sel_trash" => selection::ask_trash(),
        "sel_restore" => selection::restore(),
        "sel_delete" => selection::ask_delete(),
        "open_search" => search::open(),
        "close_search" => search::close(),
        "search_submit" => search::run(),
        "cat_starred" => search::toggle_category(net::Category::Starred),
        "cat_video" => search::toggle_category(net::Category::Video),
        "cat_trash" => search::toggle_category(net::Category::Trashed),
        "toggle_star" => actions::toggle_star(),
        "ask_trash" => actions::ask_trash(),
        "ask_delete" => actions::ask_delete(),
        "restore_photo" => actions::restore_photo(),
        "share_photo" => share::start(),
        "close_share" => share::close(),
        "copy_link" => share::copy_link(),
        "send_original" => share::send_original(),
        "edit_desc" => actions::start_description(),
        "confirm_yes" => actions::confirm_yes(),
        "dialog_ok" => actions::dialog_ok(),
        "close_dialog" => actions::close_dialog(),
        "open_account" => open_account(),
        "close_account" => close_account(),
        "sign_out" => sign_out(),
        _ => {}
    }
}

fn set_screen(next: Screen) {
    STATE.with(|s| s.borrow_mut().screen = next);
    publish();
}

/// The Photos tab: the library grid (what the other tabs go back to).
fn show_photos() {
    let stale = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        std::mem::take(&mut s.library_stale)
    });
    set_screen(Screen::Gallery);
    sync_grid();
    if stale {
        load_current();
    }
}

// ── The library ───────────────────────────────────────────────────────────────────────────────────────────────────

/// Reload the library from its first page when the status line is tapped (the loading line, the empty state and the
/// error line are all tappable; a tap on the blank line of a healthy library does nothing).
fn reload() {
    if STATE.with(|s| s.borrow().status.is_empty()) {
        return;
    }
    thumbs::retry_failed();
    load_current();
}

/// Load the first page of the library (`GET /?limit=&offset=0`): the loading line shows now; the real call runs on a
/// worker and posts the page back, which re-renders the grid. Called when a session opens and on reload.
fn load_current() {
    let Some(api) = api() else { return };
    let gen = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.list_gen = s.list_gen.wrapping_add(1);
        s.photos.clear();
        s.has_more = false;
        s.loading_more = false;
        s.viewing = None;
        s.view_list.clear();
        s.preview_gen = s.preview_gen.wrapping_add(1);
        if s.screen == Screen::Viewer {
            s.screen = Screen::Gallery;
        }
        s.status = "Chargement…".into();
        s.list_gen
    });
    photo_view::clear();
    sync_grid();
    publish();
    spawn(async move {
        let result = net::list_photos(&api, 0).await;
        post_ui(move || finish_load(gen, result));
    });
}

fn finish_load(gen: u64, result: Result<net::Page, ApiError>) {
    if STATE.with(|s| s.borrow().list_gen) != gen {
        return; // the library was reloaded (or the user signed out) meanwhile
    }
    match result {
        Ok(page) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            log::info!("KUBUNO: library loaded: {} photos, more={}", page.photos.len(), page.has_more);
            s.status = if page.photos.is_empty() { "Aucune photo pour le moment.".into() } else { String::new() };
            s.has_more = page.has_more;
            s.photos = page.photos;
        }),
        Err(e) if session_expired_error(&e) => return begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: library listing failed: {e}");
            STATE.with(|s| s.borrow_mut().status = "Impossible de charger vos photos. Touchez pour réessayer.".into());
        }
    }
    sync_grid();
    publish();
}

/// Load the next page of the library and append it to the grid.
fn load_more() {
    let Some(api) = api() else { return };
    let started = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.screen != Screen::Gallery || !s.has_more || s.loading_more {
            return None;
        }
        s.loading_more = true;
        Some((s.list_gen, s.photos.len()))
    });
    let Some((gen, offset)) = started else { return };
    publish();
    spawn(async move {
        let result = net::list_photos(&api, offset).await;
        post_ui(move || finish_more(gen, result));
    });
}

fn finish_more(gen: u64, result: Result<net::Page, ApiError>) {
    if STATE.with(|s| s.borrow().list_gen) != gen {
        return;
    }
    match result {
        Ok(page) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            // The library may have moved under the offset (a photo imported meanwhile): never show one twice.
            let known: std::collections::HashSet<String> = s.photos.iter().map(|p| p.id.clone()).collect();
            s.photos.extend(page.photos.into_iter().filter(|p| !known.contains(&p.id)));
            s.has_more = page.has_more;
            s.loading_more = false;
        }),
        Err(e) if session_expired_error(&e) => return begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: loading more photos failed: {e}");
            STATE.with(|s| s.borrow_mut().loading_more = false);
        }
    }
    sync_grid();
    publish();
}

// ── The viewer ────────────────────────────────────────────────────────────────────────────────────────────────────

/// A tile was tapped: open the photo at (`item` = the grid row, `col` = the column of the handler). A padding tile at
/// the end of the last row, or a tap outside any row, opens nothing.
fn open_photo(item: Option<usize>, col: usize) {
    let Some(row) = item else { return };
    let index = row * COLS + col;
    if STATE.with(|s| s.borrow().selection_on()) {
        return selection::toggle(index);
    }
    let opened = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if index >= s.grid().len() {
            return false;
        }
        s.view_list = s.grid().to_vec();
        s.viewing = Some(index);
        s.view_return = s.screen;
        s.note.clear();
        s.screen = Screen::Viewer;
        true
    });
    if opened {
        start_preview(index);
        publish();
    }
}

/// Move the viewer to the previous (`-1`) or next (`1`) photo of the library; nothing at either end.
fn step_viewer(delta: isize) {
    let moved = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let current = s.viewing?;
        let target = current.checked_add_signed(delta).filter(|&i| i < s.view_list.len())?;
        s.viewing = Some(target);
        s.note.clear();
        Some(target)
    });
    if let Some(index) = moved {
        start_preview(index);
        publish();
    }
}

/// Back from the viewer to the grid (which is still there; nothing is reloaded). The picture is released.
fn close_viewer() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.preview_gen = s.preview_gen.wrapping_add(1);
        s.viewing = None;
        s.view_list.clear();
        s.note.clear();
        s.screen = s.view_return;
    });
    photo_view::clear();
    sync_grid();
    publish();
}

/// Show the preview of the photo at `index`: a "loading" line now, the picture when the download ends. A video, or a
/// photo the server made no preview for, gets a note instead and nothing is fetched (the server would answer the
/// original file, which can be far bigger than the preview).
fn start_preview(index: usize) {
    let photo = STATE.with(|s| s.borrow().view_list.get(index).cloned());
    let Some(photo) = photo else { return };
    let gen = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.preview_gen = s.preview_gen.wrapping_add(1);
        s.preview_gen
    });
    if photo.is_video() {
        return photo_view::show_note("Lecture vidéo indisponible pour le moment.");
    }
    if !photo.has_preview {
        return photo_view::show_note("Aperçu indisponible pour cette photo.");
    }
    let Some(api) = api() else { return photo_view::show_note("Session fermée.") };
    photo_view::show_loading();
    log::info!("KUBUNO: photo opened: {}", photo.display_name());
    spawn(async move {
        let result = match net::preview(&api, &photo.id).await {
            Ok(bytes) => imaging::decode_limited(&bytes).map_err(LoadError::Image),
            Err(e) => Err(LoadError::Api(e)),
        };
        post_ui(move || finish_preview(gen, result));
    });
}

fn finish_preview(gen: u64, result: Result<Pixmap, LoadError>) {
    if STATE.with(|s| s.borrow().preview_gen) != gen {
        return; // another photo was opened (or the viewer closed) meanwhile
    }
    match result {
        Ok(image) => photo_view::show_image(image),
        Err(e) if e.is_session_expired() => begin_sign_in(),
        Err(LoadError::Api(e)) => {
            log::warn!("KUBUNO: preview failed: {e}");
            photo_view::show_note("Impossible de charger la photo. Réessayez plus tard.");
        }
        Err(LoadError::Image(e)) => {
            log::warn!("KUBUNO: preview not shown: {e:?}");
            photo_view::show_note(match e {
                ImageError::NotJpeg => "Format non pris en charge pour l'aperçu.",
                ImageError::TooLarge => "Photo trop grande pour l'aperçu.",
                ImageError::Undecodable => "Aperçu illisible.",
            });
        }
    }
}

// ── Account ─────────────────────────────────────────────────────────────────────────────────────────────────────

fn open_account() {
    STATE.with(|s| s.borrow_mut().screen = Screen::Account);
    publish();
}

fn close_account() {
    STATE.with(|s| s.borrow_mut().screen = Screen::Gallery);
    publish();
}

/// The session is over (a refresh token rejected while a control was loading): sign in again.
pub(crate) fn on_session_expired() {
    log::warn!("KUBUNO: the session has expired: sign in again");
    begin_sign_in();
}

/// Show the shared sign-in screens; the session comes back to [`signed_in`]. Whatever the previous account had on
/// screen, in memory or in the picture caches is dropped.
fn begin_sign_in() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.session = None;
        s.screen = Screen::SignIn;
        s.photos.clear();
        s.status.clear();
        s.has_more = false;
        s.loading_more = false;
        s.viewing = None;
        s.view_list.clear();
        s.search.reset();
        s.albums.reset();
        s.transfers.clear();
        s.share = share::ShareState::new();
        s.transfers_note.clear();
        s.create_note.clear();
        s.selecting = false;
        s.selected.clear();
        s.pick_ids.clear();
        s.library_stale = false;
        s.confirm = None;
        s.dialog = None;
        s.dialog_error.clear();
        s.note.clear();
        s.list_gen = s.list_gen.wrapping_add(1);
        s.preview_gen = s.preview_gen.wrapping_add(1);
    });
    photo_view::clear();
    thumbs::reset();
    kubuno_mobile_signin::start("Kubuno Photos", signed_in);
}

/// A session is open (just signed in, or restored at launch): show the gallery and load the library.
fn signed_in(session: Session) {
    log::info!("KUBUNO: Photos session for {} on {}", session.account.label, session.account.server);
    thumbs::set_api(Some(session.api.clone()));
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.account_label = session.account.label.clone();
        s.account_server = host_of(&session.account.server);
        s.account_email.clear();
        s.account_username.clear();
        s.session = Some(session);
        s.screen = Screen::Gallery;
    });
    load_current();
    refresh_profile();
}

/// Fetch the user's profile through the session (`GET /api/v1/me`, refreshing the access token when needed): it keeps
/// the account name current and proves the session works. An expired session sends the user back to sign in.
fn refresh_profile() {
    let Some(session) = STATE.with(|s| s.borrow().session.clone()) else { return };
    spawn(async move {
        let result = session.me().await;
        post_ui(move || match result {
            Ok(user) => {
                log::info!("KUBUNO: profile OK ({})", user.label());
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    s.account_label = user.label();
                    s.account_email = user.email.clone().unwrap_or_default();
                    s.account_username = user.username.clone().unwrap_or_default();
                });
                publish();
            }
            Err(e) if e.is_session_expired() => on_session_expired(),
            // Offline or a server hiccup: the session stays, the last known name too.
            Err(e) => log::warn!("KUBUNO: profile not refreshed: {e}"),
        });
    });
}

/// Sign out: close the server session (best effort), forget the account here, back to the sign-in screens.
fn sign_out() {
    let Some(session) = STATE.with(|s| s.borrow_mut().session.take()) else { return begin_sign_in() };
    spawn(async move {
        let result = session.sign_out(platform_store()).await;
        post_ui(move || {
            if let Err(e) = result {
                log::warn!("KUBUNO: sign-out: {e}");
            }
            log::info!("KUBUNO: signed out");
            begin_sign_in();
        });
    });
}

/// Register what the app's screens need from the renderer (the host controls, the sample photos of the screens not
/// wired yet), then reopen the last session (or start the sign-in). The shell calls it once, on its UI thread, after
/// installing the OS secret store and before the first frame (through [`APP`]); a tool rendering the views off-device
/// calls it first too.
pub fn setup() {
    controls::register();
    platform::install_hooks();
    for (key, jpeg) in IMAGES {
        register_image(key, jpeg);
    }
    match Session::restore_last(platform_store()) {
        Ok(Some(session)) => signed_in(session),
        Ok(None) => begin_sign_in(),
        Err(e) => {
            log::error!("KUBUNO: cannot restore the session: {e}");
            begin_sign_in();
        }
    }
}

/// The Kubuno Photos app, as the shells run it: its screens, the setup, and the navigation wiring (the shell asks
/// [`view_index`] which screen to show and hands events to [`on_event`]).
pub const APP: App =
    App { id: "photos", label: "Kubuno Photos", views: VIEWS, setup, on_event: Some(on_event), view_index: Some(view_index) };

#[cfg(test)]
mod tests {
    use super::*;
    use kubuno_mobile_render::tiny_skia::{Color, Pixmap};
    use kubuno_mobile_render::{render_view, scroll_by, view_hits, view_targets};

    /// Reset the state between tests (each test runs on its own thread, so the thread-locals start empty, but a test
    /// that builds a library starts from a known state).
    fn reset() {
        STATE.with(|s| *s.borrow_mut() = State::new());
        thumbs::reset();
        photo_view::clear();
    }

    fn photo(i: usize) -> Photo {
        Photo {
            id: format!("p{i}"),
            filename: format!("p{i}.jpg"),
            original_name: format!("IMG_{i:04}.jpg"),
            mime_type: "image/jpeg".into(),
            size_bytes: 3_250_000,
            width: Some(4032),
            height: Some(3024),
            taken_at: Some("2026-10-09T14:05:12.123456Z".into()),
            created_at: "2026-10-10T08:00:00Z".into(),
            camera_make: Some("Google".into()),
            camera_model: Some("Pixel 8".into()),
            gps_lat: Some(48.8566),
            gps_lon: Some(2.3522),
            has_thumbnail: true,
            has_preview: true,
            is_starred: false,
            is_trashed: false,
            description: None,
        }
    }

    /// A gallery state with `n` photos loaded.
    fn browse(n: usize) {
        reset();
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.screen = Screen::Gallery;
            s.account_label = "Zoe Android".into();
            s.photos = (0..n).map(photo).collect();
        });
        sync_grid();
    }

    fn scope() -> Scope {
        STATE.with(|s| build_scope(&s.borrow()))
    }

    #[test]
    fn every_screen_renders() {
        let _ui = testing::ui_lock();
        setup();
        upload::clear_hooks();
        share::clear_hooks();
        for src in VIEWS {
            assert!(render_view(src, 1080, 2340, None, None).is_some());
        }
    }

    #[test]
    fn the_screen_indexes_point_at_their_views() {
        assert_eq!(VIEWS[IDX_GALLERY], GALLERY);
        assert_eq!(VIEWS[IDX_VIEWER], VIEWER);
        assert_eq!(VIEWS[IDX_ACCOUNT], ACCOUNT);
        assert_eq!(VIEWS[IDX_CONFIRM], CONFIRM_DIALOG);
        assert_eq!(VIEWS[IDX_TEXT_DIALOG], TEXT_DIALOG);
        assert_eq!(VIEWS[SIGNIN_FIRST], kubuno_mobile_signin::SERVER);
        assert_eq!(VIEWS.len(), SIGNIN_FIRST + 3);
    }

    #[test]
    fn every_sample_image_decodes() {
        for (key, jpeg) in IMAGES {
            assert!(kubuno_mobile_render::decode_jpeg(jpeg).is_some(), "{key} decodes");
        }
    }

    #[test]
    fn a_launch_without_an_account_opens_the_sign_in() {
        reset();
        assert_eq!(screen(), Screen::SignIn);
        assert_eq!(view_index(), SIGNIN_FIRST, "the server screen of the shared sign-in");
    }

    #[test]
    fn the_scope_has_one_row_per_four_photos_and_a_footer() {
        browse(10);
        let sc = scope();
        assert_eq!(sc.items("rows").map(<[_]>::len), Some(3), "10 photos make 3 rows of 4 tiles");
        assert_eq!(sc.text("footer"), Some("10 photos"));
        assert_eq!(sc.text("initials"), Some("ZA"));
        assert_eq!(sc.text("status"), Some(""));
        browse(1);
        assert_eq!(scope().text("footer"), Some("1 photo"));
        browse(0);
        assert_eq!(scope().items("rows").map(<[_]>::len), Some(0));
        assert_eq!(scope().text("footer"), Some(""));
    }

    #[test]
    fn the_footer_offers_the_next_page_and_shows_it_loading() {
        browse(8);
        STATE.with(|s| s.borrow_mut().has_more = true);
        assert_eq!(scope().text("footer"), Some("Charger plus de photos"));
        STATE.with(|s| s.borrow_mut().loading_more = true);
        assert_eq!(scope().text("footer"), Some("Chargement…"));
    }

    #[test]
    fn tapping_a_tile_opens_that_photo_in_the_viewer() {
        browse(10);
        open_photo(Some(1), 2); // row 1, column 2 = the 7th photo
        assert_eq!(screen(), Screen::Viewer);
        assert_eq!(view_index(), IDX_VIEWER);
        assert_eq!(STATE.with(|s| s.borrow().viewing), Some(6));
        let sc = scope();
        assert_eq!(sc.text("v_counter"), Some("7 / 10"));
        assert_eq!(sc.text("v_name"), Some("IMG_0006.jpg"));
        assert_eq!(sc.text("v_date"), Some("Ven. 9 octobre 2026"));
        assert_eq!(sc.text("v_time"), Some("14:05"));
        assert_eq!(sc.text("v_details"), Some("4032×3024 · 3,1 Mo · JPEG"));
        assert_eq!(sc.text("v_extra"), Some("Google Pixel 8 · 48.85660, 2.35220"));
        assert_eq!(sc.text("prev_label"), Some("Précédente"));
        assert_eq!(sc.text("next_label"), Some("Suivante"));
        // No session here, so no download starts: the picture box still says why there is no picture.
        assert_eq!(photo_view::state_name(), "note");
    }

    #[test]
    fn a_tap_that_names_no_photo_opens_nothing() {
        browse(10);
        open_photo(None, 0); // outside any row
        open_photo(Some(2), 2); // the padding tile after the 10th photo
        open_photo(Some(9), 0); // a row that does not exist
        assert_eq!(screen(), Screen::Gallery);
        assert_eq!(STATE.with(|s| s.borrow().viewing), None);
        open_photo(Some(2), 1); // the 10th photo, the last one
        assert_eq!(STATE.with(|s| s.borrow().viewing), Some(9));
    }

    #[test]
    fn the_viewer_steps_through_the_library_and_stops_at_both_ends() {
        browse(3);
        open_photo(Some(0), 0);
        assert_eq!(scope().text("prev_label"), Some(""), "nothing before the first photo");
        step_viewer(-1);
        assert_eq!(STATE.with(|s| s.borrow().viewing), Some(0));
        step_viewer(1);
        step_viewer(1);
        assert_eq!(STATE.with(|s| s.borrow().viewing), Some(2));
        assert_eq!(scope().text("next_label"), Some(""), "nothing after the last photo");
        assert_eq!(scope().text("v_counter"), Some("3 / 3"));
        step_viewer(1);
        assert_eq!(STATE.with(|s| s.borrow().viewing), Some(2));
    }

    #[test]
    fn closing_the_viewer_returns_to_the_grid_and_releases_the_picture() {
        browse(3);
        open_photo(Some(0), 1);
        photo_view::show_image(Pixmap::new(8, 8).expect("pixmap"));
        close_viewer();
        assert_eq!(screen(), Screen::Gallery);
        assert_eq!(view_index(), IDX_GALLERY);
        assert_eq!(photo_view::state_name(), "empty");
        assert_eq!(STATE.with(|s| s.borrow().photos.len()), 3, "the library is still there");
    }

    #[test]
    fn a_video_and_a_photo_without_preview_get_a_note_not_a_download() {
        browse(2);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.photos[0].mime_type = "video/mp4".into();
            s.photos[1].has_preview = false;
            s.view_list = s.photos.clone();
        });
        start_preview(0);
        assert_eq!(photo_view::state_name(), "note");
        start_preview(1);
        assert_eq!(photo_view::state_name(), "note");
    }

    #[test]
    fn a_late_preview_for_a_photo_already_left_is_ignored() {
        browse(3);
        open_photo(Some(0), 0);
        let gen = STATE.with(|s| s.borrow().preview_gen);
        photo_view::show_loading();
        finish_preview(gen.wrapping_sub(1), Ok(Pixmap::new(4, 4).expect("pixmap")));
        assert_eq!(photo_view::state_name(), "loading", "a stale answer changes nothing");
        finish_preview(gen, Ok(Pixmap::new(4, 4).expect("pixmap")));
        assert_eq!(photo_view::state_name(), "image");
    }

    #[test]
    fn a_failed_preview_says_why_and_does_not_sign_the_user_out() {
        browse(1);
        open_photo(Some(0), 0);
        let gen = STATE.with(|s| s.borrow().preview_gen);
        finish_preview(gen, Err(LoadError::Image(ImageError::NotJpeg)));
        assert_eq!(photo_view::state_name(), "note");
        finish_preview(gen, Err(LoadError::Api(ApiError::Network { message: "offline".into(), maybe_sent: false })));
        assert_eq!(photo_view::state_name(), "note");
        assert_eq!(screen(), Screen::Viewer, "an offline error keeps the session and the screen");
    }

    #[test]
    fn a_late_listing_for_a_library_already_reloaded_is_ignored() {
        browse(0);
        STATE.with(|s| s.borrow_mut().list_gen = 5);
        finish_load(4, Ok(net::Page { photos: vec![photo(0)], has_more: false }));
        assert!(STATE.with(|s| s.borrow().photos.is_empty()));
        finish_load(5, Ok(net::Page { photos: vec![photo(0), photo(1)], has_more: true }));
        assert_eq!(STATE.with(|s| s.borrow().photos.len()), 2);
        assert_eq!(scope().text("footer"), Some("Charger plus de photos"));
        assert_eq!(scope().text("status"), Some(""));
    }

    #[test]
    fn an_empty_library_and_a_failed_listing_say_so() {
        browse(0);
        STATE.with(|s| s.borrow_mut().list_gen = 1);
        finish_load(1, Ok(net::Page::default()));
        assert_eq!(scope().text("status"), Some("Aucune photo pour le moment."));
        STATE.with(|s| s.borrow_mut().list_gen = 2);
        finish_load(2, Err(ApiError::Network { message: "offline".into(), maybe_sent: false }));
        assert!(scope().text("status").is_some_and(|t| t.starts_with("Impossible de charger")));
        assert_eq!(screen(), Screen::Gallery, "an offline error does not sign the user out");
    }

    #[test]
    fn loading_more_appends_the_next_page_without_repeating_a_photo() {
        browse(3);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.has_more = true;
            s.loading_more = true;
            s.list_gen = 7;
        });
        // The page overlaps the library by one photo (one was imported meanwhile).
        finish_more(7, Ok(net::Page { photos: vec![photo(2), photo(3), photo(4)], has_more: false }));
        let ids: Vec<String> = STATE.with(|s| s.borrow().photos.iter().map(|p| p.id.clone()).collect());
        assert_eq!(ids, vec!["p0", "p1", "p2", "p3", "p4"]);
        assert_eq!(scope().text("footer"), Some("5 photos"));
        assert!(!STATE.with(|s| s.borrow().loading_more));
        // A stale answer changes nothing.
        finish_more(6, Ok(net::Page { photos: vec![photo(9)], has_more: true }));
        assert_eq!(STATE.with(|s| s.borrow().photos.len()), 5);
    }

    #[test]
    fn a_failed_load_more_lets_the_user_try_again() {
        browse(3);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.has_more = true;
            s.loading_more = true;
        });
        finish_more(0, Err(ApiError::Network { message: "offline".into(), maybe_sent: false }));
        assert!(!STATE.with(|s| s.borrow().loading_more));
        assert_eq!(scope().text("footer"), Some("Charger plus de photos"), "the action is back");
    }

    #[test]
    fn reload_only_acts_on_a_visible_status_line() {
        browse(3);
        reload(); // a healthy library: the blank line does nothing (and there is no session to reload with anyway)
        assert_eq!(STATE.with(|s| s.borrow().photos.len()), 3);
    }

    #[test]
    fn initials_come_from_the_name() {
        assert_eq!(initials("Zoe Android"), "ZA");
        assert_eq!(initials("zzandroid2"), "Z");
        assert_eq!(initials("  "), "?");
        assert_eq!(initials("Élodie Martin Dupont"), "ÉM");
        assert_eq!(host_of("https://dev.kubuno.com"), "dev.kubuno.com");
    }

    // ── The paint order the tiles rely on, against the real engine ──────────────────────────────────────────────

    /// A tile of one solid colour, a different one for each photo.
    fn solid(i: usize, w: u32, h: u32) -> Pixmap {
        // 37 and 91 are odd, so the red and the green channel are both different for every photo below 256.
        let (r, g, b) = ((37 * i + 20) % 256, (91 * i + 30) % 256, (53 * i + 60) % 256);
        let mut pm = Pixmap::new(w, h).expect("pixmap");
        pm.fill(Color::from_rgba8(r as u8, g as u8, b as u8, 255));
        pm
    }

    fn colour_at(pm: &Pixmap, x: f32, y: f32) -> (u8, u8, u8) {
        let p = pm.pixel(x as u32, y as u32).expect("pixel inside the frame");
        (p.red(), p.green(), p.blue())
    }

    /// Render the gallery with a solid tile stored for every photo, and check that each tap target of the grid sits on
    /// the tile of the photo that tap opens (`row * COLS + col`). `scroll` drags the grid up by that many pixels first.
    fn check_tiles_match_taps(n: usize, scroll: f32) {
        browse(n);
        controls::register();
        publish();
        // The first frame lets the tiles learn their pixel size (and paints placeholders).
        render_view(GALLERY, 1080, 2340, None, None).expect("render");
        let (w, h) = thumbs::test_cell_px().expect("the tile size is recorded while painting");
        for i in 0..n {
            thumbs::test_store(&format!("p{i}"), solid(i, w, h));
        }
        if scroll != 0.0 {
            let (_, scrolls) = view_targets(GALLERY, 1080, 2340, None, None);
            let area = scrolls.first().expect("the grid scrolls");
            assert!(scroll_by(area.id, -scroll), "the grid moved");
        }
        let frame = render_view(GALLERY, 1080, 2340, None, None).expect("render");
        let hits = view_hits(GALLERY, 1080, 2340, None, None);
        let mut checked = 0;
        let mut padding = 0;
        for hit in hits.iter().filter(|h| h.name.as_deref().is_some_and(|n| n.starts_with("cell"))) {
            let col: usize = hit.name.as_deref().and_then(|n| n.strip_prefix("cell")).and_then(|c| c.parse().ok()).expect("cell column");
            let row = hit.item.expect("a tile is inside the repeater");
            let index = row * COLS + col;
            let (cx, cy) = (hit.rect.x + hit.rect.w / 2.0, hit.rect.y + hit.rect.h / 2.0);
            // Only tiles the frame shows can be sampled (the grid is clipped to its scroll area).
            if cy < 0.0 || cy >= frame.height() as f32 {
                continue;
            }
            let got = colour_at(&frame, cx, cy);
            if index < n {
                let want = colour_at(&solid(index, 1, 1), 0.0, 0.0);
                assert_eq!(got, want, "the tile under the tap target of photo {index} (row {row}, col {col}) shows that photo");
                checked += 1;
            } else {
                // The padding tile of the last row: nothing is painted, the page shows through.
                assert_eq!(got, (255, 255, 255), "padding tile {index} stays blank");
                padding += 1;
            }
        }
        assert!(checked >= 4, "several photo tiles were checked ({checked})");
        assert_eq!(padding, (COLS - n % COLS) % COLS, "the padding tiles of the last row were checked too");
    }

    #[test]
    fn painted_tiles_and_tap_targets_agree() {
        check_tiles_match_taps(10, 0.0);
    }

    #[test]
    fn painted_tiles_and_tap_targets_still_agree_after_scrolling() {
        // 40 photos = 10 rows, taller than the screen: rows below it are skipped while painting yet still counted.
        check_tiles_match_taps(40, 600.0);
    }

    #[test]
    fn a_grid_of_other_sizes_keeps_the_order() {
        check_tiles_match_taps(5, 0.0);
        check_tiles_match_taps(8, 0.0);
    }

    /// Render the wired screens with the sample photos as if they had come from the server, to PNG files, to look at the
    /// layout without a device:
    /// `KUBUNO_FONT=<font.ttf> KUBUNO_OUT=<dir> cargo test -p kubuno-photos-mobile-common -- --ignored render_wired`.
    #[test]
    #[ignore = "writes PNG files; needs KUBUNO_FONT and KUBUNO_OUT"]
    fn render_wired_screens_to_png() {
        use kubuno_mobile_render::FontHandle;
        let (Ok(font), Ok(out)) = (std::env::var("KUBUNO_FONT"), std::env::var("KUBUNO_OUT")) else { return };
        let font = FontHandle::from_bytes(std::fs::read(font).expect("read font"));
        std::fs::create_dir_all(&out).expect("create out dir");
        let shot = |name: &str, view: &str| {
            publish();
            let pm = render_view(view, 1080, 2340, Some(&font), None).expect("render");
            pm.save_png(std::path::Path::new(&out).join(format!("{name}.png"))).expect("save png");
        };
        // A library of 27 photos, the sample JPEGs standing in for the server's thumbnails.
        browse(27);
        controls::register();
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.has_more = true;
            s.photos[1].mime_type = "video/mp4".into();
            s.photos[4].is_starred = true;
            s.photos[2].description = Some("Le marché du dimanche, avec les amis venus de Lyon.".into());
        });
        sync_grid();
        publish();
        render_view(GALLERY, 1080, 2340, Some(&font), None).expect("render");
        let (w, h) = thumbs::test_cell_px().expect("tile size");
        for i in 0..27 {
            let (_, jpeg) = IMAGES[2 + i % 12];
            let src = imaging::decode_limited(jpeg).expect("sample decodes");
            thumbs::test_store(&format!("p{i}"), imaging::fit_cover(&src, w, h).expect("fit"));
        }
        shot("gallery", GALLERY);
        // The viewer on the third photo, with the sample hero standing in for its preview.
        open_photo(Some(0), 2);
        photo_view::show_image(imaging::decode_limited(IMAGES[0].1).expect("hero decodes"));
        shot("viewer", VIEWER);
        photo_view::show_note("Impossible de charger la photo. Réessayez plus tard.");
        shot("viewer-note", VIEWER);
        close_viewer();
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.account_label = "Zoe Android".into();
            s.account_email = "zzandroid2@kubuno.local".into();
            s.account_username = "zzandroid2".into();
            s.account_server = "dev.kubuno.com".into();
        });
        shot("account", ACCOUNT);
        // The loading and empty states of the gallery.
        browse(0);
        STATE.with(|s| s.borrow_mut().status = "Chargement…".into());
        shot("gallery-loading", GALLERY);
        STATE.with(|s| s.borrow_mut().status = "Aucune photo pour le moment.".into());
        shot("gallery-empty", GALLERY);
    }

    #[test]
    fn tiles_without_a_stored_picture_show_a_placeholder_not_a_hole() {
        browse(4);
        controls::register();
        publish();
        let frame = render_view(GALLERY, 1080, 2340, None, None).expect("render");
        let hits = view_hits(GALLERY, 1080, 2340, None, None);
        let hit = hits.iter().find(|h| h.name.as_deref() == Some("cell0")).expect("a tile");
        let got = colour_at(&frame, hit.rect.x + 4.0, hit.rect.y + 4.0);
        assert_eq!(got, (0xE8, 0xEA, 0xED), "the placeholder tone");
        assert_eq!(thumbs::test_cache_len(), 0);
    }
}
