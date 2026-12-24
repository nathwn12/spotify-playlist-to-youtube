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

sp2yt copies a public Spotify playlist into YouTube Music. It is one portable Windows executable in Rust with a native window: no WebView, no local server, no console. Spotify playlists and the YouTube Music search used for matching are read anonymously. The YouTube Music cookie is needed only to write (create, add, read back, set the cover); it is held DPAPI-encrypted and never logged.

Every track gets a row with its outcome and reason, the landed count is read back from YouTube Music, and running the same playlist again resumes instead of duplicating. Matching follows YouTube's rank order, so a wrong match is still possible.

## Install

Download `sp2yt.exe` from the [latest release](https://github.com/nathwn12/spotify-playlist-to-youtube/releases/latest) and run it. No installer and no runtime to fetch. The exe is not code-signed, so the first launch trips SmartScreen: choose More info, then Run anyway.

To build it yourself you need Rust stable with the MSVC toolchain and the Windows SDK's `rc.exe`:

```bat
git clone https://github.com/nathwn12/spotify-playlist-to-youtube
cd spotify-playlist-to-youtube
cargo build --release --manifest-path native/Cargo.toml
```

The exe lands in `native\target\release\sp2yt.exe`. `scripts\native-build.ps1` runs the tests, builds, checks the icon and version resource, probes startup, and copies a hash-checked exe to your Desktop (pass `-NoDesktop` to skip the copy).

## Use it

1. Paste a public Spotify link or `spotify:` URI and press Add (or Enter). The card shows the playlist and cover; the right panel lists its tracks.
2. Connect YouTube Music once via the gear. sp2yt adopts a valid cookie export from Desktop or Downloads, a `.txt` file you choose, or cookie text from the clipboard. The export is validated before saving and checked after.
3. Press Transfer. Rows move as each track is matched and added; the footer counts done against queued.

Queue as many playlists as you like; they transfer one after another. Playlists over 5,000 tracks split into sequential playlists titled `<name> 1/N`. The connect sheet also holds privacy (Private, Unlisted or Public), row filters, the audit tail, and Reset.

### Cookie export

Writing needs a cookie from a browser signed in to YouTube Music; sp2yt never signs in itself.

1. Sign in to YouTube Music in your browser.
2. Export a Netscape `cookies.txt` from that `music.youtube.com` session with a trusted cookie-export extension, including the auth cookies (for example SAPISID). Treat the export like a password: never paste it into an issue, log or message.
3. Get it into sp2yt: the folder scan adopts the newest valid export from Desktop or Downloads, Choose cookie file accepts `.txt` files, and copied text is adopted from the clipboard.

The cookie expires. The connect sheet checks the saved one and asks for a fresh export when it goes stale.

## Requirements

- Windows 10 or 11, x64. Nothing else to install.
- Public Spotify playlists only; no Spotify login.

## Development

```powershell
cargo test --release --manifest-path native/Cargo.toml
scripts\native-build.ps1
```

The Rust tests are the gate (store and vault, Spotify reader, YouTube Music client, matcher, transfer engine, UI state machine, all offline); CI runs them in `.github/workflows/native.yml`. The write path is covered by tests against recorded replies, and no live transfer has been run against this build. The legacy Python/WebView app (`backend.py`, `index.html`, `tests\`) stays in the tree as the protocol record with its own gate in `scripts\acceptance.cmd`; it is not what ships. See [docs/PROTOCOL.md](docs/PROTOCOL.md).

## Status

**Unverified** — as-is, use at your own risk.

## Links

- [Issues](https://github.com/nathwn12/spotify-playlist-to-youtube/issues)
- [Releases](https://github.com/nathwn12/spotify-playlist-to-youtube/releases)
- [Protocol](docs/PROTOCOL.md)
- [MIT licence](LICENSE)
