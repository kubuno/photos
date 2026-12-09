//! Uploading photos and videos from the device. The OS shells own the picker, the camera and the permission to read what
//! they return; they hand the files to [`crate::upload_files`] as [`PickedFile`]s. The app reads a file through the
//! shell's reader a piece at a time and sends it in one multipart request (`POST /`, the `photo` part): the Photos
//! server has no chunked upload, and caps a file at the instance's `max_upload_mb` (500 MB at the most).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kubuno_mobile_account::{ApiClient, ApiError, ApiRequest};

/// The largest file the app reads into memory to send (a phone has far less memory than the server's ceiling).
pub const MAX_FILE_BYTES: u64 = 200 * 1024 * 1024;

/// How much of a picked file is read at a time.
const READ_CHUNK: usize = 1024 * 1024;

/// Reads `len` bytes of a picked file starting at `offset` (fewer at the end of the file).
pub type Reader = Arc<dyn Fn(u64, usize) -> Result<Vec<u8>, String> + Send + Sync>;

/// A photo or video the user picked or captured on the device.
#[derive(Clone)]
pub struct PickedFile {
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub read: Reader,
}

impl std::fmt::Debug for PickedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickedFile").field("name", &self.name).field("size", &self.size).finish_non_exhaustive()
    }
}

/// What the camera is asked to capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureKind {
    Photo,
    Video,
}

/// What the shell offers to let the user pick photos and videos: called when "Importer depuis l'appareil" is tapped; the
/// shell then calls [`crate::upload_files`] with what was picked.
pub type PickerHook = fn();

/// What the shell offers to capture a photo or a video: called from the "Créer" tab; the shell then calls
/// [`crate::upload_files`] with the captured file.
pub type CaptureHook = fn(CaptureKind);

static PICKER: Mutex<Option<PickerHook>> = Mutex::new(None);
static CAPTURE: Mutex<Option<CaptureHook>> = Mutex::new(None);

/// Install the OS-specific picker (the shell's, once it has one).
pub fn set_picker(hook: PickerHook) {
    if let Ok(mut p) = PICKER.lock() {
        *p = Some(hook);
    }
}

/// Install the OS-specific camera capture (the shell's, once it has one).
pub fn set_capture_hook(hook: CaptureHook) {
    if let Ok(mut c) = CAPTURE.lock() {
        *c = Some(hook);
    }
}

/// Open the picker if the shell installed one; `false` otherwise.
pub fn open_picker() -> bool {
    let hook = PICKER.lock().ok().and_then(|p| *p);
    hook.map(|h| h()).is_some()
}

/// Open the camera if the shell installed the capture hook; `false` otherwise.
pub fn open_capture(kind: CaptureKind) -> bool {
    let hook = CAPTURE.lock().ok().and_then(|c| *c);
    hook.map(|h| h(kind)).is_some()
}

/// Forget the installed hooks (tests only: the hooks are process-wide).
#[cfg(test)]
pub fn clear_hooks() {
    if let (Ok(mut p), Ok(mut c)) = (PICKER.lock(), CAPTURE.lock()) {
        *p = None;
        *c = None;
    }
}

/// A fresh unguessable-enough token for a multipart boundary or an idempotency key (time, a counter and the address of
/// a stack variable; it only has to differ from the file's bytes and from the other requests).
fn token() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let marker = 0u8;
    format!("{nanos:x}-{:x}-{:x}", COUNTER.fetch_add(1, Ordering::Relaxed), std::ptr::addr_of!(marker) as usize)
}

/// A `multipart/form-data` body holding one file part. Returns the body and the `Content-Type` header (boundary).
pub fn multipart(file_field: &str, filename: &str, mime: &str, data: &[u8]) -> (Vec<u8>, String) {
    let boundary = format!("kubuno{}", token().replace('-', ""));
    let mut body = Vec::with_capacity(data.len() + 512);
    let safe = filename.replace(['"', '\r', '\n'], "_");
    body.extend_from_slice(
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{file_field}\"; filename=\"{safe}\"\r\nContent-Type: {mime}\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

/// Why an upload failed.
#[derive(Debug)]
pub enum UploadError {
    /// The file is bigger than [`MAX_FILE_BYTES`]: nothing was read or sent.
    TooLarge,
    /// The device could not read the file.
    Read(String),
    /// The server refused or the network failed.
    Api(ApiError),
}

impl From<ApiError> for UploadError {
    fn from(e: ApiError) -> Self {
        UploadError::Api(e)
    }
}

/// Read the whole of `file` through its reader, reporting the bytes read through `progress`.
fn read_all(file: &PickedFile, progress: &(dyn Fn(u64) + Sync)) -> Result<Vec<u8>, UploadError> {
    let mut data = Vec::with_capacity(file.size as usize);
    while (data.len() as u64) < file.size {
        let want = READ_CHUNK.min((file.size - data.len() as u64) as usize);
        let piece = (file.read)(data.len() as u64, want).map_err(UploadError::Read)?;
        if piece.is_empty() {
            return Err(UploadError::Read("the file ended early".into()));
        }
        data.extend_from_slice(&piece);
        progress((data.len() as u64).min(file.size));
    }
    Ok(data)
}

/// Send `file` to the library, reporting the bytes read so far through `progress`.
pub async fn send(api: &ApiClient, file: &PickedFile, progress: &(dyn Fn(u64) + Sync)) -> Result<(), UploadError> {
    if file.size > MAX_FILE_BYTES {
        return Err(UploadError::TooLarge);
    }
    let data = read_all(file, progress)?;
    let mime = if file.mime.is_empty() { "application/octet-stream" } else { file.mime.as_str() };
    let (body, content_type) = multipart("photo", &file.name, mime, &data);
    let req = ApiRequest::post(crate::net::PHOTOS)
        .bytes(body, content_type)
        .idempotency_key(token())
        .timeout(std::time::Duration::from_secs(300));
    api.send(req).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_multipart_body_carries_the_photo_part() {
        let (body, ct) = multipart("photo", "a\"b.jpg", "image/jpeg", b"hello");
        let text = String::from_utf8_lossy(&body).into_owned();
        let boundary = ct.split("boundary=").nth(1).expect("boundary");
        assert!(text.starts_with(&format!("--{boundary}\r\n")));
        assert!(text.contains("name=\"photo\"; filename=\"a_b.jpg\""), "a quote in a name cannot break the header");
        assert!(text.contains("Content-Type: image/jpeg\r\n\r\nhello\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
    }

    #[test]
    fn tokens_differ() {
        assert_ne!(token(), token());
    }

    #[test]
    fn a_file_is_read_in_pieces_and_a_short_read_is_an_error() {
        let size = READ_CHUNK as u64 * 2 + 5;
        let file = PickedFile {
            name: "a".into(),
            mime: String::new(),
            size,
            read: Arc::new(move |offset, len| Ok(vec![7; len.min((size - offset) as usize)])),
        };
        let seen = Mutex::new(Vec::new());
        let data = read_all(&file, &|n| seen.lock().expect("lock").push(n)).expect("read");
        assert_eq!(data.len() as u64, size);
        assert_eq!(seen.lock().expect("lock").len(), 3, "three pieces");
        let short = PickedFile { size: 10, read: Arc::new(|_, _| Ok(Vec::new())), ..file };
        assert!(matches!(read_all(&short, &|_| {}), Err(UploadError::Read(_))));
    }
}
