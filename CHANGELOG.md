# Changelog

All notable changes to **kubuno-photos** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and this
project adheres to [Semantic Versioning](https://semver.org/). Entries are added under
`[Unreleased]` **as the change is made**; `_tools/release.sh` stamps them under the version
number at release time, and CI publishes that section as the GitHub Release notes.

## [Unreleased]

## [0.1.11] - 2026-12-10

### Added

- **Demo mode** (`KUBUNO_DEMO_MODE=1`, set by the core on a public demo). Photos never fetches an external address, so nothing is disabled; each user gets, on first access, an album of a few small generated gradient pictures as sample content.

### Fixed
- `build_kbpkg.sh` no longer fails on Windows (Git Bash) with "Système non pris en charge : Windows_NT": the `OS` environment variable that Windows sets is now recognised (as are MINGW/MSYS/Cygwin `uname` values) and maps to the `windows` target.

## [0.1.10] - 2026-12-10

### Changed
- Visual Studio web projects (`.esproj`) now reference `Kubuno.Web.Sdk` 1.0.2, the version shipped with the Kubuno Visual Studio extension, which removes the MSB4240 conflicting-version warning when building a solution.
- Mobile app built on the Kubuno mobile crates 0.1.5-alpha.
- Rust projects now build with `Kubuno.Rust.Sdk` 1.1.2, which fixes the workspace build arguments being passed to cargo as a single argument.
- Mobile app: the shared mobile crates are now pinned to `mobile-v0.1.2-alpha` (platform services, long press, colour emoji).
- Mobile app: the photo picker, the camera, the clipboard and the share sheet are now wired to the shared platform services, so importing from the device, taking a photo or a video, copying a share link and sending the original through the OS share sheet work as soon as the shell provides them (iOS and, with the Java glue of the shared crates, Android).
- Mobile app: the Android crate declares the Java glue activity and the notification permission, and `mobile/android/build-apk.sh` builds the APK with it from this repository (no core checkout).

### Fixed
- Mobile app: the Android build now passes `cargo clippy -D warnings` (a false-positive thread-local lint on the Android target is silenced), and the lock file follows the shared mobile crates.

### Added
- **Mobile app: share a photo.** The viewer has a Share button opening a screen that creates a public link to the photo
  (copyable) and can hand the original file to the OS share sheet. The clipboard and the file hand-off are provided by
  the Android / iOS shell through documented hooks (`set_clipboard_hook`, `set_share_hook`); until a shell installs
  them the screen says so.
- **Mobile app: upload photos and videos from the device.** The Créer tab offers « Prendre une photo », « Filmer une
  vidéo » and « Importer depuis l'appareil ». What the device picks or captures is sent to your library (one request
  per file, read piece by piece, files up to 200 MB) and followed on a Transferts screen with its progress, the
  reason when the server refuses a file and a tap to retry; the gallery reloads once every transfer has ended. The
  camera and the picker are provided by the Android / iOS shell through documented hooks (`set_capture_hook`,
  `set_picker`, then `upload_files`); until a shell installs them the tab says the feature is not available yet.
- **Mobile app: selection mode.** A button in the top bar of the gallery, an album and the search turns on the selection
  mode: tapping a tile selects it (a check mark and a tint on the tile) instead of opening it, and the action bar acts
  on the whole selection - add it to an album (or to a new one), take it out of the open album, move it to the trash
  (after a confirmation), and, in the trash, restore it or delete it for good. A photo the server refuses stays
  selected and is counted in a message.
- **Mobile app: albums.** The Albums tab shows your albums as cards with their cover and item count; tap one to open
  it as a grid. Create an album, rename it or delete it (after a confirmation: its photos stay in your library) from
  the Albums tab and the album screen. From the viewer, add the photo on screen to an album through a picker (or create
  a new album with it, which becomes its cover), and, inside an album, take the photo out of the album without deleting
  it or make it the album cover. The bottom navigation switches between Photos and Albums.
- **Mobile app: search.** The search button of the gallery opens a full-screen search: type a keyword and press Enter,
  or pick a category (Favoris, Vidéos, Corbeille); the results are a grid of thumbnails that open in the viewer, which
  pages over the results. Photos opened from the trash can be restored or deleted for good, and the gallery reloads
  when you leave the search after a restore.
