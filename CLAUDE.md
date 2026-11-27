# NZBsweeper

## Two UIs, one standard

This repo has two desktop apps on top of the same Rust engine (`crates/sweeper-core`):

- **egui app** — `crates/sweeper-desktop` (Linux, Windows, macOS). Run with `./run.sh`.
- **SwiftUI app** — `Sources/NZBsweeper` (macOS only, engine via `build/SweeperFFI.xcframework`). Run with `./run.sh -swift`.

**Every change goes into both apps**: features, settings, layout, look, menus, shortcuts, dialogs, texts and
bug fixes. Do it in the same task without being asked.

**egui is the gold standard.** When the two differ, the SwiftUI app follows the egui app. Leave out only what
cannot apply to a Mac-only SwiftUI app (Linux- or Windows-only code), and say so.

After a change, build, run and check both apps.
