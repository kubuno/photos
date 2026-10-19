# Kubuno Photos - mobile app

The Android and iOS app of Kubuno Photos, written in Rust with Kubuno views (`.kbview`), and laid out like the
desktop app (`../desktop`): one Cargo workspace (`Cargo.toml`), one folder per role.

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
both in the core repository (`core/mobile`), common to every module's mobile app. This repository holds the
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

Still to be migrated from the Kotlin app: albums, search, upload / capture, sharing, the favourite toggle, deleting,
the date sections of the grid, the selection mode, pinch-to-zoom, offline and the onboarding.

## Build

The core repository is expected next to this one (`../../core`), until core publishes a mobile tag.

```bash
# Portable app: tests, and the screens rendered to PNG files (any OS).
cargo test -p kubuno-photos-mobile-common
cargo run  -p kubuno-photos-mobile-common --example render_views -- <font.ttf> <out-dir>

# Android APK (needs the Android SDK + NDK and cargo-apk).
cd android/kubuno-photos-mobile-android && cargo apk build --target x86_64-linux-android

# iOS (on a Mac with the iOS SDK).
cargo build -p kubuno-photos-mobile-ios --target aarch64-apple-ios-sim
```
