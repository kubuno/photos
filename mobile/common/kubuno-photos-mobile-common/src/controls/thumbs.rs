//! `PhotoThumb` - one tile of the gallery grid, a host control of the shared renderer.
//!
//! The gallery is a `Repeater` of rows, each row holding [`COLS`] `<PhotoThumb/>` tiles, inside a `ScrollArea`: the
//! renderer lays the grid out, scrolls it and hit-tests it (a tap reaches the app with the row in `ev.item` and the
//! tile's column in its handler). What the renderer cannot do is bind a different image to each row, so the tiles
//! paint themselves.
//!
//! **Which photo a tile shows.** The renderer paints a view's elements depth-first, in document order, and calls a
//! host control's `paint` once per element. The grid has exactly [`Thumbs::slots`] tiles (whole rows, the last one
//! padded), so the n-th `paint` of a frame is the tile of slot `n % slots`, which is photo `row * COLS + col`. The
//! tests render the real gallery view and check that painted tiles and tap targets agree.
//!
//! **Memory.** A thumbnail is decoded, cover-cropped to the tile's pixel size and stored at that size
//! ([`imaging::fit_cover`]): a tile costs the same few hundred KB whatever size the server's thumbnails are, and is
//! drawn 1:1. The tiles live in an LRU cache with a byte cap ([`CACHE_BYTES`]); only tiles on (or one row from) the
//! screen are fetched, at most [`MAX_IN_FLIGHT`] at a time, so scrolling a large library never grows the cache past
//! its cap. A tile that fails to load is not retried until the library is reloaded.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use kubuno_mobile_account::{spawn, ApiClient};
use kubuno_mobile_render::tiny_skia::Pixmap;
use kubuno_mobile_render::{post_ui, HostCanvas, HostControl, HostElement, HostRect, Rgba};

use crate::imaging::{self, ImageError, LoadError};
use crate::net;

/// Tiles per row of the grid (the DAY density of the Kotlin app).
pub const COLS: usize = 4;

/// The most memory the decoded tiles may hold. A tile is about 260 KB on a phone, so this keeps ~75 of them: the
/// screen plus a row of margin, with room to scroll back a little without refetching.
pub const CACHE_BYTES: usize = 20 * 1024 * 1024;

/// How many thumbnails are downloaded at the same time.
const MAX_IN_FLIGHT: usize = 8;

/// The tile colour before (or without) a picture, and the colour of the badges drawn over a picture.
const PLACEHOLDER: Rgba = Rgba::rgb(0xE8, 0xEA, 0xED);
const PLACEHOLDER_ICON: Rgba = Rgba::rgb(0xBD, 0xC1, 0xC6);
/// The veil over a selected tile (the accent colour, translucent).
const SELECTED_TINT: Rgba = Rgba(0x1A, 0x73, 0xE8, 0x66);

// ── The cache ─────────────────────────────────────────────────────────────────────────────────────────────────────

struct Entry {
    pixmap: Pixmap,
    /// The cache tick at which the tile was last drawn or stored (the larger, the more recent).
    used: u64,
}

/// An LRU cache of decoded tiles with a byte cap.
pub struct ThumbCache {
    cap: usize,
    bytes: usize,
    tick: u64,
    map: HashMap<String, Entry>,
}

fn byte_len(pixmap: &Pixmap) -> usize {
    pixmap.width() as usize * pixmap.height() as usize * 4
}

impl ThumbCache {
    pub fn new(cap: usize) -> Self {
        ThumbCache { cap, bytes: 0, tick: 0, map: HashMap::new() }
    }

