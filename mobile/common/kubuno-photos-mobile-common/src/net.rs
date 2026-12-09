//! The Photos server calls and the records the screens bind to.
//!
//! Every call goes through the signed-in session's [`ApiClient`] (a fresh access token and one retry on 401 are the
//! client's job), to the Photos module the core proxies under `/api/v1/photos/`. The functions are `async` and pure of
//! UI: an event handler (or a host control) runs one on the background runtime ([`kubuno_mobile_account::spawn`]) and
//! posts the result back to the UI thread with the renderer's `post_ui`. The listing is parsed into the small
//! [`Photo`] record the screens bind to; the parsing and the French formatters are unit-tested off-device.
//!
//! Listing the library, fetching a photo's thumbnail or preview (both JPEGs the server derives at upload), and the calls
//! that change something: the favourite flag and the description (`PATCH /{id}`), the trash (`/trash`, `/restore`,
//! `DELETE`), the albums, the upload and the public links.

use kubuno_mobile_account::{ApiClient, ApiError, ApiRequest};
use serde::Deserialize;

/// The Photos endpoints, under the server base URL (the core proxies the module at `/api/v1/photos/`). The listing is
/// the module's root route; the Kotlin client called it with the trailing slash.
pub(crate) const PHOTOS: &str = "/api/v1/photos/";

/// How many photos one listing page asks for. The server caps a page at 500; a smaller page keeps the first screen
/// quick and the layout light, and "load more" fetches the next.
pub const PAGE_SIZE: usize = 120;

// ── Records ───────────────────────────────────────────────────────────────────────────────────────────────────────

/// A photo as the listing returns it (only the fields the app reads; the rest is ignored).
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Photo {
    pub id: String,
    #[serde(default)]
    pub filename: String,
    #[serde(default)]
    pub original_name: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub width: Option<i32>,
    #[serde(default)]
    pub height: Option<i32>,
    /// When the picture was taken (EXIF), ISO-8601; absent for a picture with no EXIF date.
    #[serde(default)]
    pub taken_at: Option<String>,
    /// When it was imported, ISO-8601: the date shown when `taken_at` is absent.
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub camera_make: Option<String>,
    #[serde(default)]
    pub camera_model: Option<String>,
    #[serde(default)]
    pub gps_lat: Option<f64>,
    #[serde(default)]
    pub gps_lon: Option<f64>,
    /// Whether the server derived a thumbnail (the Kotlin client assumed one when the field was absent).
    #[serde(default = "yes")]
    pub has_thumbnail: bool,
    #[serde(default = "yes")]
    pub has_preview: bool,
    #[serde(default)]
    pub is_starred: bool,
    /// Whether the photo is in the trash (the trash listing returns such photos).
    #[serde(default)]
    pub is_trashed: bool,
    #[serde(default)]
    pub description: Option<String>,
}

fn yes() -> bool {
    true
}

impl Photo {
    /// The name to show: the uploaded file's name, else the stored one.
    pub fn display_name(&self) -> &str {
        [self.original_name.as_str(), self.filename.as_str()].into_iter().find(|n| !n.trim().is_empty()).unwrap_or("Photo")
    }

    /// Whether the item is a video (the grid then shows a play badge).
    pub fn is_video(&self) -> bool {
        self.mime_type.to_ascii_lowercase().starts_with("video/")
    }

    /// The best date for the photo: when it was taken, else when it was imported.
    pub fn instant(&self) -> &str {
        self.taken_at.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(&self.created_at)
    }

