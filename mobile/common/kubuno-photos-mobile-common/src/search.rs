//! Searching the library: a keyword field, the categories (favourites, videos, trash) and the results as a grid of
//! thumbnails that opens in the viewer. The search itself runs on the server (`GET /?search=…`); only the video
//! category is narrowed here, the server having no flag for it.

use kubuno_mobile_account::spawn;
use kubuno_mobile_render::{input_blur, input_focus, input_set_value, input_value, post_ui, Scope};

use crate::actions::flag;
use crate::net::{self, Category, Photo};
use crate::{api, begin_sign_in, load_current, publish, session_expired_error, sync_grid, Screen, State, STATE};

/// The keyword field of the search screen.
const FIELD: &str = "search_query";

const HINT: &str = "Saisissez un mot-clé ou choisissez une catégorie.";

/// The state of the search screen.
pub struct SearchState {
    pub category: Option<Category>,
    pub results: Vec<Photo>,
    pub status: String,
    /// Bumped on every search, so a late answer for a superseded one is ignored.
    pub gen: u64,
}

impl SearchState {
    pub const fn new() -> Self {
        SearchState { category: None, results: Vec::new(), status: String::new(), gen: 0 }
    }

    /// Forget the results (the user left the search, or signed out).
    pub fn reset(&mut self) {
        self.category = None;
        self.results.clear();
        self.status.clear();
        self.gen = self.gen.wrapping_add(1);
    }
}

/// What the search screen binds to.
pub fn extend(base: Scope, s: &State) -> Scope {
    let st = &s.search;
    let n = st.results.len();
    let footer = match n {
        0 => String::new(),
        1 => "1 résultat".to_string(),
        n => format!("{n} résultats"),
    };
    base.set("search_has_status", flag(!st.status.is_empty()))
        .set("search_status", st.status.clone())
        .set("search_footer", footer)
        .set("cat_starred_on", flag(st.category == Some(Category::Starred)))
        .set("cat_starred_off", flag(st.category != Some(Category::Starred)))
        .set("cat_video_on", flag(st.category == Some(Category::Video)))
        .set("cat_video_off", flag(st.category != Some(Category::Video)))
        .set("cat_trash_on", flag(st.category == Some(Category::Trashed)))
        .set("cat_trash_off", flag(st.category != Some(Category::Trashed)))
}

/// Open the search screen, empty.
pub fn open() {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        s.search.reset();
        s.search.status = HINT.into();
        s.screen = Screen::Search;
    });
    input_set_value(FIELD, "");
    sync_grid();
    publish();
    input_focus(FIELD);
}

/// Leave the search for the gallery; the library is reloaded when something came back from the trash meanwhile.
pub fn close() {
    let stale = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.end_selection();
        s.search.reset();
        s.screen = Screen::Gallery;
        std::mem::take(&mut s.library_stale)
    });
    input_blur();
    sync_grid();
    publish();
    if stale {
        load_current();
    }
}

/// A category chip was tapped: select it, or unselect it when it was already on, and search again.
pub fn toggle_category(category: Category) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.search.category = if s.search.category == Some(category) { None } else { Some(category) };
    });
    run();
}

/// Search with the typed keyword and the selected category.
pub fn run() {
    let query = input_value(FIELD).unwrap_or_default().trim().to_string();
    let (category, gen) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.search.gen = s.search.gen.wrapping_add(1);
        (s.search.category, s.search.gen)
    });
    if query.is_empty() && category.is_none() {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.search.results.clear();
            s.search.status = HINT.into();
        });
        sync_grid();
        publish();
        return;
    }
    let Some(api) = api() else { return };
    STATE.with(|s| s.borrow_mut().search.status = "Recherche…".into());
    publish();
    spawn(async move {
        let result = net::search(&api, &query, category).await;
        post_ui(move || finish(gen, result));
    });
}