    /// The tile for `id`, marking it as just used.
    pub fn get(&mut self, id: &str) -> Option<&Pixmap> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(id).map(|e| {
            e.used = tick;
            &e.pixmap
        })
    }

    /// Store a tile, then drop the least recently used ones until the cap holds again. A tile bigger than the cap is
    /// not stored at all.
    pub fn insert(&mut self, id: String, pixmap: Pixmap) {
        let len = byte_len(&pixmap);
        if len > self.cap {
            return;
        }
        self.tick += 1;
        if let Some(old) = self.map.insert(id.clone(), Entry { pixmap, used: self.tick }) {
            self.bytes -= byte_len(&old.pixmap);
        }
        self.bytes += len;
        while self.bytes > self.cap {
            let Some(oldest) = self.map.iter().filter(|(k, _)| **k != id).min_by_key(|(_, e)| e.used).map(|(k, _)| k.clone())
            else {
                break;
            };
            if let Some(gone) = self.map.remove(&oldest) {
                self.bytes -= byte_len(&gone.pixmap);
            }
        }
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }
}

#[cfg(test)]
impl ThumbCache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// The bytes the tiles hold.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

// ── The grid state ────────────────────────────────────────────────────────────────────────────────────────────────

/// What the control needs to know about one photo of the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub id: String,
    /// Whether the server has a thumbnail to fetch.
    pub has_thumb: bool,
    pub video: bool,
    pub starred: bool,
    /// `None` outside the selection mode; otherwise whether the photo is selected.
    pub selected: Option<bool>,
}

/// A thumbnail to download, decided while painting.
struct Request {
    id: String,
    cell: (u32, u32),
    api: ApiClient,
}

struct Thumbs {
    /// The photos of the grid, in order (`row * COLS + col`).
    grid: Vec<Cell>,
    /// How many tiles the view holds (whole rows): the modulus of the paint sequence.
    slots: usize,
    /// How many tiles have been painted so far (wrapping); `seq % slots` is the slot being painted.
    seq: usize,
    cache: ThumbCache,
    /// The pixel size of a tile, as laid out at the last paint.
    cell_px: Option<(u32, u32)>,
    api: Option<ApiClient>,
    in_flight: HashSet<String>,
    failed: HashSet<String>,
    /// Bumped whenever the control's pixels change, so the renderer repaints.
    version: u64,
}

impl Thumbs {
    fn new() -> Self {
        Thumbs {
            grid: Vec::new(),
            slots: 0,
            seq: 0,
            cache: ThumbCache::new(CACHE_BYTES),
            cell_px: None,
            api: None,
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            version: 0,
        }
    }

    /// The slot of the tile being painted, and advance to the next. `None` when the grid is empty.
    fn next_slot(&mut self) -> Option<usize> {
        if self.slots == 0 {
            return None;
        }
        let slot = self.seq % self.slots;
        self.seq = self.seq.wrapping_add(1);
        Some(slot)
    }

    /// Remember the tile size of this frame. A different size (the phone was rotated) makes the stored tiles the wrong
    /// size, so they are dropped and fetched again at the new one.
    fn note_cell_size(&mut self, rect: HostRect) {
        let px = ((rect.w.round() as u32).max(1), (rect.h.round() as u32).max(1));
        if !self.cell_matches(px) {
            self.cache.clear();
            self.failed.clear();
            self.cell_px = Some(px);
        } else if self.cell_px.is_none() {
            self.cell_px = Some(px);
        }
    }

    /// Whether `px` is the tile size in force (a pixel or two of rounding between tiles of a row is the same size).
    fn cell_matches(&self, px: (u32, u32)) -> bool {
        self.cell_px.is_some_and(|c| c.0.abs_diff(px.0) <= 2 && c.1.abs_diff(px.1) <= 2)
    }

    /// Whether the tile of `rect` is on the screen or one row from it: only those are worth downloading.
    fn worth_fetching(rect: HostRect, canvas_h: f32) -> bool {
        rect.y + rect.h >= -rect.h && rect.y <= canvas_h + rect.h
    }

    /// Whether the thumbnail of `id` may be downloaded now: not already loading, not failed, near the screen, and a
    /// download slot is free.
    fn admits(&self, id: &str, rect: HostRect, canvas_h: f32) -> bool {
        !self.failed.contains(id)
            && !self.in_flight.contains(id)
            && self.in_flight.len() < MAX_IN_FLIGHT
            && Self::worth_fetching(rect, canvas_h)
    }

