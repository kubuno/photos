//! Demo mode (`KUBUNO_DEMO_MODE=1`, set by the core on a public demo).
//!
//! Photos never fetches a user-supplied URL, so nothing has to be refused. In
//! the demo each user gets, the first time photos or albums are listed, a few
//! small generated gradient pictures gathered in one album.

use bytes::Bytes;
use image::{ImageFormat, Rgb, RgbImage};
use kubuno_db::params;
use std::io::Cursor;
use uuid::Uuid;

use crate::{
    models::{AddPhotosToAlbumDto, CreateAlbumDto},
    services::{album_service, photo_service},
    state::AppState,
};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 400;

/// Sample pictures: (file name, top-left colour, bottom-right colour).
const PICTURES: &[(&str, [u8; 3], [u8; 3])] = &[
    ("sunrise.png", [255, 170, 80], [120, 60, 150]),
    ("ocean.png", [30, 120, 200], [10, 30, 90]),
    ("forest.png", [90, 180, 100], [15, 70, 50]),
    ("dunes.png", [240, 210, 150], [190, 120, 60]),
    ("aurora.png", [60, 220, 170], [60, 40, 140]),
    ("meadow.png", [200, 230, 120], [60, 140, 80]),
];

/// Encodes a diagonal two-colour gradient as a PNG.
pub fn gradient_png(from: [u8; 3], to: [u8; 3]) -> Vec<u8> {
    let mut img = RgbImage::new(WIDTH, HEIGHT);
    let span = (WIDTH + HEIGHT - 2) as f32;
    for (x, y, px) in img.enumerate_pixels_mut() {
        let t = (x + y) as f32 / span;
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        *px = Rgb([mix(from[0], to[0]), mix(from[1], to[1]), mix(from[2], to[2])]);
    }
    let mut out = Cursor::new(Vec::new());
    if img.write_to(&mut out, ImageFormat::Png).is_err() {
        return Vec::new();
    }
    out.into_inner()
}

/// Seeds the sample album of `user_id` when the user has no photo and no album.
/// A no-op outside demo mode. Failures are logged and ignored.
pub async fn ensure_seed(state: &AppState, user_id: Uuid) {
    if !state.settings.demo_mode {
        return;
    }
    if let Err(e) = seed(state, user_id).await {
        tracing::error!(error = %e, user_id = %user_id, "Demo sample photos could not be created");
    }
}

/// Serialises seeding so the parallel first requests of a page load do not seed twice.
static SEED_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn seed(state: &AppState, user_id: Uuid) -> anyhow::Result<()> {
    let _guard = SEED_LOCK.lock().await;
    let photos: i64 = state
        .db
        .fetch_scalar("SELECT COUNT(*) FROM photos.photos WHERE owner_id = $1", params![user_id])
        .await?;
    let albums: i64 = state
        .db
        .fetch_scalar("SELECT COUNT(*) FROM photos.albums WHERE owner_id = $1", params![user_id])
        .await?;
    if photos > 0 || albums > 0 {
        return Ok(());
    }
    let inst = state.instance();
    let mut ids = Vec::new();
    for (name, from, to) in PICTURES {
        let png = gradient_png(*from, *to);
        if png.is_empty() {
            continue;
        }
        let photo = photo_service::upload_photo(
            &state.db,
            state.storage.as_ref(),
            user_id,
            name,
            Bytes::from(png),
            photo_service::UploadLimits {
                max_bytes: inst.max_upload_bytes(),
                thumbnail_size: inst.thumbnail_size,
                preview_size: inst.preview_size,
                quality: inst.jpeg_quality,
                accept_undecodable: false,
            },
        )
        .await?;
        ids.push(photo.id);
    }
    let album = album_service::create_album(
        &state.db,
        user_id,
        CreateAlbumDto {
            name: "Demo gradients".to_string(),
            description: Some("Generated sample pictures created for the demo.".to_string()),
        },
    )
    .await?;
    album_service::add_photos(&state.db, album.id, user_id, AddPhotosToAlbumDto { photo_ids: ids }).await?;
    tracing::info!(user_id = %user_id, "Demo sample photos created");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradients_decode_as_png() {
        for (_, from, to) in PICTURES {
            let bytes = gradient_png(*from, *to);
            let img = image::load_from_memory(&bytes).expect("valid png");
            assert_eq!((img.width(), img.height()), (WIDTH, HEIGHT));
            assert!(bytes.len() < 200_000);
        }
    }
}