- **Mobile app: favourite, description and trash from the viewer.** The viewer now has an action row: star or unstar
  the photo (shown at once, rolled back with a message if the server refuses), edit its description in a dialog, and
  move it to the trash after a confirmation (the viewer then shows the next photo, or closes on the last one). A photo
  opened from the trash offers Restore and Delete for good (confirmed, irreversible). Unit tests run the real requests
  against a fake HTTP server.
- **Mobile app: browse your photo library from your Kubuno server (read-only first pass).** The Rust mobile app's
  gallery is now driven by the live Photos module instead of sample pictures. It opens the shared sign-in when no
  session is stored (or restores the last one), loads your library newest first and shows it as a scrolling grid of
  square thumbnails (four per row, with a play badge on videos and a star on favourites); « Charger plus de photos »
  fetches the next page. Tapping a photo opens the viewer: the full picture fitted on a black background, the date and
  time it was taken, its position in the library (« 3 / 120 »), its name, size, dimensions and format, the camera and
  GPS position when known, and its description, with Previous / Next buttons. The account screen shows who is signed in
  and signs out. Thumbnails are downloaded only for the tiles on (or one row from) the screen and kept in a
  memory-capped cache (20 MB), so a large library stays light. Albums, search, upload, sharing, the favourite toggle,
  deleting, the date sections and pinch-to-zoom in the viewer are not wired yet.
- **Mobile app**: the Kubuno Photos Android app now lives in this repository under `mobile/` (moved from the `kubuno/mobile` repository with its history). It builds on its own against the shared Kubuno mobile libraries published from the core (`com.kubuno.mobile:*`), and a `mobile-v<version>` tag releases its APK (workflow `mobile.yml`).

### Changed
- Mobile client now depends on core's mobile crates through the published `mobile-v0.1.1-alpha` tag, so the repository builds on its own.