    /// Decide whether to download the thumbnail of `id` now, and if so mark it in flight.
    fn want(&mut self, id: &str, rect: HostRect, canvas_h: f32) -> Option<Request> {
        if !self.admits(id, rect, canvas_h) {
            return None;
        }
        let api = self.api.clone()?;
        let cell = self.cell_px?;
        self.in_flight.insert(id.to_string());
        Some(Request { id: id.to_string(), cell, api })
    }

    fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
    }
}

thread_local! {
    static THUMBS: RefCell<Thumbs> = RefCell::new(Thumbs::new());
}

// ── What the app drives ───────────────────────────────────────────────────────────────────────────────────────────

/// Install the photos the grid shows (in order) and the number of tiles the view holds. Called when the library
/// changes; the decoded tiles are kept, so a reload or "load more" does not refetch what is already there.
pub fn set_grid(cells: Vec<Cell>, slots: usize) {
    THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        t.grid = cells;
        t.slots = slots;
        t.seq = 0;
        t.bump();
    });
}

/// Give the control the signed-in client its downloads use (`None` when signed out).
pub fn set_api(api: Option<ApiClient>) {
    THUMBS.with(|t| t.borrow_mut().api = api);
}

/// Allow the thumbnails that failed to load to be tried again (the library was reloaded).
pub fn retry_failed() {
    THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        t.failed.clear();
        t.bump();
    });
}

/// Forget everything: the grid, the downloads, the decoded tiles and the client (the user signed out).
pub fn reset() {
    THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        t.grid.clear();
        t.slots = 0;
        t.seq = 0;
        t.cache.clear();
        t.in_flight.clear();
        t.failed.clear();
        t.cell_px = None;
        t.api = None;
        t.bump();
    });
}

// ── Downloading ───────────────────────────────────────────────────────────────────────────────────────────────────

/// Download, decode and crop one thumbnail on the background runtime, then hand the tile to the UI thread.
fn start(req: Request) {
    let Request { id, cell, api } = req;
    spawn(async move {
        let result = load(&api, &id, cell).await;
        post_ui(move || finish(id, cell, result));
    });
}

async fn load(api: &ApiClient, id: &str, cell: (u32, u32)) -> Result<Pixmap, LoadError> {
    let bytes = net::thumbnail(api, id).await.map_err(LoadError::Api)?;
    let source = imaging::decode_limited(&bytes).map_err(LoadError::Image)?;
    imaging::fit_cover(&source, cell.0, cell.1).ok_or(LoadError::Image(ImageError::Undecodable))
}

/// A download ended (on the UI thread): store the tile, or remember the failure.
fn finish(id: String, cell: (u32, u32), result: Result<Pixmap, LoadError>) {
    let expired = THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        t.in_flight.remove(&id);
        if !t.cell_matches(cell) {
            return false; // the layout changed while it loaded: the tile is the wrong size now
        }
        match result {
            Ok(pixmap) => {
                t.cache.insert(id, pixmap);
                t.bump();
                false
            }
            Err(e) => {
                log::warn!("KUBUNO: thumbnail {id} failed: {e:?}");
                let expired = e.is_session_expired();
                t.failed.insert(id);
                expired
            }
        }
    });
    if expired {
        crate::on_session_expired();
    }
}

// ── The control ───────────────────────────────────────────────────────────────────────────────────────────────────

/// The `PhotoThumb` element: `<PhotoThumb x:Name="cell0" OnClick="open_0" Stack.Fill="true" Height="90"/>`.
pub struct PhotoThumb;

