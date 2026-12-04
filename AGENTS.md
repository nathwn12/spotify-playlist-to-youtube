# sp2yt — agent notes

Usage lives in `README.md`; the transfer contract lives in `docs/PROTOCOL.md`. Neither explains the four things below.

## Non-discoverable commands

- Build and install **only** through `scripts/native-build.ps1`. It runs the Rust tests, builds, refuses an exe with no icon or a version that disagrees with `native/Cargo.toml`, probes the startup time, and copies a hash-checked exe to the Desktop. A bare `cargo build` proves nothing about the artefact that ships.
- The Rust gate is `cargo test --release --manifest-path native/Cargo.toml`. It runs offline. The live parity test is opt-in because it reaches Spotify and YouTube Music.
- The legacy Python route keeps its own gate, `scripts\acceptance.cmd`, and must print `acceptance: all gates green`. Its Python gates go through `tests\state_guard.py` with a scratch `APPDATA`; invoking one directly lets `backend.py` write into the live app state.

## Landmines / do-not-touch

- `native/src/model.rs` is the contract every other module compiles against: `YtApi`, `SpotifyApi`, `Store`, `TransferControl`, `Decision`. Change it deliberately and everywhere, or not at all; a worker may make narrowly scoped changes when explicitly authorized by the owner; independently review contract changes.
- The version has one source: `native/Cargo.toml`. `native/app.rc` repeats it as the exe's `FILEVERSION`, and the build lane throws when the two disagree. Never add a third copy.
- `native/app.rc` must not include `<windows.h>`: `rc.exe` runs without the SDK include paths, refuses the file with `RC1015`, and the exe ships with no icon and no version while the build stays green. The version block is `1 VERSIONINFO`; a string-named block compiles but leaves `FileVersionInfo` empty.
- The app is one process with no local server and no WebView. Do not add an HTTP listener, a browser surface or a second window: Spotify reads and the YouTube Music search are anonymous, and the cookie is needed only to write.
- The Python and WebView implementation is the previous product, kept for the protocol record. Its version cell is `APP_VERSION` in `backend.py` and its published release is attached to the `sp2yt` tag; `v`-prefixed tags mark source versions. Do not describe either route as the other.
- The published release is attached to the `sp2yt` tag; do not describe it as `v`-tagged.
