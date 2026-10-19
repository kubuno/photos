//! Turning the JPEG bytes the Photos server sends into pixmaps the renderer can draw, within a memory budget.
//!
//! The shared renderer decodes only the JPEGs an app embeds (`Image="key"`), so the photos fetched from the server are
//! decoded here and painted by the app's own host controls (`controls`). Both derivatives the server makes (the
//! thumbnail and the preview) are JPEGs. Decoding allocates about seven bytes per pixel at its peak, so the pixel
//! count is read from the JPEG header first and an oversized picture is refused before anything is allocated.

use kubuno_mobile_account::ApiError;
use kubuno_mobile_render::decode_jpeg;
use kubuno_mobile_render::tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};

/// The most pixels a picture may have to be decoded (a 4 MP picture is 16 MB once decoded, 28 MB at the decoder's
/// peak). The server's default derivatives are far below it (a 256 px thumbnail, a 1200 px preview).
pub const MAX_DECODE_PIXELS: u64 = 4_000_000;

/// Why a picture could not be turned into a pixmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageError {
    /// The bytes are not a JPEG (the server falls back to the original file when it made no preview).
    NotJpeg,
    /// The picture has more than [`MAX_DECODE_PIXELS`] pixels.
    TooLarge,
    /// A JPEG the decoder cannot read (a CMYK file, a truncated one).
    Undecodable,
}

/// A failed picture load: the server call, or the picture itself.
#[derive(Debug)]
pub enum LoadError {
    Api(ApiError),
    Image(ImageError),
}

impl LoadError {
    /// Whether the session is over (the refresh token was rejected), so the user must sign in again.
    pub fn is_session_expired(&self) -> bool {
        matches!(self, LoadError::Api(e) if e.class() == kubuno_mobile_account::ErrorClass::SessionExpired)
    }
}

/// The `(width, height)` a JPEG declares in its start-of-frame header, without decoding it. `None` when the bytes are
/// not a JPEG, or no frame header precedes the image data.
pub fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(0..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2usize;
    loop {
        // Every segment starts with 0xFF and a marker; extra 0xFF bytes before the marker are padding.
        if *bytes.get(i)? != 0xFF {
            return None;
        }
        let mut marker = *bytes.get(i + 1)?;
        i += 2;
        while marker == 0xFF {
            marker = *bytes.get(i)?;
            i += 1;
        }
        match marker {
            // Markers without a length: standalone (TEM, RSTn, SOI).
            0x01 | 0xD0..=0xD8 => continue,
            // End of image, or the scan starts before any frame header was met.
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let len = u16::from_be_bytes([*bytes.get(i)?, *bytes.get(i + 1)?]) as usize;
        // SOF0..SOF15, except DHT (C4), JPG (C8) and DAC (CC).
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let height = u16::from_be_bytes([*bytes.get(i + 3)?, *bytes.get(i + 4)?]);
            let width = u16::from_be_bytes([*bytes.get(i + 5)?, *bytes.get(i + 6)?]);
            return Some((u32::from(width), u32::from(height)));
        }
        if len < 2 {
            return None;
        }
        i += len;
    }
}

/// Decode JPEG bytes to a pixmap, refusing a picture of more than [`MAX_DECODE_PIXELS`] pixels before decoding it.
pub fn decode_limited(bytes: &[u8]) -> Result<Pixmap, ImageError> {
    let Some((w, h)) = jpeg_size(bytes) else { return Err(ImageError::NotJpeg) };
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        return Err(ImageError::TooLarge);
    }
    decode_jpeg(bytes).ok_or(ImageError::Undecodable)
}