impl HostControl for PhotoThumb {
    fn paint(&self, canvas: &mut HostCanvas<'_, '_>, _el: &HostElement<'_>, rect: HostRect) {
        let canvas_h = canvas.height();
        let mut request = None;
        THUMBS.with(|t| {
            let mut t = t.borrow_mut();
            let Some(slot) = t.next_slot() else { return };
            let Some(cell) = t.grid.get(slot).cloned() else { return }; // a padding tile of the last row
            if rect.y + rect.h < 0.0 || rect.y > canvas_h {
                return; // scrolled out of sight
            }
            t.note_cell_size(rect);
            let (x0, y0) = (rect.x.round(), rect.y.round());
            let drawn = match t.cache.get(&cell.id) {
                Some(tile) => {
                    // 1:1 (the tile was cropped to this size), integer-aligned so it is a straight copy.
                    canvas.draw_image(tile, x0, y0, rect.w / tile.width() as f32);
                    true
                }
                None => false,
            };
            if !drawn {
                canvas.fill_rect(rect.x, rect.y, rect.x + rect.w, rect.y + rect.h, 0.0, PLACEHOLDER);
                let size = (rect.w.min(rect.h) * 0.3).max(8.0);
                canvas.draw_icon("Image", rect.x, rect.y, rect.w, rect.h, size, PLACEHOLDER_ICON);
                if cell.has_thumb {
                    request = t.want(&cell.id, rect, canvas_h);
                }
            }
            if cell.video {
                let size = (rect.w.min(rect.h) * 0.38).max(10.0);
                canvas.draw_icon("CirclePlay", rect.x, rect.y, rect.w, rect.h, size, Rgba::WHITE);
            }
            if cell.starred {
                let size = (rect.w.min(rect.h) * 0.2).max(8.0);
                let m = size * 0.35;
                canvas.draw_icon("Star", rect.x + rect.w - size - m, rect.y + m, size, size, size, Rgba::WHITE);
            }
            if let Some(on) = cell.selected {
                if on {
                    canvas.fill_rect(rect.x, rect.y, rect.x + rect.w, rect.y + rect.h, 0.0, SELECTED_TINT);
                }
                let size = (rect.w.min(rect.h) * 0.26).max(10.0);
                let m = size * 0.25;
                let (icon, color) = if on { ("CircleCheck", Rgba::WHITE) } else { ("Circle", Rgba(0xFF, 0xFF, 0xFF, 0xE0)) };
                canvas.draw_icon(icon, rect.x + m, rect.y + m, size, size, size, color);
            }
        });
        if let Some(request) = request {
            start(request);
        }
    }

    fn version(&self) -> u64 {
        THUMBS.with(|t| t.borrow().version)
    }
}

#[cfg(test)]
pub(crate) fn test_cell_px() -> Option<(u32, u32)> {
    THUMBS.with(|t| t.borrow().cell_px)
}

/// Put a ready-made tile in the cache (tests render the grid without a server).
#[cfg(test)]
pub(crate) fn test_store(id: &str, tile: Pixmap) {
    THUMBS.with(|t| {
        let mut t = t.borrow_mut();
        t.cache.insert(id.to_string(), tile);
        t.bump();
    });
}

