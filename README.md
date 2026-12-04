<p align="center">
  <img src="assets/icon-src.png" width="120" height="120" alt="sp2yt icon" />
</p>
<h1 align="center">sp2yt</h1>
<p align="center"><strong>Copy a public Spotify playlist into YouTube Music without an API key.</strong></p>

<p align="center">
  <img src="https://img.shields.io/badge/platform-Windows%20x64-blue" alt="platform">
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT">
</p>

<p align="center">
  <img src="assets/app.png" width="460" alt="The sp2yt window: a queued Spotify playlist on the left, its track manifest on the right, Transfer in the footer" />
</p>

## Why

sp2yt moves a public Spotify playlist into YouTube Music with no API key and no sign-in. It is one portable executable written in Rust with a native window: no WebView, no local server, no console. A cold window appears in under 200 ms and the whole app is about 5 MB.

Spotify playlists are read anonymously, and so is the YouTube Music search that matches each track. The cookie is needed only to write: creating the playlist, adding tracks, reading the count back and setting the cover. It is held DPAPI-encrypted and never logged. Every track gets a row with its outcome and reason, the landed count is read back from YouTube Music rather than assumed, and running the same playlist again resumes instead of adding everything twice.

Matching sends a title-and-artist search to YouTube Music and reads the candidates it gets back in YouTube's rank order. A candidate is eligible when its title, artist and version agree; duration from the same response can break a close tie but never rejects a candidate, and a known explicit badge can be preferred unless the source says clean. A missing badge is unknown, the matcher makes no extra request, and a wrong candidate can still be chosen — no live transfer has verified this build.

Skipped searches and writes needing a look are counted separately. A write whose outcome is unproven is never re-sent; Reset clears the visible rows but retains the record of that write, so resuming re-attaches to the same playlist instead of creating a second one.

## Install

Download `sp2yt.exe` from the [latest release](https://github.com/nathwn12/spotify-playlist-to-youtube/releases/latest) and run it. No installer, no runtime to fetch.

To build it yourself:

```bat
git clone https://github.com/nathwn12/spotify-playlist-to-youtube
cd spotify-playlist-to-youtube
cargo build --release --manifest-path native/Cargo.toml
```

The exe lands in `native\target\release\sp2yt.exe`. To build, check and install in one step, run `scripts\native-build.ps1`: it runs the tests, builds, refuses a build whose exe has no icon or a version that disagrees with `native/Cargo.toml`, probes the startup time, and copies a hash-checked exe to your Desktop.

The version cell is `native/Cargo.toml`; released versions are the dated headings in [CHANGELOG.md](CHANGELOG.md).

## Use it

1. Paste a public Spotify link, or a `spotify:` URI, into the field and press Add (or Enter). The card shows the playlist with its cover and track count, and the right panel lists its tracks.
2. Connect YouTube Music once. The gear opens the connect sheet, which offers a `music.youtube.com_cookies.txt` it finds on your Desktop or in Downloads, takes a file you choose, or takes pasted cookie text. The cookie is checked before it is saved, survives a restart, and a stale export is refused with the one action that fixes it.
3. Press Transfer. Rows move as each track is matched and added, and the footer counts done against queued.

### First-run cookie export

Writing to YouTube Music needs a cookie from a browser where you are signed in:

1. Sign in to YouTube Music in your browser. sp2yt itself never signs in; it uses the cookie to verify the connection and for authenticated writes.
2. Use a trusted browser cookie-export extension to export a Netscape `cookies.txt` from that signed-in music.youtube.com session, including the YouTube auth cookies (for example SAPISID). Treat the export like a password: keep it private, and never paste it into an issue, log or message.
3. Get the export into sp2yt one of these ways:
   - If your extension can copy it, copy the export to the clipboard. With no cookie saved yet sp2yt adopts it straight away; a changed export may be offered with Use and Dismiss.
   - Save the export on your Desktop or in Downloads; sp2yt scans a limited set of files there. Valid `.txt` or `.cookies` exports that pass its check are auto-detected; `music.youtube.com_cookies.txt` is just a conventional name.
   - Use Choose cookie file to pick the `.txt` export yourself.

Queue as many playlists as you like; they transfer one after another. Cancel stops at the next safe boundary and the card becomes resumable, and a run interrupted by closing the app comes back as interrupted rather than done — resume re-attaches to the playlist it already created instead of adding everything twice.

The connect sheet also holds the advanced controls: privacy (Private, Unlisted or Public), the row filters, the audit tail, and Reset.

## Configure it

| Setting | Where | Default | Notes |
| --- | --- | --- | --- |
| YouTube Music cookie | Connect sheet | Unset | Detected on Desktop or Downloads, or chosen by hand, or pasted; DPAPI-encrypted; Replace and Remove sit on the sheet |
| Privacy | Connect sheet | Private | Private, Unlisted or Public, applied to the playlist it creates |
| Filters | Connect sheet | All rows | Narrows retained results to one outcome |

## Requirements

- Windows 10 or 11, x64. Nothing else to install: the window, the styling and the HTTP client are all in the exe.
- Public Spotify playlists only; no Spotify login. YouTube Music caps a playlist at 5,000 tracks.
- The YouTube Music cookie expires. The sheet checks the one it has and asks for a fresh export, naming the file it used.
- The exe is not code-signed, so the first launch trips SmartScreen: choose More info, then Run anyway.

## Development

```bat
cargo test --release --manifest-path native/Cargo.toml
scripts\native-build.ps1
```

The Rust tests are the gate: store and vault, the Spotify reader, the YouTube Music client, the matcher and its decision contract, the transfer engine, and the UI state machine, all offline. A live parity test compares the app's matching against a recorded baseline and is opt-in, because it reaches the network. CI runs the same tests in `.github/workflows/native.yml` and does not try to open a window, because a hosted runner has no desktop.

The Python and WebView implementation the app replaced is still in the tree as `backend.py`, `index.html` and `tests\`, with its own gate in `scripts\acceptance.cmd`. It is kept for reference and for the protocol record in [docs/PROTOCOL.md](docs/PROTOCOL.md); it is not what ships.

```text
native/         the app: Rust, egui, one exe
native/src/     store and vault, spotify, youtube, matching, engine, ui
scripts/        build lane and the legacy gate
docs/           protocol, UI and UX rules
assets/         images
```

## Status

**Unverified** - as-is, use at your own risk. A transfer needs a valid YouTube Music cookie; the write path is covered by tests against recorded replies, and no live transfer has been run against this build.

## Links

- [Issues](https://github.com/nathwn12/spotify-playlist-to-youtube/issues)
- [Releases](https://github.com/nathwn12/spotify-playlist-to-youtube/releases)
- [Protocol](docs/PROTOCOL.md)
- [UI and UX rules](docs/UI-DESIGN.md)
- [Change invariants](AGENTS.md)
- [MIT](LICENSE)

<p align="center"><sub>Built by nathwn12</sub></p>