fn finish(gen: u64, result: Result<Vec<Photo>, kubuno_mobile_account::ApiError>) {
    if STATE.with(|s| s.borrow().search.gen) != gen {
        return;
    }
    match result {
        Ok(photos) => STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.search.status = if photos.is_empty() { "Aucun résultat.".into() } else { String::new() };
            s.search.results = photos;
        }),
        Err(e) if session_expired_error(&e) => return begin_sign_in(),
        Err(e) => {
            log::warn!("KUBUNO: search failed: {e}");
            STATE.with(|s| s.borrow_mut().search.status = "La recherche a échoué. Touchez pour réessayer.".into());
        }
    }
    sync_grid();
    publish();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{on_event, testing, view_index, IDX_GALLERY, IDX_SEARCH, IDX_VIEWER};
    use kubuno_mobile_render::TapEvent;

    fn tap(handler: &str) -> TapEvent {
        TapEvent { name: None, handler: handler.into(), x: 0.0, y: 0.0, text: None, key: None, item: None }
    }

    fn photo_json(id: &str, mime: &str, trashed: bool) -> String {
        format!(r#"{{"id":"{id}","original_name":"{id}.bin","mime_type":"{mime}","size_bytes":10,"created_at":"2026-10-10T08:00:00Z","is_trashed":{trashed},"has_thumbnail":false,"has_preview":false}}"#)
    }

    fn mock() -> testing::Mock {
        testing::serve(|method, path, query| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") if query.contains("trashed=true") => (200, format!(r#"{{"photos":[{}]}}"#, photo_json("t1", "image/jpeg", true))),
            ("GET", "/api/v1/photos/") if query.contains("search=plage") => {
                (200, format!(r#"{{"photos":[{},{}]}}"#, photo_json("a", "image/jpeg", false), photo_json("b", "video/mp4", false)))
            }
            ("GET", "/api/v1/photos/") if query.contains("starred=true") => (200, format!(r#"{{"photos":[{}]}}"#, photo_json("s1", "image/jpeg", false))),
            ("GET", "/api/v1/photos/") => (200, format!(r#"{{"photos":[{}]}}"#, photo_json("lib", "image/jpeg", false))),
            _ => (200, "{}".into()),
        })
    }

    fn begin(mock: &testing::Mock) {
        STATE.with(|s| *s.borrow_mut() = State::new());
        crate::signed_in(testing::test_session(&mock.base));
        testing::wait_until(|| STATE.with(|s| s.borrow().photos.len() == 1));
    }

    #[test]
    fn a_keyword_search_lists_the_photos_the_server_found() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        on_event(&tap("open_search"));
        assert_eq!(view_index(), IDX_SEARCH);
        assert_eq!(STATE.with(|s| s.borrow().search.status.clone()), HINT);
        input_set_value(FIELD, " plage ");
        on_event(&tap("search_submit"));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.len() == 2));
        let req = mock.seen().into_iter().rev().find(|r| r.target.contains("search=")).expect("a search");
        assert!(req.target.contains("search=plage") && req.target.contains("trashed=false"), "{}", req.target);
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!(scope.items("rows").map(<[_]>::len), Some(1), "two results make one row of tiles");
        assert_eq!(scope.text("search_footer"), Some("2 résultats"));
        // A tap on the first tile opens it in the viewer, paging over the results.
        crate::open_photo(Some(0), 1);
        assert_eq!(view_index(), IDX_VIEWER);
        assert_eq!(STATE.with(|s| s.borrow().viewed().map(|p| p.id.clone())), Some("b".into()));
        crate::close_viewer();
        assert_eq!(view_index(), IDX_SEARCH, "the viewer goes back to the search");
        on_event(&tap("close_search"));
        assert_eq!(view_index(), IDX_GALLERY);
        assert!(STATE.with(|s| s.borrow().search.results.is_empty()));
    }

    #[test]
    fn categories_select_favourites_videos_and_the_trash() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        on_event(&tap("open_search"));
        on_event(&tap("cat_starred"));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.first().is_some_and(|p| p.id == "s1")));
        assert!(mock.seen().iter().any(|r| r.target.contains("starred=true")));
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!((scope.text("cat_starred_on"), scope.text("cat_starred_off")), (Some("1"), Some("")));
        // The same chip again unselects it: no keyword and no category is the hint, with no request.
        let before = mock.seen().len();
        on_event(&tap("cat_starred"));
        assert_eq!(mock.seen().len(), before);
        assert_eq!(STATE.with(|s| s.borrow().search.status.clone()), HINT);
        // Videos are narrowed on this side.
        input_set_value(FIELD, "plage");
        on_event(&tap("cat_video"));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.len() == 1));
        assert_eq!(STATE.with(|s| s.borrow().search.results[0].id.clone()), "b");
        // The trash lists trashed photos, which open with restore / delete in the viewer.
        on_event(&tap("cat_trash"));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.results.first().is_some_and(|p| p.id == "t1")));
        crate::open_photo(Some(0), 0);
        let scope = STATE.with(|s| crate::build_scope(&s.borrow()));
        assert_eq!((scope.text("v_trash"), scope.text("v_live")), (Some("1"), Some("")));
    }

    #[test]
    fn restoring_from_the_trash_reloads_the_library_when_leaving() {
        let _ui = testing::ui_lock();
        let mock = mock();
        begin(&mock);
        on_event(&tap("open_search"));
        on_event(&tap("cat_trash"));
        testing::wait_until(|| STATE.with(|s| !s.borrow().search.results.is_empty()));
        crate::open_photo(Some(0), 0);
        on_event(&tap("restore_photo"));
        testing::wait_until(|| STATE.with(|s| s.borrow().library_stale));
        assert_eq!(view_index(), IDX_SEARCH, "the last photo restored: back to the (now empty) results");
        let listings = || mock.seen().iter().filter(|r| r.target.starts_with("/api/v1/photos/?") && !r.target.contains("trashed=true")).count();
        let before = listings();
        on_event(&tap("close_search"));
        testing::wait_until(|| listings() > before);
        assert!(!STATE.with(|s| s.borrow().library_stale));
    }

    #[test]
    fn a_failed_search_says_so() {
        let _ui = testing::ui_lock();
        let mock = testing::serve(|method, path, query| match (method, path) {
            ("GET", "/api/v1/me") => (200, r#"{"user":{"id":"u-test"}}"#.into()),
            ("GET", "/api/v1/photos/") if query.contains("search=") => (500, "{}".into()),
            ("GET", "/api/v1/photos/") => (200, format!(r#"{{"photos":[{}]}}"#, photo_json("lib", "image/jpeg", false))),
            _ => (200, "{}".into()),
        });
        begin(&mock);
        on_event(&tap("open_search"));
        input_set_value(FIELD, "x");
        on_event(&tap("search_submit"));
        testing::wait_until(|| STATE.with(|s| s.borrow().search.status.starts_with("La recherche a échoué")));
        assert_eq!(view_index(), IDX_SEARCH);
    }
}