    /// The picture's size in pixels, when the server knows it.
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        match (self.width, self.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
            _ => None,
        }
    }

    /// The file format as a short upper-case label (`"JPEG"`, `"PNG"`): from the MIME type, else the file extension.
    pub fn format_label(&self) -> Option<String> {
        let mime = self.mime_type.to_ascii_lowercase();
        let from_mime = mime
            .split_once('/')
            .map(|(_, sub)| sub.split(['+', ';']).next().unwrap_or(sub).trim().to_string())
            .filter(|s| !s.is_empty() && s != "octet-stream");
        let from_name = || {
            self.display_name().rsplit_once('.').filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty()).map(|(_, e)| e.to_string())
        };
        from_mime.or_else(from_name).map(|f| f.to_uppercase())
    }

    /// The camera as one phrase (`"Google Pixel 8"`): the make and the model, the make left out when the model already
    /// starts with it.
    pub fn camera(&self) -> Option<String> {
        let make = self.camera_make.as_deref().map(str::trim).filter(|m| !m.is_empty());
        let model = self.camera_model.as_deref().map(str::trim).filter(|m| !m.is_empty());
        match (make, model) {
            (Some(make), Some(model)) if model.to_lowercase().starts_with(&make.to_lowercase()) => Some(model.to_string()),
            (Some(make), Some(model)) => Some(format!("{make} {model}")),
            (Some(one), None) | (None, Some(one)) => Some(one.to_string()),
            (None, None) => None,
        }
    }

    /// The GPS position as `"48.85660, 2.35220"` (five decimals, a dot, as the Kotlin client wrote it).
    pub fn gps_text(&self) -> Option<String> {
        match (self.gps_lat, self.gps_lon) {
            (Some(lat), Some(lon)) if lat.is_finite() && lon.is_finite() => Some(format!("{lat:.5}, {lon:.5}")),
            _ => None,
        }
    }

    /// The description, when there is a non-blank one.
    pub fn description_text(&self) -> Option<&str> {
        self.description.as_deref().map(str::trim).filter(|d| !d.is_empty())
    }
}

/// One page of the library: the photos (newest first, the server's order), and whether another page follows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub photos: Vec<Photo>,
    pub has_more: bool,
}

/// `{ "photos": [ <photo> ] }` from `GET /`.
#[derive(Deserialize)]
struct PhotosResponse {
    #[serde(default)]
    photos: Vec<Photo>,
}

// ── Calls ─────────────────────────────────────────────────────────────────────────────────────────────────────────

/// A page of the library (`GET /?trashed=false&limit=&offset=`), starting at `offset` photos from the newest.
pub async fn list_photos(api: &ApiClient, offset: usize) -> Result<Page, ApiError> {
    let req = ApiRequest::get(PHOTOS).query("trashed", "false").query("limit", PAGE_SIZE).query("offset", offset);
    let resp: PhotosResponse = api.send(req).await?.json()?;
    Ok(page_of(resp.photos))
}

/// The thumbnail of a photo (`GET /{id}/thumbnail`): a JPEG, at most `thumbnail_size` px on its long side (256 by
/// default), aspect kept. `id` comes from [`list_photos`], which only returns safe ids.
pub async fn thumbnail(api: &ApiClient, id: &str) -> Result<Vec<u8>, ApiError> {
    Ok(api.send(ApiRequest::get(format!("{PHOTOS}{id}/thumbnail"))).await?.body)
}

/// The preview of a photo (`GET /{id}/preview`): a JPEG, at most `preview_size` px on its long side (1200 by default).
/// When the server made no preview it answers the original file instead, which is why the caller reads the bytes with
/// `imaging::decode_limited` and handles a refusal.
pub async fn preview(api: &ApiClient, id: &str) -> Result<Vec<u8>, ApiError> {
    Ok(api.send(ApiRequest::get(format!("{PHOTOS}{id}/preview"))).await?.body)
}

/// Set or clear the favourite flag of a photo (`PATCH /{id}`).
pub async fn set_starred(api: &ApiClient, id: &str, starred: bool) -> Result<(), ApiError> {
    let body = serde_json::json!({ "is_starred": starred });
    api.send(ApiRequest::patch(format!("{PHOTOS}{id}")).json(body)).await?;
    Ok(())
}

