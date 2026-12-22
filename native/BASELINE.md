# Measured baseline (2026-12-01, this machine)

## Python app (v0.5.2, current main)

| Thing | Value | How |
| --- | --- | --- |
| exe size | 13.38 MB | `(Get-Item sp2yt.exe).Length` |
| start -> /health ok | 1.23 s | process start to first HTTP 200 |
| window | after health + WebView2 boot | not separately measured |
| Spotify read, 50 tracks | 1.46 s | `fetch_spotify_tracks` on 37i9dQZF1DXcBWIGoYBM5M |
| match, 25 rows sequential | 19.5 s, 25/25 matched | `yt_match` per row, no cookie needed |

## Native app (this rewrite)

| Thing | Value | How |
| --- | --- | --- |
| exe size | 4.74 MB | release, lto=fat, opt-level=z, strip, icon + version resource |
| cold build | 78 s | empty target dir, includes rc.exe resource step |
| incremental build | 17 s | one file touched |
| start -> visible window | 96 ms | Win32 IsWindowVisible poll, 10 ms steps |
| first frame (in-app timer) | 172 ms | release smoke run |
| Spotify read, 25 rows | 0.95 s | live, keyless |
| search + match, 25 rows | 1.41 s, 25/25, same ids as Python | live, keyless, engine path |
| 5,000-row plan | 184 ms | engine test, fake transport |

## Rune app (2026-12-22, this machine)

| Thing | Value | How |
| --- | --- | --- |
| exe size (rune defaults) | 18.96 MB (19,885,568 B) | release, lto=fat, opt-level=z, strip |
| exe size (feature diet) | 17.82 MB (18,685,952 B) | same, rune default-features off |
| first frame (in-app timer) | 20-49 ms | `--smoke`, isolated profile, n=6 across both builds |
| bench local_rank, 2,000 tracks | 0.216-0.224 s before, 0.062-0.066 s after | `core_speed_070`/`bench_070_parity` fake-transport fixture, debug test profile, identical fixture+input digests, 2000/2000 ordered ids both sides |

The 2026-12-01 native numbers above predate the Rune conversion (2026-12-17) and are kept as history.

## Acceptance for the port

- match rate 25/25 on the recorded 25 rows with identical videoIds — met
- search phase at least 4x faster than 19.5 s — met (13.8x)
- 5,000-row plan O(n) with the UI streaming — met (184 ms)