/// `src` scaled to cover a `w` x `h` box and centre-cropped to it (what a square gallery tile shows). The result is
/// exactly `w` x `h`, so it can be drawn 1:1 later and the (larger) decoded picture dropped: a cell costs the same
/// few hundred KB whatever size the server's thumbnails are.
pub fn fit_cover(src: &Pixmap, w: u32, h: u32) -> Option<Pixmap> {
    let mut out = Pixmap::new(w, h)?;
    let (sw, sh) = (src.width() as f32, src.height() as f32);
    let scale = (w as f32 / sw).max(h as f32 / sh);
    let ox = (w as f32 - sw * scale) / 2.0;
    let oy = (h as f32 - sh * scale) / 2.0;
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
    out.draw_pixmap(0, 0, src.as_ref(), &paint, Transform::from_row(scale, 0.0, 0.0, scale, ox, oy), None);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const P01: &[u8] = include_bytes!("assets/photos/p01.jpg");

    /// A JPEG header that declares `w` x `h` and then ends (enough for the size scan, not for a decode).
    fn header(w: u16, h: u16) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8];
        // An APP0 segment first, to prove segments are skipped by their length.
        v.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x04, 0xAA, 0xBB]);
        // SOF0: length 17, precision 8, height, width, 3 components.
        v.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x11, 0x08]);
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        v
    }

    #[test]
    fn the_size_comes_from_the_frame_header() {
        assert_eq!(jpeg_size(&header(1200, 800)), Some((1200, 800)));
        let decoded = decode_jpeg(P01).expect("the sample photo decodes");
        assert_eq!(jpeg_size(P01), Some((decoded.width(), decoded.height())), "same size as a full decode");
    }

    #[test]
    fn something_that_is_not_a_jpeg_has_no_size() {
        assert_eq!(jpeg_size(b""), None);
        assert_eq!(jpeg_size(&[0x89, b'P', b'N', b'G', 13, 10, 26, 10]), None);
        assert_eq!(jpeg_size(&[0xFF, 0xD8]), None, "a header with no frame");
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02]), None, "the scan starts before any frame");
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01]), None, "a truncated frame header");
    }

    #[test]
    fn decoding_refuses_a_picture_over_the_budget_before_allocating() {
        assert_eq!(decode_limited(&header(3000, 2000)).err(), Some(ImageError::TooLarge));
        assert_eq!(decode_limited(b"not an image").err(), Some(ImageError::NotJpeg));
        assert_eq!(decode_limited(&header(100, 100)).err(), Some(ImageError::Undecodable), "a header with no image data");
        let pm = decode_limited(P01).expect("a normal photo decodes");
        assert!(u64::from(pm.width()) * u64::from(pm.height()) <= MAX_DECODE_PIXELS);
    }

    #[test]
    fn a_cover_fit_fills_the_box_exactly_and_crops_the_centre() {
        // A 4x2 picture: the left half red, the right half blue.
        let mut src = Pixmap::new(4, 2).expect("pixmap");
        for (i, px) in src.pixels_mut().iter_mut().enumerate() {
            let x = i % 4;
            *px = if x < 2 {
                kubuno_mobile_render::tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255)
            } else {
                kubuno_mobile_render::tiny_skia::PremultipliedColorU8::from_rgba(0, 0, 255, 255)
            }
            .expect("colour");
        }
        // A 2x2 square covers the picture at 1:1 and keeps its middle columns: red on the left, blue on the right.
        let out = fit_cover(&src, 2, 2).expect("fit");
        assert_eq!((out.width(), out.height()), (2, 2));
        let left = out.pixel(0, 1).expect("left");
        let right = out.pixel(1, 1).expect("right");
        assert_eq!((left.red(), left.blue()), (255, 0));
        assert_eq!((right.red(), right.blue()), (0, 255));
        // Every pixel is covered (no transparent sliver at the edges), also when scaling down and up.
        for (w, h) in [(3, 3), (7, 5), (1, 1), (9, 2)] {
            let out = fit_cover(&src, w, h).expect("fit");
            assert!(out.pixels().iter().all(|p| p.alpha() == 255), "{w}x{h} fully covered");
        }
        assert!(fit_cover(&src, 0, 4).is_none(), "an empty box has no pixmap");
    }
}