/// Replace the description of a photo (`PATCH /{id}`); an empty text clears it.
pub async fn set_description(api: &ApiClient, id: &str, description: &str) -> Result<(), ApiError> {
    let body = serde_json::json!({ "description": description });
    api.send(ApiRequest::patch(format!("{PHOTOS}{id}")).json(body)).await?;
    Ok(())
}

/// Move a photo to the trash (`POST /{id}/trash`): it can be restored.
pub async fn trash(api: &ApiClient, id: &str) -> Result<(), ApiError> {
    api.send(ApiRequest::post(format!("{PHOTOS}{id}/trash"))).await?;
    Ok(())
}

/// Take a photo out of the trash (`POST /{id}/restore`).
pub async fn restore(api: &ApiClient, id: &str) -> Result<(), ApiError> {
    api.send(ApiRequest::post(format!("{PHOTOS}{id}/restore"))).await?;
    Ok(())
}

/// Delete a photo for good (`DELETE /{id}`): not undoable.
pub async fn delete_forever(api: &ApiClient, id: &str) -> Result<(), ApiError> {
    api.send(ApiRequest::delete(format!("{PHOTOS}{id}"))).await?;
    Ok(())
}

/// The original bytes of a photo (`GET /{id}/download`), for sharing it from the device.
pub async fn download_original(api: &ApiClient, id: &str) -> Result<Vec<u8>, ApiError> {
    let req = ApiRequest::get(format!("{PHOTOS}{id}/download")).timeout(std::time::Duration::from_secs(300));
    Ok(api.send(req).await?.body)
}

/// Create a public link to a photo (`POST /shares`) and return its address on the server: the downscaled picture for a
/// photo (always viewable), the original for a video (the server derives no preview of it).
pub async fn share_link(api: &ApiClient, photo: &Photo) -> Result<String, ApiError> {
    #[derive(Deserialize)]
    struct Out {
        share: Share,
    }
    #[derive(Deserialize)]
    struct Share {
        #[serde(default)]
        token: String,
    }
    let body = serde_json::json!({ "photo_id": photo.id });
    let out: Out = api.send(ApiRequest::post(format!("{PHOTOS}shares")).json(body)).await?.json()?;
    if out.share.token.is_empty() || !is_safe_token(&out.share.token) {
        return Err(ApiError::Decode("the share has no usable token".into()));
    }
    let leaf = if photo.is_video() { "download" } else { "preview" };
    Ok(format!("{}{PHOTOS}share/{}/{leaf}", api.base_url().trim_end_matches('/'), out.share.token))
}

/// Whether a share token is made only of URL-safe base64 characters.
pub(crate) fn is_safe_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 128 && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The Photos albums endpoints.
const ALBUMS: &str = "/api/v1/photos/albums";

/// An album as the server returns it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Album {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// The photo whose thumbnail is the album's cover, when it has one.
    #[serde(default)]
    pub cover_photo_id: Option<String>,
    #[serde(default)]
    pub photo_count: i64,
    #[serde(default)]
    pub is_shared: bool,
}

#[derive(Deserialize)]
struct AlbumsResponse {
    #[serde(default)]
    albums: Vec<Album>,
}

#[derive(Deserialize)]
struct AlbumResponse {
    album: Album,
}

#[derive(Deserialize)]
struct AddedResponse {
    #[serde(default)]
    added: usize,
}

/// `{count} élément(s)` as an album card shows it.
pub fn count_text(n: i64) -> String {
    match n {
        n if n <= 0 => "Vide".to_string(),
        1 => "1 élément".to_string(),
        n => format!("{n} éléments"),
    }
}

/// The albums of the account (`GET /albums`).
pub async fn list_albums(api: &ApiClient) -> Result<Vec<Album>, ApiError> {
    let resp: AlbumsResponse = api.send(ApiRequest::get(ALBUMS)).await?.json()?;
    Ok(resp.albums.into_iter().filter(|a| is_safe_id(&a.id)).collect())
}

