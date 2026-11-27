# NZBsweeper

A fast, no-fuss Usenet downloader for Linux, Windows and macOS. Drop in an `.nzb` file and NZBsweeper downloads,
checks, repairs, unpacks, cleans up and puts the result in your completed folder.

![NZBsweeper downloading Linux ISO images](docs/screenshot.png)

*The cross-platform app on macOS: three finished jobs (repaired, extracted and cleaned up) and a queue of Linux
images, colored by download group.*

| Windows | Linux (GNOME) | macOS (SwiftUI app) |
| --- | --- | --- |
| ![The cross-platform app on Windows 11](docs/screenshot-windows.png) | ![The cross-platform app on Ubuntu](docs/screenshot-linux.png) | ![The native SwiftUI app on macOS](docs/screenshot-macos-swiftui.png) |

The engine is written in Rust. On top of it sit two apps: an egui app for Linux, Windows and macOS, and a native
SwiftUI app for macOS. Both use the same settings and queue.

## Features

### Downloading

- **Multiple servers** with TLS, per-server connection counts, and **backup servers** that only get articles every
  primary server is missing.
- **Smart downloading**: PAR2 recovery volumes are only fetched when a repair actually needs them.
- **Queue control**: reorder, pause and resume single jobs or everything, set priorities (low, normal, high), and
  pause new or password-protected downloads automatically.
- **Speed limit** that you can switch on for a while or for good, plus a **weekly scheduler** that pauses or slows
  downloads at set hours.
- **Download groups** (categories) with their own color, priority and completed folder. Jobs are assigned
  automatically by name and size rules.
- **Watch folder** for new `.nzb` files. You can also add NZBs from a URL or by double-clicking them in your file
  manager.
- **VPN check**: shows whether the connections to your servers go through a VPN. The optional **kill switch** ties
  downloads to the VPN and holds them while it is down.
- **Resume after a restart**: the queue is kept in SQLite, so nothing is lost when the app quits or crashes.

### Post-processing

Every finished download runs through **check → repair → join → extract → de-obfuscate → clean up → move to
completed**:

- **SmartCheck** skips the PAR2 check when every article arrived with a valid yEnc CRC.
- **Repair** with par2. **Extraction** with 7-Zip, recursive, so archives inside archives are unpacked too.
- **De-obfuscation** gives randomly named files a usable name again.
- **Cleanup expressions** remove samples, NFO, SFV and similar leftovers. You can edit the list (wildcards or regular
  expressions).

### Integration

- A **remote HTTP API** (API level 2.3) so **Sonarr** and **Radarr** can send downloads and read
  the queue. It is protected by an API key and an optional IP whitelist.
- Server passwords are stored in `credentials.json` in the app's support folder on macOS, Windows and Linux alike (no Keychain, Credential Manager or Secret Service). On macOS and Linux only your user can read the file; on Windows it is protected by your user profile folder's permissions.
- Optionally keeps the computer awake while downloads are running.

## Install

Packages for every platform are built by the `Package` workflow and attached to the GitHub releases:

| Platform | Package |
| --- | --- |
| Windows | `NZBsweeper-<v>-windows-x64-setup.exe` (per-user or all-users install), or the portable `.zip` |
| Linux | `nzbsweeper_<v>-1_<arch>.deb`, or `NZBsweeper-<v>-<arch>.AppImage` |
| macOS | `NZBsweeper-<v>-macos.dmg` (the egui app, universal: Apple silicon and Intel) |

The Windows installer, the AppImage and the DMG include par2 (par2cmdline-turbo) and 7-Zip. The `.deb` uses the
distribution's `par2` and `7zip` packages. All packages register the `.nzb` file type.

`nzbsweeper --version` prints the version and the par2, 7-Zip and unrar paths the engine found.

Settings and the queue live in `~/Library/Application Support/NZBsweeper/` (macOS), `~/.local/share/NZBsweeper/`
(Linux) or `%APPDATA%\NZBsweeper\` (Windows). Set `NZBSWEEPER_SUPPORT_DIR` to use a different folder.

## Build from source

Requirements: stable Rust, plus par2 and 7-Zip on the `PATH` (`brew install par2 sevenzip` on macOS, the `par2` and
`7zip` packages on Linux). The SwiftUI app needs macOS 15 and Xcode 16 or later.

```sh
cargo run --release -p sweeper-desktop   # cross-platform app ("nzbsweeper")
cargo test --workspace                   # engine tests (fake NNTP server, real par2/7-Zip)

./run.sh                                 # macOS: bundle and launch the egui app
./run.sh -swift                          # macOS: bundle and launch the SwiftUI app
.\run.ps1                                # Windows: build in a Podman container and launch the egui app
./scripts/build-rust.sh && swift test    # Swift bridge tests
```

The version's patch number goes up by one with every commit and every `./deploy.sh` / `.\deploy.ps1` run
(0.1.4 → 0.1.5, see `scripts/bump-version.sh`). Turn the commit hook on once per clone:

```sh
git config core.hooksPath .githooks
```

Packaging scripts write to `dist/`:

| Platform | Command |
| --- | --- |
| Windows | `.\scripts\package-windows.ps1` (needs Inno Setup 6) |
| Linux | `./scripts/package-linux.sh` (needs `cargo install cargo-deb`) |
| macOS | `./scripts/package-macos.sh` (the egui app; `UI=swift` packages the SwiftUI app; signing and notarization are set by environment variables, see the script) |

## Project layout

| Path | |
| --- | --- |
| `crates/sweeper-core` | the engine: NZB parsing, NNTP (tokio + rustls), yEnc, queue, post-processing, SQLite, remote API |
| `crates/sweeper-desktop` | egui app for Linux, Windows and macOS |
| `crates/sweeper-ffi` | UniFFI bindings for the SwiftUI app |
| `crates/sweeper-testkit` | fake NNTP and HTTP servers and release builders for tests |
| `Sources/NZBsweeper` | SwiftUI app for macOS |
| `Sources/NZBsweeperEngine` | Swift side of the engine bridge |
| `packaging/` | icons, Linux desktop files, the Inno Setup script |

## Not built yet

RSS feeds, built-in Usenet search, a web UI, HTTPS for the remote API, UUencoded posts, zipped NZBs, sleep or
shutdown when done, monthly volume limits, retention warnings, merging NZBs and video preview.
