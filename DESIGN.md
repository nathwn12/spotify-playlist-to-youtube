# sp2yt transfer deck — design notes

This file covers the legacy reference route only. The shipping app is the native Rust window under `native/` (see `README.md` "Development" and `docs/UI-DESIGN.md`); nothing below describes it.

`index.html` is a single-file app served by `backend.py`. It talks only to
the same-origin backend (`/health`, `/api/status`, `/api/run`, `/api/cookies`,
`/api/transfer`, `/api/settings`). There is no build step and no CDN.

## Gate ignores

```gate
ignore: R10 ckfile
ignore: R18 ytchip
ignore: S01
```

- **R10 `ckfile`** — `#ckfile` is a visually hidden (`sr`) file input. It is
  never the tap target: the labelled **Choose file** / **Replace** buttons
  (`#pickcookie`, `#replacecookie`, both 44px) call `ckInput.click()`. The
  input keeps an `aria-label` and stays keyboard-reachable through those
  buttons. Showing the raw input would duplicate the account-card control.
- **R18 `ytchip`** — `#ytchip` ships `hidden` with no `href` until a run
  creates or finds the playlist. Script then sets the real playlist URL and
  unhides it (`chip.href = S.url`); with no playlist it removes `href` again
  and stays hidden. It is never a visible dead link.
- **S01** — this page has no `?state=` protocol and no `data-states` markup.
  Filled / loading / empty / error are live API states: the ledger renders
  from `GET /api/run` rows (queued, matched, appending, landed, skipped,
  refused, missing), the zero-state shows before the first run, and failures
  surface per-row plus in the status pill and phase line. Probe states by
  driving the backend, not by URL.

## Left as warnings on purpose

- **A01** corner radii and **R19** font sizes: the page's radius and type
  scales are set by its own layout tests (`tests/check_ui.mjs`). Collapsing
  them to the gate's default ramps is a redesign, not a polish fix.