/// Create an album (`POST /albums`).
pub async fn create_album(api: &ApiClient, name: &str) -> Result<Album, ApiError> {
    let body = serde_json::json!({ "name": name });
    let resp: AlbumResponse = api.send(ApiRequest::post(ALBUMS).json(body)).await?.json()?;
    Ok(resp.album)
}

/// Rename an album (`PATCH /albums/{id}`).
pub async fn rename_album(api: &ApiClient, id: &str, name: &str) -> Result<(), ApiError> {
    let body = serde_json::json!({ "name": name });
    api.send(ApiRequest::patch(format!("{ALBUMS}/{id}")).json(body)).await?;
    Ok(())
}

/// Make a photo the cover of an album (`PATCH /albums/{id}`).
pub async fn set_cover(api: &ApiClient, id: &str, photo_id: &str) -> Result<(), ApiError> {
    let body = serde_json::json!({ "cover_photo_id": photo_id });
    api.send(ApiRequest::patch(format!("{ALBUMS}/{id}")).json(body)).await?;
    Ok(())
}

/// Delete an album, not its photos (`DELETE /albums/{id}`).
pub async fn delete_album(api: &ApiClient, id: &str) -> Result<(), ApiError> {
    api.send(ApiRequest::delete(format!("{ALBUMS}/{id}"))).await?;
    Ok(())
}

/// The photos of an album (`GET /albums/{id}/photos`).
pub async fn album_photos(api: &ApiClient, id: &str) -> Result<Vec<Photo>, ApiError> {
    let req = ApiRequest::get(format!("{ALBUMS}/{id}/photos")).query("limit", SEARCH_LIMIT);
    let resp: PhotosResponse = api.send(req).await?.json()?;
    Ok(page_of(resp.photos).photos)
}

/// Add photos to an album (`POST /albums/{id}/photos`); how many were added.
pub async fn add_to_album(api: &ApiClient, id: &str, photo_ids: &[String]) -> Result<usize, ApiError> {
    let body = serde_json::json!({ "photo_ids": photo_ids });
    let resp: AddedResponse = api.send(ApiRequest::post(format!("{ALBUMS}/{id}/photos")).json(body)).await?.json()?;
    Ok(resp.added)
}

/// Take a photo out of an album, not out of the library (`DELETE /albums/{id}/photos/{photo}`).
pub async fn remove_from_album(api: &ApiClient, id: &str, photo_id: &str) -> Result<(), ApiError> {
    api.send(ApiRequest::delete(format!("{ALBUMS}/{id}/photos/{photo_id}"))).await?;
    Ok(())
}

/// A browsable category of the search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// The favourites.
    Starred,
    /// The videos (the server has no flag for them: the answer is narrowed by MIME type here).
    Video,
    /// The trash.
    Trashed,
}

/// The most photos one search returns (the server's page cap).
pub const SEARCH_LIMIT: usize = 500;

/// Search the library (`GET /?search=&starred=&trashed=`): by keyword (`query`, may be empty), within a category (the
/// non-trashed library when `category` is not [`Category::Trashed`]).
pub async fn search(api: &ApiClient, query: &str, category: Option<Category>) -> Result<Vec<Photo>, ApiError> {
    let mut req = ApiRequest::get(PHOTOS).query("trashed", category == Some(Category::Trashed)).query("limit", SEARCH_LIMIT);
    if category == Some(Category::Starred) {
        req = req.query("starred", true);
    }
    if !query.is_empty() {
        req = req.query("search", query);
    }
    let resp: PhotosResponse = api.send(req).await?.json()?;
    let mut photos = page_of(resp.photos).photos;
    if category == Some(Category::Video) {
        photos.retain(Photo::is_video);
    }
    Ok(photos)
}

/// Build a [`Page`] from the photos a listing returned: drop the entries whose id could not be put in a URL path (the
/// ids are the server's UUIDs, so this is only a guard), and note that another page follows when this one was full.
fn page_of(mut photos: Vec<Photo>) -> Page {
    let has_more = photos.len() >= PAGE_SIZE;
    photos.retain(|p| is_safe_id(&p.id));
    Page { photos, has_more }
}

