# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.4] - 2026-12-22

- Fixed cookie-shape errors showing link guidance, footer counter counting playlists instead of preview rows, unfocusable buttons, undersized Resume/footer targets, and virtual lists laying rows out sideways.

## [0.7.3] - 2026-12-22

- Updated native dependencies, trimmed the Rune feature set (smaller exe), sped up the matching hot path with identical results, fixed accent-fill text contrast and Enter-to-transfer, and deleted three redundant off-gate test files.

## [0.7.2] - 2026-12-12

- Aligned the Python backend version with the release version and purged code comments from the Rust app and `backend.py` with no behaviour change.

## [0.7.1] - 2026-12-04

- Matching now follows YouTube Music rank order with duration as a tie-breaker only; skipped searches are counted separately, and Reset keeps the record of an unproven write so a re-add resumes instead of duplicating.

## [0.7.0] - 2026-12-02

- Batched ordered appends with create-first playlist creation and no duplicate work; fixture parity 2000/2000 with far fewer search calls; short reads stop the run instead of sending later slices. No live transfer verified this build.

## [0.6.0] - 2026-12-01

- Replaced the Python/WebView app with a native Rust executable (own window, no server): transfer deck, DPAPI cookie vault, anonymous Spotify read and YouTube Music matching, icon/version resource in the exe, auto-connect from a cookie export, cancel and resume without double-adding.

## [0.5.2] - 2026-11-17

- Page shows the serving version from `/health`; local server rejects foreign origins and non-loopback hosts; reset answers by step; cookie values no longer leak through the vault API; offline gate no longer writes into live app state.

## [0.5.1] - 2026-11-17

- Emergency fix: a copy accepted by the server but not shown by a later read is frozen as an unknown write and never re-sent; slices are proved by multiplicity and verdicts travel as values, not inferred sentences.

## [0.5.0] - 2026-11-17

- Transfers write in 100-copy slices proved by read-back before the next slice; writes stay 1:1 with the source; unknown or throttled writes freeze instead of retrying; removed the 1:1 setting and the rank-1 fallback guess; album and edition signals join matching.

## [0.4.0] - 2026-11-13

- Honest progress: playlists are read to the end, counters are counted from rows, and Done requires a completed read-back; seven-count deck with a Copy button for missed tracks; bounded standby and resume across restarts.

## [0.3.1] - 2026-11-11

- Fixed broken-image cover tile handling and served the app page with `no-store` so a rebuilt exe cannot render a cached older page.

## [0.3.0] - 2026-11-11

- Script-aware matching across Japanese titles and romaji; new playlists inherit the source cover best-effort; acceptance gate replayed 36 fixture rows including language and cover tests.

## [0.2.1] - 2026-11-11

- Link row aligned to one height; privacy label kept with its control when wrapping; cover placeholder and footer key hints no longer clip.

## [0.2.0] - 2026-11-11

- One-step Connect card for the YouTube Music cookie with Desktop/Downloads scanning, a value-free cookie state API, and an expired or junk export never replacing a working cookie.

## [0.1.0] - 2026-11-05

- Initial public release: keyless public Spotify read, InnerTube matching, playlist create/append with a pasted cookie, read-back ledger, resume, DPAPI vault, one portable exe, and an offline acceptance gate.