#[cfg(test)]
pub(crate) fn test_cache_len() -> usize {
    THUMBS.with(|t| t.borrow().cache.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(w: u32, h: u32) -> Pixmap {
        Pixmap::new(w, h).expect("pixmap")
    }

    fn rect(y: f32) -> HostRect {
        HostRect { x: 0.0, y, w: 100.0, h: 90.0 }
    }

    #[test]
    fn the_cache_evicts_the_least_recently_used_tile_past_its_cap() {
        // Room for exactly three 10x10 tiles (400 bytes each).
        let mut c = ThumbCache::new(1200);
        c.insert("a".into(), tile(10, 10));
        c.insert("b".into(), tile(10, 10));
        c.insert("c".into(), tile(10, 10));
        assert_eq!((c.len(), c.bytes()), (3, 1200));
        assert!(c.get("a").is_some(), "reading a refreshes it");
        c.insert("d".into(), tile(10, 10));
        assert_eq!(c.len(), 3, "the cap holds");
        assert!(c.get("b").is_none(), "b was the least recently used");
        assert!(c.get("a").is_some() && c.get("c").is_some() && c.get("d").is_some());
        assert!(c.bytes() <= 1200);
    }

    #[test]
    fn the_cache_replaces_a_tile_without_double_counting_and_refuses_an_oversized_one() {
        let mut c = ThumbCache::new(1000);
        c.insert("a".into(), tile(10, 10));
        c.insert("a".into(), tile(10, 10));
        assert_eq!((c.len(), c.bytes()), (1, 400));
        c.insert("huge".into(), tile(50, 50));
        assert!(c.get("huge").is_none(), "bigger than the cap: not stored");
        assert_eq!(c.len(), 1);
        c.clear();
        assert!(c.is_empty());
        assert_eq!(c.bytes(), 0);
    }

    #[test]
    fn a_new_tile_never_evicts_itself() {
        let mut c = ThumbCache::new(400);
        c.insert("a".into(), tile(10, 10));
        c.insert("b".into(), tile(10, 10));
        assert!(c.get("a").is_none());
        assert!(c.get("b").is_some(), "the tile just stored stays");
    }

    #[test]
    fn the_paint_sequence_walks_the_slots_and_wraps() {
        let mut t = Thumbs::new();
        assert_eq!(t.next_slot(), None, "no grid, nothing to paint");
        t.slots = 8;
        let walked: Vec<usize> = (0..10).filter_map(|_| t.next_slot()).collect();
        assert_eq!(walked, vec![0, 1, 2, 3, 4, 5, 6, 7, 0, 1]);
    }

    #[test]
    fn a_tile_size_change_drops_the_stored_tiles_but_rounding_does_not() {
        let mut t = Thumbs::new();
        t.note_cell_size(HostRect { x: 0.0, y: 0.0, w: 263.4, h: 249.0 });
        assert_eq!(t.cell_px, Some((263, 249)));
        t.cache.insert("a".into(), tile(263, 249));
        t.note_cell_size(HostRect { x: 0.0, y: 0.0, w: 264.0, h: 249.0 }); // the row's last tile, a pixel wider
        assert_eq!(t.cache.len(), 1, "rounding keeps the cache");
        assert_eq!(t.cell_px, Some((263, 249)));
        t.failed.insert("x".into());
        t.note_cell_size(HostRect { x: 0.0, y: 0.0, w: 600.0, h: 560.0 }); // the phone was rotated
        assert!(t.cache.is_empty() && t.failed.is_empty());
        assert_eq!(t.cell_px, Some((600, 560)));
    }

    #[test]
    fn only_tiles_near_the_screen_are_worth_fetching() {
        assert!(Thumbs::worth_fetching(rect(0.0), 2000.0));
        assert!(Thumbs::worth_fetching(rect(1950.0), 2000.0));
        assert!(Thumbs::worth_fetching(rect(2050.0), 2000.0), "one row below is prefetched");
        assert!(!Thumbs::worth_fetching(rect(2200.0), 2000.0), "two rows below is not");
        assert!(Thumbs::worth_fetching(rect(-80.0), 2000.0));
        assert!(!Thumbs::worth_fetching(rect(-300.0), 2000.0));
    }

    #[test]
    fn downloads_are_capped_and_deduplicated_and_failures_are_not_retried() {
        let mut t = Thumbs::new();
        t.cell_px = Some((100, 90));
        assert!(t.admits("a", rect(0.0), 2000.0));
        assert!(t.want("a", rect(0.0), 2000.0).is_none(), "no client, no download");
        t.in_flight.insert("a".into());
        assert!(!t.admits("a", rect(0.0), 2000.0), "already loading");
        t.in_flight.clear();
        t.failed.insert("b".into());
        assert!(!t.admits("b", rect(0.0), 2000.0), "failed ones wait for a reload");
        assert!(!t.admits("c", rect(5000.0), 2000.0), "far from the screen");
        for i in 0..MAX_IN_FLIGHT {
            t.in_flight.insert(format!("f{i}"));
        }
        assert!(!t.admits("c", rect(0.0), 2000.0), "the in-flight cap holds");
    }
}