/// Whether `id` is made only of what a UUID (or any simple id) is made of, so it is safe inside a URL path.
fn is_safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// ── Formatting ────────────────────────────────────────────────────────────────────────────────────────────────────

/// A byte count the French way (`o`, `Ko`, `Mo`, `Go`, base 1024, a decimal comma): `"812 o"`, `"2,4 Mo"`.
pub fn fmt_size(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b < 1024.0 {
        format!("{} o", bytes.max(0))
    } else if b < 1_048_576.0 {
        format!("{} Ko", one_decimal(b / 1024.0))
    } else if b < 1_073_741_824.0 {
        format!("{} Mo", one_decimal(b / 1_048_576.0))
    } else {
        format!("{} Go", format!("{:.2}", b / 1_073_741_824.0).replace('.', ","))
    }
}

fn one_decimal(v: f64) -> String {
    format!("{v:.1}").replace('.', ",")
}

/// The French month names.
const MONTHS: [&str; 12] =
    ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
/// The French abbreviated weekdays, Sunday first.
const WEEKDAYS: [&str; 7] = ["dim.", "lun.", "mar.", "mer.", "jeu.", "ven.", "sam."];

/// The parts of an ISO-8601 timestamp (`2026-10-09T14:05:12.5Z`) the screens show. The wall-clock fields are read as
/// written, without converting the offset: the server stores the camera's EXIF time as if it were UTC, and the Kotlin
/// client showed it the same way.
struct Stamp {
    year: u32,
    month: usize,
    day: u32,
    hour: u32,
    minute: u32,
}

/// Parse the leading `YYYY-MM-DDTHH:MM` of an ISO-8601 timestamp (the time of day is optional). `None` for anything
/// else, and for a year before 1900 (an unset date).
fn parse_stamp(iso: &str) -> Option<Stamp> {
    let b = iso.trim().as_bytes();
    let num = |from: usize, len: usize| -> Option<u32> {
        let s = b.get(from..from + len)?;
        if !s.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(s).ok()?.parse().ok()
    };
    let year = num(0, 4)?;
    let month = num(5, 2)?;
    let day = num(8, 2)?;
    if b.get(4) != Some(&b'-') || b.get(7) != Some(&b'-') || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if year < 1900 {
        return None;
    }
    let (hour, minute) = match (b.get(10), num(11, 2), b.get(13), num(14, 2)) {
        (Some(b'T' | b' '), Some(h), Some(b':'), Some(m)) if h < 24 && m < 60 => (h, m),
        _ => (0, 0),
    };
    Some(Stamp { year, month: month as usize, day, hour, minute })
}

/// The day of the week of a date, `0` = Sunday (Sakamoto's method).
fn weekday(year: u32, month: usize, day: u32) -> usize {
    const T: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    ((y + y / 4 - y / 100 + y / 400 + T[month - 1] + day) % 7) as usize
}

/// The long date of the viewer's header: `"Ven. 9 octobre 2026"`. `None` for an unreadable or unset date.
pub fn fmt_long_date(iso: &str) -> Option<String> {
    let s = parse_stamp(iso)?;
    let wd = WEEKDAYS[weekday(s.year, s.month, s.day)];
    let mut chars = wd.chars();
    let wd = chars.next().map(|c| c.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default();
    Some(format!("{wd} {} {} {}", s.day, MONTHS[s.month - 1], s.year))
}

/// The time of day, `"14:05"`. `None` when the timestamp has no time (a date-only value is not shown as midnight).
pub fn fmt_time(iso: &str) -> Option<String> {
    let s = parse_stamp(iso)?;
    let has_time = iso.trim().len() >= 16;
    has_time.then(|| format!("{:02}:{:02}", s.hour, s.minute))
}

/// The one-line summary under a photo's name: `"4032×3024 · 3,1 Mo · JPEG"` (the parts that are known).
pub fn details_line(p: &Photo) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some((w, h)) = p.dimensions() {
        parts.push(format!("{w}×{h}"));
    }
    if p.size_bytes > 0 {
        parts.push(fmt_size(p.size_bytes));
    }
    if let Some(f) = p.format_label() {
        parts.push(f);
    }
    parts.join(" · ")
}