- **The mobile app moves to Kubuno views (Rust), laid out like the desktop app.** `mobile/` is now a Cargo
  workspace: `common/kubuno-photos-mobile-common` (the app's `.kbview` screens, edited in Visual Studio, and the sample photos they show),
  `android/kubuno-photos-mobile-android` (the APK - package `com.kubuno.photos`, launcher icon = the module's web logo)
  and `ios/kubuno-photos-mobile-ios`, shown in the Visual Studio solution under `Mobile/Common`, `Mobile/Android` and
  `Mobile/iOS`. The screens used to live inside the core's mobile renderer; they are now the module's own, rendered
  and run by the shared Kubuno mobile renderer and Android / iOS shells of the core. The previous Photos
  Kotlin/Jetpack Compose app is retired from `mobile/` - it stays in the git history as the functional reference for
  migrating the app's behaviour (data, server calls), which is still to come. The `mobile` workflow builds the new
  APK with cargo-apk.
- **The repository is organised by platform.** The server (its sources, migrations, tests and configuration
  example) moves to `server/` and the web frontend to `web/`, with their history. The `.kbpkg` is unchanged
  (same files, same contents); the build script, the CI workflows, the Makefile and the Visual Studio solution
  follow.

## [0.1.9] - 2026-10-05

### Changed

- **Visual Studio solution versioned with the repository** (`Kubuno.Photos.slnx`, generated by vskubuno, the naming of
  every Kubuno repository): the server is the project `Kubuno.Photos.Server`, the frontend `Kubuno.Photos.Web`, in
  the solution folders Server, Libraries and Frontend, with the shared launch profile "Photos (Kubuno Core + browser)".
  The crate and npm names do not change.

### Added

- **Photos now runs on PostgreSQL, MySQL/MariaDB or SQLite, chosen at run time.**
  A single build ships all three drivers; the administrator picks the engine in
  configuration (`database.engine`), and the module connects to whichever is
  named - no separate build per engine. SQLite needs no server at all, storing
  the module's data in a file, which makes a small single-machine install
  possible without running a database.

### Changed

- **Database access rewritten on the shared `kubuno-db` foundation.** Every query
  is expressed once in PostgreSQL's placeholder style and translated per engine;
  the constructs that differ between engines (conditional aggregates for the
  storage report, `RETURNING` on insert/update/delete, upserts, case-insensitive
  search, date-window filters and null-last ordering) are produced in each
  engine's own dialect. Behaviour on PostgreSQL is unchanged.
- **Migrations are now provided for each engine** under `migrations/postgres`,
  `migrations/mysql` and `migrations/sqlite`, kept inside the module's own
  namespace (a PostgreSQL schema, a MySQL database, or an attached SQLite file).

### Security

- **A share link no longer serves a photo that is in the trash.** Moving a photo to the trash closes its public links at once (restoring it reopens them); before, the link kept showing and downloading the photo until the trash was emptied.
- **Turning public sharing off now disables the links already handed out**, not only the creation of new ones.
- **A link that cannot be served answers the same "not found" whatever the reason** (unknown, expired, trashed photo, album link, sharing off), and the public link page no longer discloses the owner's account id.

- **Thumbnails, album covers, the viewer and downloads no longer rely on the access-token cookie the web
  client used to keep readable by page scripts**; they load with short-lived signed tickets. Requires a Kubuno core that issues signed tickets (`POST /api/v1/auth/tickets`) and `@kubuno/sdk` with the signed-URL helpers.
- **Security fixes from the shared database layer (kubuno-db 0.9.0).** The
  database password can no longer appear in a log through the debug output of
  the database settings.

- **Database driver updated past an unfixable advisory.** The previous line
  pulled in an RSA implementation vulnerable to a timing side-channel
  (RUSTSEC-2023-0071) for which no fix will ever exist. The new line does not
  depend on it at all, and it refuses any SQL string built at run time unless it
  has been audited - the queries here were checked and marked.
- **Input validation library updated.** The version in use carried
  RUSTSEC-2024-0421 through its domain-name parser, which accepted Punycode
  labels that decode to plain ASCII - a mismatch an attacker can use to make two
  different names look like one.

### Fixed

- **Files kept on the server's local storage are found again on Windows and under symlinked storage
  roots** (shared storage layer updated to kubuno-storage 0.1.2).
- **Database migrations keep the same checksum on every OS.** The repository now
  pins line endings to LF (`.gitattributes`), so a checkout on Windows no longer
  turns SQL migrations, scripts, manifests or sources into CRLF. A database
  migrated by a Linux build is therefore no longer refused by a Windows or macOS
  build of the same version because its migration checksums differ.

## [0.1.8] - 2026-09-18

### Security

- **HTTP/2 layer updated to a patched release.** `h2` moves from 0.4.15 to
  0.4.19, closing a denial of service through unbounded empty DATA frames
  (RUSTSEC-2026-0258).
- **Error library updated to a patched release.** `anyhow` moves from 1.0.102
  to 1.0.104, closing an unsoundness in `Error::downcast_mut()`
  (RUSTSEC-2026-0190).
- **TLS library updated to a patched release.** The pinned `rustls` carried
  RUSTSEC-2026-0285 (medium). Every outbound HTTPS connection goes through it.

## [0.1.7] - 2026-09-18

### Changed



- **This module now installs as a Kubuno package (`.kbpkg`) only.** Its system
  packages (Debian/RPM and the Windows and macOS installers) are no longer
  built: the module is distributed as one `.kbpkg` per platform (Linux, Windows,
  macOS) that the Kubuno server installs itself - from the admin console, or
  offline with `kubuno modules:install <file>.kbpkg`.
- **Dates are formatted by the platform now, not by a library.** `date-fns` is
  gone from this module: the shared SDK exposes helpers built on `Intl`, which is
  localised for every language we ship and needs no locale bundle loaded. Call
  sites say what a date is FOR - `formatDate(d, 'date')` - and the platform
  decides how to write it, so a reader in Japanese no longer gets a French
  layout. Machine formats (keys, `<input type="date">` values) go through
  `toISODate` and friends, built from local calendar fields so the day cannot
  shift near midnight.
- **The README now opens with the module's logo.** The public README on
  GitHub now shows the module's designer logo (the same PNG shown as the
  browser tab icon and in the applications menu) at the top of the page - the
  repository landing now matches the icon a signed-in user sees inside the
  platform. The image ships in-repo, under `.github/logo.png`, so it renders
  even when the repo is browsed offline.

- **New Photos logo** - a hexagon holding a rainbow aperture inside a blue
  ring, used as the browser-tab icon and in the applications menu. It
  replaces the generic image icon and is raster (PNG) designer artwork; the
  Photos tab now has an icon of its own.




### Fixed


- **A withdrawn dependency is no longer used.** A crate deep in the tree
  (`spin` 0.9.8, pulled in through the HTTP stack) was yanked by its authors.
  No vulnerability was announced, but a withdrawn crate has no business in a
  release; the lockfile now takes the version that replaced it.
- **The package could not be built where `zip` is absent.** The Windows job of
  the continuous integration has no `zip`, so the Windows package was simply lost
  the first time it was attempted - a script failure, not a build failure. The
  builder now falls back to 7-Zip, then to PowerShell.
### Added

- **This module now ships a `.kbpkg`** - the single package format a Kubuno
  server installs by itself, the same file on Linux, Windows and macOS. It
  carries the same binary, interface and manifest as the system packages,
  arranged the way the server expects to find a module on disk, plus a
  `SHA256SUMS` so a copy carried offline can be checked without the catalogue.
  Nothing changes for existing installations: the `.deb`, `.rpm`, `.exe` and
  `.pkg` are still published, and a catalogue that sees both simply prefers the
  new one. It is also the only format the server can unpack without an external
  tool, which is what makes one-click installation possible away from
  Debian-like systems.
### Fixed

- **A built package could be thrown away instead of published.** The job that
  attaches a package to the release waited ten minutes for another workflow to
  create that release, then gave up with "release never appeared - build.yml
  likely failed". The diagnosis was wrong: on a repository whose `.deb` takes
  longer than ten minutes to build, the release simply did not exist yet, and a
  package that had built perfectly was discarded. Four modules reached v0.1.6
  with packages missing for some systems because of it. The job now creates the
  release itself when it is missing, so it no longer depends on another workflow
  finishing first.
### Added

- **Security policy and CI quality gate.** A `SECURITY.md` documents how to
  report vulnerabilities, and a CI workflow enforces `clippy -D warnings`, a
  dependency-vulnerability audit (`cargo audit`) and the frontend typecheck/tests.

### Security

- **Photos now authenticates proxied requests from a signed token instead of
  trusting plain headers.** Requests must carry a valid `X-Kubuno-Auth` token
  minted by the core with this module's internal secret (see `kubuno-modauth`),
  rather than reading `X-Kubuno-User-*` headers at face value - which any process
  reaching Photos's loopback port could otherwise forge to act as any user.

## [0.1.6] - 2026-08-19

### Changed

- **Pill-shaped buttons are gone from the interface.** Filter chips, view
  segments, tab selectors and action buttons that were drawn as pills now use the
  same 4 px corner radius as every other button - the shape set them apart for no
  reason other than habit. Round buttons that hold a lone icon, avatars, status
  dots and non-clickable badges keep their shape: a circle around a single glyph
  is not a pill.

- Theme tokens: two colours for navigation labels (`--color-text-nav`,
  `--color-text-nav-active`). Every module carries the same token sheet, so the
  values must match across them - whichever bundle loads last would otherwise
  win. No visible change inside this module.

### Changed

- Default application background token aligned with the core (`--body-bg` `#f8fafd`). Only
  visible when the module runs standalone: inside the shell the active theme sets it.

[Unreleased]: https://github.com/kubuno/photos/compare/v0.1.11...HEAD
[0.1.11]: https://github.com/kubuno/photos/releases/tag/v0.1.11
[0.1.10]: https://github.com/kubuno/photos/releases/tag/v0.1.10
[0.1.9]: https://github.com/kubuno/photos/releases/tag/v0.1.9
[0.1.8]: https://github.com/kubuno/photos/releases/tag/v0.1.8
[0.1.7]: https://github.com/kubuno/photos/releases/tag/v0.1.7
[0.1.6]: https://github.com/kubuno/photos/releases/tag/v0.1.6
