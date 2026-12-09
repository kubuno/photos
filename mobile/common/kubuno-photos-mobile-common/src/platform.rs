//! The bridge to the shared platform services (`kubuno-mobile-platform`): the picker, the camera, the share sheet and the
//! clipboard. The shells install the OS implementations before the app's `setup`; [`install_hooks`] (called from `setup`)
//! plugs the app's hooks into them. The picker and camera hooks are installed only when the device can actually show them,
//! so the screens keep saying "not available" otherwise (for instance an Android APK built without the Java glue).

use kubuno_mobile_platform::camera::{self, CaptureKind as OsKind};
use kubuno_mobile_platform::picker::{self, PickKind, PickRequest};
use kubuno_mobile_platform::{clipboard, export, PlatformError};

use crate::upload::{self, CaptureKind, PickedFile};
use crate::upload_files;

/// The app's file type for what the platform picker or camera returned (the same bytes, read piece by piece).
fn convert(file: picker::PickedFile) -> PickedFile {
    PickedFile { read: file.reader(), name: file.name, mime: file.mime, size: file.size }
}

/// Queue what the picker or camera returned; a cancel is silent, any other error is logged.
fn deliver(result: Result<Vec<picker::PickedFile>, PlatformError>) {
    match result {
        Ok(files) => upload_files(files.into_iter().map(convert).collect()),
        Err(PlatformError::Cancelled) => {}
        Err(e) => log::warn!("KUBUNO: device import failed: {e}"),
    }
}

/// Show the system picker for photos and videos (several at once).
fn pick() {
    picker::pick_files(PickRequest { multiple: true, kind: PickKind::Media }, deliver);
}

/// Show the system camera.
fn capture(kind: CaptureKind) {
    let os = match kind {
        CaptureKind::Photo => OsKind::Photo,
        CaptureKind::Video => OsKind::Video,
    };
    camera::capture(os, |result| deliver(result.map(|f| vec![f])));
}

fn copy(text: &str) -> bool {
    clipboard::set_clipboard_text(text).is_ok()
}

fn share(name: &str, mime: &str, bytes: Vec<u8>) -> bool {
    match export::share_file(name, mime, &bytes) {
        Ok(()) | Err(PlatformError::Cancelled) => true,
        Err(e) => {
            log::warn!("KUBUNO: share failed: {e}");
            false
        }
    }
}

/// Plug the app's hooks into the platform services the shell installed.
pub fn install_hooks() {
    if picker::picker_available() {
        upload::set_picker(pick);
    }
    if camera::capture_available() {
        upload::set_capture_hook(capture);
    }
    crate::set_clipboard_hook(copy);
    crate::set_share_hook(share);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kubuno_mobile_platform::export::{ExportCall, RecordingExport};
    use kubuno_mobile_platform::picker::{BytesSource, ScriptedPicker};

    use super::*;

    #[test]
    fn a_picked_file_keeps_its_bytes_name_and_size() {
        let os = picker::PickedFile::new("DCIM/IMG_1.jpg", "image/jpeg", 5, Arc::new(BytesSource(b"hello".to_vec())));
        let app = convert(os);
        assert_eq!((app.name.as_str(), app.mime.as_str(), app.size), ("IMG_1.jpg", "image/jpeg", 5));
        assert_eq!((app.read)(1, 3).expect("read"), b"ell");
    }

    #[test]
    fn the_hooks_drive_the_installed_services() {
        let _ui = crate::testing::ui_lock();
        // Picker: the hook asks for photos and videos, several at once.
        let scripted = Arc::new(ScriptedPicker::default());
        picker::install(scripted.clone());
        upload::clear_hooks();
        install_hooks();
        assert!(upload::open_picker());
        let requests = scripted.requests.lock().expect("lock");
        assert_eq!(requests.as_slice(), &[PickRequest { multiple: true, kind: PickKind::Media }]);
        drop(requests);

        // Share and clipboard: the app's hooks reach the exporter and the clipboard.
        let recorder = Arc::new(RecordingExport::default());
        export::install(recorder.clone());
        assert!(share("a.jpg", "image/jpeg", vec![1, 2, 3]));
        let calls = recorder.calls.lock().expect("lock");
        assert!(matches!(calls.as_slice(), [ExportCall::Share(f)] if f.name == "a.jpg" && f.bytes == [1, 2, 3]));
        drop(calls);
        assert!(copy("https://example.org/x"));
        assert_eq!(clipboard::clipboard_text().expect("text").as_deref(), Some("https://example.org/x"));
        upload::clear_hooks();
    }
}