/// The camera and the position of a photo on one line: `"Google Pixel 8 · 48.85660, 2.35220"` (the parts known).
pub fn where_line(p: &Photo) -> String {
    [p.camera(), p.gps_text()].into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(id: &str) -> Photo {
        Photo {
            id: id.into(),
            filename: format!("{id}.jpg"),
            original_name: format!("IMG_{id}.jpg"),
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

    #[test]
    fn a_listing_parses_and_ignores_unknown_fields() {
        let json = r#"{ "photos": [
            { "id": "6f1c0d52-9c5e-4c0e-9a55-2d6c1c7a0001", "owner_id": "u", "filename": "a.jpg",
              "original_name": "IMG_0001.jpg", "mime_type": "image/jpeg", "size_bytes": 3250000,
              "width": 4032, "height": 3024, "storage_path": "x/y", "content_hash": "abc",
              "taken_at": "2026-10-09T14:05:12.123456Z", "camera_make": "Google", "camera_model": "Pixel 8",
              "gps_lat": 48.8566, "gps_lon": 2.3522, "has_thumbnail": true, "has_preview": false,
              "derived_bytes": 1, "is_starred": true, "is_trashed": false, "trashed_at": null,
              "description": "Tour Eiffel", "metadata": {}, "created_at": "2026-10-10T08:00:00Z",
              "updated_at": "2026-10-10T08:00:00Z" },
            { "id": "p2" }
        ] }"#;
        let parsed: PhotosResponse = serde_json::from_str(json).expect("parses");
        assert_eq!(parsed.photos.len(), 2);
        let p = &parsed.photos[0];
        assert_eq!(p.display_name(), "IMG_0001.jpg");
        assert_eq!(p.dimensions(), Some((4032, 3024)));
        assert!(p.is_starred && p.has_thumbnail && !p.has_preview);
        assert_eq!(p.description_text(), Some("Tour Eiffel"));
        let bare = &parsed.photos[1];
        assert!(bare.has_thumbnail && bare.has_preview, "absent flags default to true, as the Kotlin client assumed");
        assert_eq!(bare.display_name(), "Photo", "no name at all");
        assert_eq!(bare.size_bytes, 0);
    }

    #[test]
    fn albums_parse_and_are_counted_in_french() {
        let json = r#"{ "albums": [
            { "id": "a1", "owner_id": "u", "name": "Vacances", "cover_photo_id": "p1", "photo_count": 128, "is_shared": false },
            { "id": "../x", "name": "bad" }, { "id": "a2", "name": "Vide" } ] }"#;
        let parsed: AlbumsResponse = serde_json::from_str(json).expect("parses");
        assert_eq!(parsed.albums.len(), 3);
        assert_eq!(parsed.albums[0].cover_photo_id.as_deref(), Some("p1"));
        assert_eq!(count_text(128), "128 éléments");
        assert_eq!(count_text(1), "1 élément");
        assert_eq!(count_text(0), "Vide");
    }

    #[test]
    fn a_full_page_means_another_follows_and_unsafe_ids_are_dropped() {
        let full: Vec<Photo> = (0..PAGE_SIZE).map(|i| photo(&format!("id-{i}"))).collect();
        assert!(page_of(full).has_more);
        let short: Vec<Photo> = (0..PAGE_SIZE - 1).map(|i| photo(&format!("id-{i}"))).collect();
        assert!(!page_of(short).has_more);
        let page = page_of(vec![photo("good-1"), photo("../etc"), photo(""), photo("a/b"), photo("also-good")]);
        let ids: Vec<&str> = page.photos.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["good-1", "also-good"]);
    }

    #[test]
    fn photo_facts_are_derived_from_the_record() {
        let mut p = photo("1");
        assert_eq!(p.format_label().as_deref(), Some("JPEG"));
        assert_eq!(p.camera().as_deref(), Some("Google Pixel 8"));
        assert_eq!(p.gps_text().as_deref(), Some("48.85660, 2.35220"));
        assert!(!p.is_video());
        assert_eq!(p.instant(), "2026-10-09T14:05:12.123456Z");
        p.taken_at = None;
        assert_eq!(p.instant(), "2026-10-10T08:00:00Z", "falls back to the import date");
        p.camera_model = Some("Google Pixel 8 Pro".into());
        assert_eq!(p.camera().as_deref(), Some("Google Pixel 8 Pro"), "the make is not repeated");
        p.camera_make = None;
        p.camera_model = None;
        assert_eq!(p.camera(), None);
        p.mime_type = "application/octet-stream".into();
        p.original_name = "scan.tiff".into();
        assert_eq!(p.format_label().as_deref(), Some("TIFF"), "the extension when the MIME type says nothing");
        p.mime_type = "video/mp4".into();
        assert!(p.is_video());
        p.mime_type = "image/svg+xml".into();
        assert_eq!(p.format_label().as_deref(), Some("SVG"));
        p.width = Some(0);
        assert_eq!(p.dimensions(), None);
    }

    #[test]
    fn sizes_are_written_the_french_way() {
        assert_eq!(fmt_size(0), "0 o");
        assert_eq!(fmt_size(812), "812 o");
        assert_eq!(fmt_size(188_416), "184,0 Ko");
        assert_eq!(fmt_size(3_250_000), "3,1 Mo");
        assert_eq!(fmt_size(3 * 1_073_741_824), "3,00 Go");
        assert_eq!(fmt_size(-5), "0 o", "a negative size is clamped");
    }

    #[test]
    fn dates_are_french_with_the_right_weekday() {
        // 2026-10-09 is a Friday, 2026-06-30 a Tuesday, 2000-01-01 a Saturday, 2024-02-29 a Thursday.
        assert_eq!(fmt_long_date("2026-10-09T14:05:12.123456Z").as_deref(), Some("Ven. 9 octobre 2026"));
        assert_eq!(fmt_long_date("2026-06-30T14:22:05Z").as_deref(), Some("Mar. 30 juin 2026"));
        assert_eq!(fmt_long_date("2000-01-01T00:00:00Z").as_deref(), Some("Sam. 1 janvier 2000"));
        assert_eq!(fmt_long_date("2024-02-29").as_deref(), Some("Jeu. 29 février 2024"));
        assert_eq!(fmt_long_date("1899-12-31T00:00:00Z"), None, "an unset date");
        assert_eq!(fmt_long_date("not a date"), None);
        assert_eq!(fmt_long_date("2026-13-01T00:00:00Z"), None, "a month out of range");
        assert_eq!(fmt_time("2026-10-09T14:05:12Z").as_deref(), Some("14:05"));
        assert_eq!(fmt_time("2026-10-09T04:05:12+02:00").as_deref(), Some("04:05"), "the wall clock as written");
        assert_eq!(fmt_time("2026-10-09"), None, "a date-only value has no time");
    }

    #[test]
    fn the_info_lines_skip_what_is_unknown() {
        let mut p = photo("1");
        assert_eq!(details_line(&p), "4032×3024 · 3,1 Mo · JPEG");
        assert_eq!(where_line(&p), "Google Pixel 8 · 48.85660, 2.35220");
        p.width = None;
        p.size_bytes = 0;
        p.camera_make = None;
        p.camera_model = None;
        assert_eq!(details_line(&p), "JPEG");
        assert_eq!(where_line(&p), "48.85660, 2.35220");
        p.gps_lat = None;
        assert_eq!(where_line(&p), "");
    }
}
