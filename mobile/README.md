# Kubuno Photos - mobile app

The Android and iOS app of Kubuno Photos, written in Rust with Kubuno views (`.kbview`), and laid out by
platform: one Cargo workspace (`Cargo.toml`), one folder per role.

```
mobile/
├── Cargo.toml                                    the mobile Cargo workspace
├── common/kubuno-photos-mobile-common/      the complete app, portable
│   ├── src/views/*.kbview                        the screens, edited in Visual Studio
│   └── examples/render_views.rs                  render the screens to PNG, no device needed
├── android/kubuno-photos-mobile-android/    the APK's entry point (package com.kubuno.photos, launcher icon)
└── ios/kubuno-photos-mobile-ios/            the iOS app's entry point
```

The screens are rendered by the **shared Kubuno mobile renderer** and run by the **shared Android / iOS shells** -
both in the core repository (`core/mobile`, consumed through its published `mobile-v0.1.2-alpha` tag), common to every module's mobile app. This repository holds the
Kubuno Photos app only.

In Visual Studio the projects are in the module's solution, under `Mobile/Common`, `Mobile/Android` and
`Mobile/iOS`.

## Migration status

This app is the Visual Studio (Kubuno views) migration of the module's Kotlin/Jetpack Compose app, which lived in
`mobile/` before this layout and stays in the git history as the functional reference. The screens are converted,
and the **read-only core flow** is wired to the live Photos server (`common/.../src/lib.rs` = the view-model,
`net.rs` = the typed server calls, `imaging.rs` = JPEG decoding within a memory budget, `controls/` = the two host
controls that paint the server's pictures): sign-in / restored session, the library as a scrolling grid of
thumbnails (with « load more »), and the viewer (the preview, the basic information, previous / next).

The renderer cannot bind an image to the row of a list, so the grid tiles (`PhotoThumb`) and the viewer's picture
(`PhotoView`) are app-owned host controls with bounded caches; see the module docs of `controls/thumbs.rs`.

Also wired: favourite toggle, trash / restore / delete, description, albums (cards, covers, create / rename / delete,
add / remove, cover), search with filters, selection mode with bulk actions, upload (Créer tab, transfers with retry) and
sharing (public link, original). The device picker, the camera, the clipboard and the file share hand-off are wired to the
shared platform services (`src/platform.rs` plugs the hooks `set_picker` + `upload_files`, `set_capture_hook`,
`set_clipboard_hook` and `set_share_hook` into `kubuno-mobile-platform` from `setup`). The picker and the camera hooks
are installed only when the device offers them: on Android that needs the Java glue (below), without it the Créer tab
still says they are not available.

Still to be migrated: the date sections of the grid, pinch-to-zoom, offline, the onboarding / auto-backup preference. The
server has no people or places, so there is nothing to port for them.

## Build

The shared mobile crates are pulled from the core repository through a pinned git tag (`mobile-v0.1.2-alpha`); no sibling checkout is needed. An iOS build requires a Mac; an Android build requires the Android SDK and NDK.

```bash
# Portable app: tests, and the screens rendered to PNG files (any OS).
cargo test -p kubuno-photos-mobile-common
cargo run  -p kubuno-photos-mobile-common --example render_views -- <font.ttf> <out-dir>

# Android APK (needs the Android SDK + NDK, a JDK 17+ and cargo-apk). The wrapper adds the Java glue (picker, camera,
# notification taps) to the APK; it needs the pinned core tag to contain the glue (mobile-v0.1.3-alpha or later - on
# mobile-v0.1.2-alpha it stops with an explicit message and `cargo apk build` still gives an APK without picker / camera).
bash android/build-apk.sh --target aarch64-linux-android

# iOS (on a Mac with the iOS SDK).
cargo build -p kubuno-photos-mobile-ios --target aarch64-apple-ios-sim
```
