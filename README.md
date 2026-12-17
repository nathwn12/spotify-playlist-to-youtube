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
  <img src="assets/app.png" width="460" alt="The sp2yt window: a queued Spotify playlist on the left, its track manifest in the middle, Connect YouTube Music settings on the right, Transfer in the footer" />
</p>

## What it does

sp2yt copies a public Spotify playlist into YouTube Music. It is one portable Windows executable written in Rust with a native window: no WebView, no local server, no console.

Spotify playlists are read anonymously, and so is the YouTube Music search used to match each track. The YouTube Music cookie is needed only to write: creating the playlist, adding tracks, reading the count back and setting the cover. It is held DPAPI-encrypted and never logged.

Every track gets a row with its outcome and reason, the landed count is read back from YouTube Music rather than assumed, and running the same playlist again resumes instead of adding everything twice. Cancel stops at the next safe boundary, and a run interrupted by closing the app comes back as interrupted, not done.

Matching searches YouTube Music by title and artist and picks an eligible candidate in YouTube's rank order. A wrong match is still possible, and no live transfer has verified this build.

## Install

Download the `sp2yt-<version>-windows-x64.exe` asset from the [latest release](https://github.com/nathwn12/spotify-playlist-to-youtube/releases/latest) and run it. No installer and no runtime to fetch.

To build it yourself, you need Rust stable (rust-version 1.85) with the MSVC toolchain and the Windows SDK's `rc.exe`: a release build fails without it, because the icon and version resource would be missing.

```bat
git clone https://github.com/nathwn12/spotify-playlist-to-youtube
cd spotify-playlist-to-youtube
cargo build --release --manifest-path native/Cargo.toml
```

The exe lands in `native\target\release\sp2yt.exe`. To run the tests, build, check the icon and version resource, probe startup and copy a hash-checked exe to your user profile's Desktop in one step, run `scripts\native-build.ps1` from PowerShell. Pass `-NoDesktop` to skip the copy; that step fails if the profile has no Desktop folder.

## Use

1. Paste a public Spotify link, or a `spotify:` URI, into the field and press Add (or Enter). The card shows the playlist with its cover and track count, and the right panel lists its tracks.
2. Connect YouTube Music once via the gear. The connect sheet adopts a valid export it finds on your Desktop or in Downloads when no working cookie is connected, takes a `.txt` file you choose, or takes cookie text from the clipboard. The export is validated locally before it is saved and the connection is checked after saving; a stale cookie is flagged with the action that fixes it.
3. Press Transfer. Rows move as each track is matched and added, and the footer counts done against queued.

### Cookie export

Writing to YouTube Music needs a cookie from a browser where you are signed in. sp2yt itself never signs in; it uses the cookie to verify the connection and for authenticated writes.

1. Sign in to YouTube Music in your browser.
2. Use a trusted browser cookie-export extension to export a Netscape `cookies.txt` from that signed-in `music.youtube.com` session, including the YouTube auth cookies (for example SAPISID). Treat the export like a password: keep it private, and never paste it into an issue, log or message.
3. Get the export into sp2yt. When no working cookie is saved it adopts the newest valid export from your Desktop or Downloads folders; Choose cookie file accepts `.txt` files; copied text is adopted from the clipboard, or offered with Use or Dismiss when a cookie is already saved. `.cookies` files are only picked up by the folder scan, and `music.youtube.com_cookies.txt` is just a conventional name.

Queue as many playlists as you like; they transfer one after another. The connect sheet also holds the advanced controls: privacy (Private, Unlisted or Public), row filters, the audit tail, and Reset.

## Requirements

- Windows 10 or 11, x64. Nothing else to install: the window, the styling and the HTTP client are all in the exe.
- Public Spotify playlists only; no Spotify login. YouTube Music caps a playlist at 5,000 tracks, so larger playlists are split into sequential playlists titled `<name> 1/N`.
- The YouTube Music cookie expires. The connect sheet checks the one it has and asks for a fresh export, naming the file it used.
- The exe is not code-signed, so the first launch trips SmartScreen: choose More info, then Run anyway.

## Development

```powershell
cargo test --release --manifest-path native/Cargo.toml
scripts\native-build.ps1
```

The Rust tests are the gate: store and vault, the Spotify reader, the YouTube Music client, the matcher and its decision contract, the transfer engine, and the UI state machine, all offline. A live parity test is opt-in because it reaches the network. CI runs the same tests in `.github/workflows/native.yml` and does not try to open a window, because a hosted runner has no desktop.

The Python and WebView app this replaced is still in the tree as `backend.py`, `index.html` and `tests\`, with its own gate in `scripts\acceptance.cmd`. It is kept for reference and for the protocol record in [docs/PROTOCOL.md](docs/PROTOCOL.md); it is not what ships.

## Status

**Unverified** — as-is, use at your own risk. A transfer needs a valid YouTube Music cookie; the write path is covered by tests against recorded replies, and no live transfer has been run against this build.

## License

MIT. See [LICENSE](LICENSE).

## Links

- [Changelog](CHANGELOG.md)
- [Issues](https://github.com/nathwn12/spotify-playlist-to-youtube/issues)
- [Releases](https://github.com/nathwn12/spotify-playlist-to-youtube/releases)
- [Protocol](docs/PROTOCOL.md)
- [UI and UX rules](docs/UI-DESIGN.md)
- [Agent notes](AGENTS.md)
- [MIT](LICENSE)

<p align="center"><sub>Built by nathwn12</sub></p>
