# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

## [0.7.4] - 2026-12-22

### Fixed

- A bad cookie shape was classified as a user/link error, so the connect sheet appended "Fix the link and try again." to a cookie message. Cookie shape failures in the store now carry the auth kind, so the sheet shows only the newer-cookie-export guidance; link errors keep the link guidance. The footer counter in the queued/preview state counted playlists while labelling them rows ("0 of 1 rows" beside a 50-track preview); it now counts preview rows loaded (falling back to each playlist's declared track total), matching the track counts beside it. Buttons are keyboard-focusable and draw a focus ring in the fallback accent token. The Resume target and the footer reason row are now 36px tall (queue cards 64px with a 68px virtual-row stride, footer 90px when the reason row shows), up from about 28px. The preview, manifest and queue virtual lists wrapped their rows in a row-direction container, so each row after the first was laid out one pane-width to the right and only the first row was visible; the containers are now column-direction, so every row paints in its place.

## [0.7.3] - 2026-12-22

### Changed

- Native dependencies updated to the highest compatible versions already allowed by the released specs (48 locked packages moved by one `cargo update`, including tokio 1.54.1 to 1.55.0 and serde/serde_json patches; the rune git revision did not move). The rune dependency now opts out of default features and keeps only the runtime set the app uses (accessibility, text, media, codecs, svg and the platform runtime), dropping devtools, headless snapshot tooling, json, spellcheck, pdf-preview and web-video from the shipped binary: the release exe measured 19,885,568 bytes with defaults and 18,685,952 bytes with the diet on the same source, with the full offline suite green on both. The matching hot path dropped per-attempt allocations with identical results: `match_literal` no longer builds a `Vec<char>` per attempt, `tail_start` no longer allocates for "spedup"/"speedup", whitespace collapse no longer collects a vector, and `reject` builds its reason strings only on a rejection path. Two restatement comments were removed from `matching_score.rs`; the remaining shipping comments are why-comments and were kept.

### Fixed

- The Transfer primary, the connected chip, selected filter chips and Cancel rendered light ink on their accent/failure fills (1.66:1 and 2.67:1, below WCAG AA); they now use canvas-dark text on those fills (9.44:1 and 5.87:1 on the fallback accent and failure tokens). Plain Enter outside a text field now starts the transfer, matching the footer legend that already claimed "Enter commits"; Enter inside the link field still adds the link. A failed transfer run now classifies its message before choosing guidance, so a throttled run says it will retry and an auth run says to choose a newer cookie export, instead of every run reporting "No cause established". Skipped and refused rows now show a short failure label beside the outcome glyph instead of a bare "-". The link field and Add button are 36px tall, the field draws an accent border while focused, the not-ready primary uses the neutral raised fill without the accent border and names its reason in the footer row below, the unselected queue-card ring uses a raised `LINE` token meeting 3:1, and add/cookie errors render in the failure colour.

### Removed

- Three off-gate test files (`tests/test_repair.py`, `tests/test_scale_report.py`, `tests/test_playlist_paging.py`; 90 tests) were deleted after a twice-built 22-mutant kill matrix on `backend.py`/`watchdog.py` proved every stable kill they made is duplicated by the gated `tests/test_counts.py` and `tests/test_slices.py`, with no exclusive fixtures. The mutation score over that matrix is unchanged (18/22) and the acceptance gate is unchanged. No production code changed. The [0.5.1] entry below still names `tests/test_repair.py` as that release's test record; it is history, not current coverage.

## [0.7.2] - 2026-12-12

### Fixed

- The Python backend version drifted: `backend.py` `APP_VERSION` still read 0.5.2 while the native `Cargo.toml`, `native/app.rc` and the changelog head were at 0.7.1, so `GET /health` and the page version label reported a stale version. `APP_VERSION` is aligned with the release version (0.7.2 in this release, together with `native/Cargo.toml`, the `app.rc` version block and the `sp2yt` entry in `Cargo.lock`). The same change added a License section to the README and the empty `[Unreleased]` heading this section replaces. Remaining 0.5.2 strings are historical (the [0.5.2] section below and the dated `native/BASELINE.md` snapshot).

### Changed

- Code comments and docstrings were purged from the Rust app under `native/` and from `backend.py`: 169 Rust line comments across 35 files and 41 comments and 1 docstring in `backend.py` were removed, with no preserved directives found to keep (`app.py` and `watchdog.py` were unchanged). This is an internal cleanup with no intended behaviour change: string literals were verified byte-identical before and after, and the acceptance and native gates were green on that change. No live transfer was run for it.

## [0.7.1] - 2026-12-04

### Changed

- Matching now reads the candidates returned by the title-and-artist search in YouTube Music's rank order: candidates whose title, artist and version agree are eligible, duration from the same response can break a close tie instead of rejecting a candidate, and a known explicit badge can be preferred where the source does not say clean. A missing badge stays unknown, the matcher makes no extra request, and a wrong match is still possible; no live transfer verified this behavior.
- Skipped searches and writes needing a look are reported as separate counts. A forced Reset clears the visible rows but retains the record of an unproven write, so adding the same playlist again resumes that record instead of creating a second destination.

No performance figures are claimed for these changes.

## [0.7.0] - 2026-12-02

### Changed

- The real gains are ordered batched appends, create-before-search and eliminating duplicate work. The 1 s search wait applies once per local page of up to 25 queries, before the page rather than before each query; every cache-missing query still issues its own search HTTP POST, so concurrent misses in a page can burst and raise the actual request rate above the rate implied by that wait. No requests-per-second figure is claimed. The documented local 25-query / 10-worker envelope is not upstream rate authorization; backoff and limits are preserved.
- The destination playlist is created before song search starts, so its id and progress reach the window early instead of after the whole plan has been searched. The empty-create request omits `videoIds`, the evidenced empty-playlist form; provider behaviour for this internal route is unverified, and a rejected create or a reply with no id surfaces the existing write error with no second or blind create.
- Fixture bench for this release against baseline main@e6231ab (0.6.0); the final bench is re-run on the merged HEAD. Both cold and warm conditions were honest:true, with no flake retries. Parity was 2000/2000, identical and in source order on both sides. The reported drop from 2000 to 80 search requests and from 2043 to 124 total requests counts `search_batch` calls in the FakeYt test double: the baseline drove 2000 individual queries, while this release groups them into local batches of up to 25, so the mock records 80 batch invocations. These are local batch-call counters, not HTTP requests sent to YouTube Music; every cache-missing query still issues its own search POST, and no live provider request-count or speed improvement was proven. Add write calls are unchanged at 21 per side (50 inline on create, 100 per proved slice); create-first adds one verification read, 21 to 22. The zero-latency fixture does not demonstrate a wall-clock speedup: 100x remains a target, not a measured result, and no live authenticated transfer was run.
- The transfer UI's frame build at 5,000 retained rows fell from 856 µs to 127.6 µs, an 85% drop, with N=12 within host noise. Rendered output is byte-identical apart from the dynamic clock line, and no result, ordering or filter semantics changed.
- A batched add reply that carries a single global status is Unsure for every id in that batch, never Duplicate or Skipped; a lost create reply is an ambiguous terminal state and is never replayed as a second playlist. Both paths are tested.

### Fixed

- A short playlist read now stops the run with a retryable reason on the unsent rows instead of silently sending later slices; the resume floor rises only on a complete read.
- The cookie detection hint is restored, so a run that cannot connect says what to do about the cookie instead of failing without guidance.
- A cancelled or failed run no longer reports "finished 100%"; progress now shows only what the run actually reached.
- Transfer filters show the count behind each filter and an explicit empty state, so a filter that matches nothing says so instead of looking like a stalled run.
- Resume starts the playlist that was clicked, not another queued playlist.

### Known limits

- No live authenticated transfer was run against this build: no YouTube Music cookie was used. The create-first empty-playlist form rests on repository history and community documentation, not a live probe of this internal endpoint, and real-world append gains remain unmeasured without a live test.

## [0.6.0] - 2026-12-01

sp2yt is a native Windows app: one Rust executable with its own window, no WebView and no local server. This release replaces the Python and WebView implementation, which stays in the tree as the reference for the protocol.

### Added

- The app, in `native/`: an egui window, a tokio runtime, reqwest, rusqlite in WAL mode and a DPAPI vault for the cookie. Measured on the build machine: a cold window in under 200 ms and an exe around 5 MB.
- The transfer deck: the queue on the left, the active playlist's track manifest on the right, the primary action in the footer. The accent comes from the active playlist's cover art, with a saturation floor and a lightness clamp so a dull cover still yields a colour that reads as chosen.
- A public Spotify playlist reads in under a second for fifty tracks, and the YouTube Music match runs anonymously: the same videoIds the Python version chose, in 1.41 s where it took 19.5 s. A 5,000-track playlist plans in 184 ms.
- One matching decision contract — `Decision::Matched` or `Decision::Skipped` with a reason and a label — so a track that misses keeps the reason on its row instead of vanishing into an absent value.
- Work ahead: the next queued playlist's cover and count are fetched while the current one transfers, one item at a time and never YouTube Music.
- Smart paste: the add field takes a playlist URL, a `spotify:` URI or a pasted cookie export, and routes a cookie to the connect action instead of failing on it.
- Auto-connect: a cookie export found on the Desktop or in Downloads is adopted at launch and named in the reply, and an expired one is kept with the action that fixes it.
- Cancel and resume. A run stops at the next safe boundary, the card becomes resumable, and a run interrupted by closing the app returns as interrupted and re-attaches through the record of the playlist it already created: no second playlist and no double adds.

### Changed

- The exe is the product. `backend.py`, `index.html` and the page tests remain as the protocol record and keep their own gate, which no longer gates a release of the app.
- The window is compact by default (760 by 600, minimum 620 by 460) and remembers only a size the user actually dragged, clamped to the monitor's work area.

### Fixed

- The exe now carries its icon and version. `app.rc` began with `#include <windows.h>`, `rc.exe` runs without the SDK include paths, and `RC1015` skipped the whole resource while the build stayed green: no icon in the title bar, no product name in the file properties. The include is gone, the version block is `1 VERSIONINFO` (a string-named one compiles but leaves `FileVersionInfo` empty), a release build fails closed when `rc.exe` cannot run, and the build lane refuses an exe whose `FileVersion` disagrees with `native/Cargo.toml` or that has no icon.
- A window size observed at the end of a frame is no longer persisted. Only a drag that moves the client by more than four pixels is saved, so the app cannot reopen at a size nobody chose.
- The manifest is filled while the app is idle, not only during a transfer, and the first queued playlist is selected when nothing else is.

### Known limits

- No live transfer was run against this build: there is no YouTube Music cookie on the build machine. The write path is covered against recorded replies, and a real transfer's behaviour is unverified.
- Auto-connect and the engine's transport retry are unit-tested but cannot be exercised without a cookie export and a real retry event.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.5.2] - 2026-11-17

A run that stops on a verdict now says what YouTube Music said, a reset reports what it can establish, and the page names the version actually serving it. The local server rejects foreign browser origins and non-loopback host names, and the offline gate no longer writes into the live app's state folder.

### Added

- The page shows the version it is running, read once from `GET /health` and never copied into the markup: the label ships empty, paints `v0.5.2` from the reply, and reads `version unread` — with the failure in its title — when `/health` does not answer or answers without a version. `/health` already served `{ok, version}` from `APP_VERSION`, so the number on screen is the one the running server reports. Tests pin the empty markup, a 503, a reply with no version, and the text never being markup.
- Every request is checked against the request it claims to be: `Host` must name loopback, and a browser `Origin` must be this server's own scheme, host and port. A refusal is `403 not a local request`, with one audit line per method and reason so a page that keeps knocking cannot grow the log. That is what separates this app's page from any other page in the same browser: binding to `127.0.0.1` never did, and a name that resolves to loopback (DNS rebinding) reaches the server under its own Host while the browser still treats it as that site's origin.
- `tests/test_http_guard.py` runs the real handler on an ephemeral loopback port and pins both what the guard claims and what it does not: a non-loopback Host and a foreign Origin are refused, a request with no Origin is allowed, and nothing here separates this app from another process of the same Windows user.
- `tests/test_fatal_mask.py` and `tests/test_watchdog.py`: the verdict a stopped run reports, and the advice `watchdog.py` is allowed to print.

### Changed

- A reset reports its two steps separately. `clear_created` returns whether the record asked for is gone (a missing file counts as gone, a failed rewrite does not), and `/api/reset` answers 200 when the run and its record are both cleared, 409 when a transfer owns the run and nothing was cleared, and 500 when the run was cleared and the record could not be — the record left unchanged. The page no longer clears the screen before asking: it clears from the answer, re-attaches to the run on 409, and when no answer arrives it reads `/api/run` and claims only what that read holds. A record is never called gone from a run read, because a complete record is invisible to `/api/run`, and no retry or second transfer is offered while the evidence may be half-removed.
- A sheet and the command palette are modals, not backdrop images. The rest of the body is `inert` while one is open, Tab and Shift+Tab cycle inside the card, a Tab that arrives while focus sits behind the overlay is pulled back in, and closing returns focus to the control that opened it — or the card's own primary control when that opener is now hidden or gone. `inert` is derived from the `show` classes rather than toggled per call, so no close path can leave the page stuck inert.
- `GET /api/vault` answers flags, lengths, states, per-cookie metadata and the refresh list — no cookie value. It used to spread the vault dict into its body, which published both cookies in plaintext; nothing read a value from it, and the page uses `/api/cookies`, which never carried one.
- A fatal append verdict travels as a value instead of being inferred from a sentence. `FatalAppend` carries the status through the create and resume exception paths, along with the sender's own `{position: status}` outcomes; top-up carries its verdict in its result. `/api/run` serves `kind` and `hint` from `_write_verdict`, which reads the status alone.
- Rows are settled by what the server said about each copy: a copy that came back 400/401/403/404, a plain `FAILED` or a duplicate toast is filed `refused` or `duplicate` before anything still open is flattened into `unverified`, and `_reconcile` files a fatal status as `rejected` whatever the read reached. A row no longer says `unverified` beside a status that is a refusal.
- The fatal hints name the possibilities and stop guessing: an auth-class answer may be an expired session, a permission answer or a playlist no longer reachable from this account, and a 404 a deleted id or a stale one. They point at the run's own recovery record, and they no longer advise Reset or deleting `created.json` to clear the error.

### Fixed

- `watchdog.py` stops printing advice the log cannot support: "already retried at 4 workers" (no code path sets a worker count), "already retried once automatically" (a failed add is not re-sent) and "cookie expired/wrong site" (an expired session and a cookie without permission produce the same line). A 429, a timeout, a 401 and a 403 now each say what is unknowable and where to look, and none of them promises a retry — the record can refuse to resume.
- Removed code no path can reach: `yt_playlist_count`, the unused `inline_need`/`inline_ids` computations in `_create_new`, and the three guards for a read-back that never returns `None` (`_append_verify` returns the read it was given, so `entries is None` already gated the path and the second sentence was only a way to lose the reason the run stopped).
- The offline gate writes no more into the live app's folder. `acceptance.cmd` makes an exclusive scratch root (`mkdir` is the claim, so a directory this run did not create is never adopted and never deleted), points `APPDATA`, `LOCALAPPDATA`, `USERPROFILE`, `HOME`, `TEMP` and `TMP` into it, and runs every Python gate through `tests/state_guard.py`, which refuses to execute one when a backend state path — or backend's own fallback to the repository when `STATE` cannot be created — would write outside the root. `tests/acceptance.py` redirects the same variables and its temp dir before importing backend, and fails the run if any derived path escaped. A scratch root that survives is a red run, not a leftover.
- `.gitignore` covers `cookie_state.json`.

### Known limits

- The cause of a 401/403 is not established: an auth-class answer does not distinguish an expired session from a permission answer or an unreachable playlist. This change reports the answer; it does not fix the underlying rejection.
- No live transfer was run against this change. What is claimed above is what the offline gates prove: the request guard, the fatal verdict and the reset paths are covered without reaching Spotify or YouTube Music, and a real transfer's behaviour is unverified.
- The request guard cannot tell two processes of the same Windows user apart, and it allows a request that carries no `Origin` on purpose — a local program that speaks HTTP is outside what a header check can separate.

## [0.5.1] - 2026-11-17

Emergency fix: a copy YouTube Music accepted and no read taken after the send can name is reported as an unknown write and never sent again. The run stops writing instead of repeating the same copies.

### Fixed

- A copy the server accepted that a complete read taken after the send does not show is frozen as an unknown write, not treated as absent and re-sent. The playlist grew by that write, so its row may be on it under a videoId this app cannot name. The freeze is by id, so every other occurrence of that song leaves the repair batch with it. The first pass's accepted outcomes are handed to the repair (`_converge(sent=...)`), which stops a copy it already wrote from being written a second time.
- The repair pass measures progress on the run's own copies resolving, never on the playlist's row count. A pass whose accepted writes add rows the plan cannot name no longer counts as progress; one live run sent 400 copies it could not attribute. It stops at the first pass that resolves nothing and freezes what it sent.
- A slice is proved by multiplicity, not by plan slot: for every id the slice had accepted, the read must hold what the authorising read held plus what the slice sent. A copy that landed could be attributed to an earlier, refused occurrence of the same videoId and reported "accepted and is not on the playlist read", which stopped transfers that were fine.
- A slice's positions stay in the write-ahead until a read has settled them. Unknown replies are recorded at once; a position is cleared only when its verdict is final or its slice was proved, so a crash between an accepted add and its read-back leaves the next run a doubt (`inflight`) instead of a copy that looks unsent. Both `_note_outcomes` calls and the freeze write are checked: a doubt that cannot be saved stops the run.
- A verdict on the call itself (HTTP 400/401/403/404) ends the run where it was given. The create, resume and complete-record top-up paths return it (`fatal`), the repair pass is not entered, and `/api/run` serves it as `error` with `kind` and `hint` from the status alone (`_write_verdict`). `reason` stays a fixed sentence with no status in it, and the hint names an expired session and a permission answer as the two possibilities, because nothing here can tell them apart. A copy the run never sent is named "not sent" (`not_sent`) instead of counted as an entry a read proved absent.
- The done line says why a read holds entries this run cannot account for. When the run froze writes of its own it says "writes this run made that no read names" instead of "(outside adds?)". The number is still what the read holds and this run cannot attribute: this release does not claim those entries are duplicates, and it does not claim the transfer succeeded.
- A record that cannot name the plan it was sent is reported without spending the evidence: nothing is sent, the record is kept, and the message points at checking the playlist and adding what is missing by hand - never at Reset or deleting `created.json`. An unreadable record (`RecordUnreadable`) keeps the same rule, and `classify()` matches it before its generic create-reply branch.
- A create whose reply was lost, or carried no id, keeps the playlist it may have made. That playlist holds the copies the create carried, so the failure says to check the library, keep it if it is there and finish it by hand, and that no second playlist will be created; the next attach refuses with the same advice.
- An inline copy no read has proved is unknown, not unsent. The create's record carries every inline copy as unknown before the first read, and the first complete read narrows that set to the copies it does not account for; a read that stopped short clears none of them.
- A record from an older version is used only when a read proves it. `RECORD_VERSION` is stamped where a record is born (`_persist_incomplete`), and `save_created` stamps nothing, so no unrelated save promotes a record whose evidence is older. Without the version, one complete read must hold every copy the record's own plan asks for before it is used; `complete: true` is not that proof, so a legacy record with a missing copy is refused with its record and playlist untouched. `_latest_incomplete` serves `resumable: false` with that reason.

### Added

- Tests: `tests/test_repair.py` covers the flows above - an accepted copy no read names, a resume after one, a crash between an add and its proof, a freeze that cannot be persisted, a fatal answer in the create, resume and top-up paths, every occurrence of a frozen song leaving the repair, the legacy record rules, and the inline copies a read cannot account for. `tests/check_ui.mjs` pins the done lines: the read's entry count is reported as an observation, never as a total, and an auth refusal is repeated with its code and the reconnect that fixes it.

## [0.5.0] - 2026-11-17

Large playlists now transfer in 100-track slices, and the words the app uses for progress cost something. The changes below are behaviour changes, not wording changes.

### Changed

- The write goes out in slices of 100 source copies (`TRANSFER_SLICE`), and every slice is proved by a complete read-back before the next one is sent. A 2,500-track transfer is ~2,450 adds and ~25 read-backs, against one blind queue and two reads before.
- Progress is verified progress: `counts.added` only counts a copy a completed read proved present, and it grows slice by slice. `counts.pending` is a copy that was sent and is not proved either way, and `/api/run`'s `attempted` counts it - a run mid-slice used to report its seed count and nothing else until the end. A queued row is in neither.
- The write is 1:1 with the source, always: every add carries `DEDUPE_OPTION_SKIP`, so the same song on an album and on its single stays two entries. The 508-row reference run (480 distinct videoIds, 28 second copies) now reports `landed 508 of 508` instead of `duplicate 28`.

### Fixed

- A slice is no longer followed on a read that does not show it. The read floor rises by the copies the server accepted, and every accepted copy of the slice must be present in that read; a token-complete but stale snapshot now stops the run instead of authorising the next slice - and the repair pass starts from the same floor, so it can no longer re-send the whole plan against a stale page.
- Convergence counts copies, not ids. Plan `[A,B,A,C]` against a playlist holding `[A,B,C]` is one copy short: that copy is re-sent (in plan order) instead of the run persisting `complete: true` over a missing row.
- A repair that lands after a later copy is reported: `order_ok` is false and the done line says the playlist order differs from the source, because `edit_playlist` can only append.
- A copy the server refused (duplicate toast or plain refusal) is not re-sent by the same run; it ends as a named residual, and `complete` stays false.
- Mid-run `added` only moves on a read that reached the end of the playlist; a partial read no longer publishes verified progress.
- A repair is sent through the same sender as the first pass: at most 100 copies, each batch proved by its own read-back before the next goes out. It used to go out as one batch of every absent copy, with a single read after it.
- The convergence pass reports one status per copy, keyed by the copy's position in the plan, and its floor rises by the copies it actually sent. Two copies of one videoId used to collapse to one status and one promised entry, so a stale read one entry short could authorise a third copy for a plan that asks for two.
- An append whose reply is lost is `STATUS_UNSURE`, a class of its own, and is never re-sent automatically - not from inside `yt_add_one`, not by the repair pass, and not after a restart. No read proves such a copy stayed out (a token-complete reply can be a snapshot taken before the write), and every add carries the skip, so a resend is a duplicate source row. The copy is frozen for the run, reported `unverified` with a manual recovery, and the run ends `gaveup` naming it. Against a stale read the old path sent the same copy 14 times.
- A 429 takes the same path. The write endpoint is unofficial, so a rate-limit reply is not proof the request was refused unapplied; the copy is unknown, not retried, and named. The append backoff is gone with it - waiting does not make a read fresh - and the retry budget now governs reads only.
- An unknown write survives a restart. Each slice's positions are written ahead to the resume record before its first add (`inflight`, merged with any queue a lost save left behind), and replaced by its outcomes and the accepted floor (`unsure`, `expected_min`) after it. A resume freezes every position either list names - and every other copy of those songs, which a read cannot tell apart - and reads with the floor as its minimum, so a read that is short of what the run proved is incomplete rather than an authorisation to append a copy that may already be there. A slice cut short by a close leaves at most that slice's copies unknown, and they are named rather than re-sent.
- Persistence fails closed. `save_created` writes a temp file and `os.replace`s it, so a failed save cannot truncate the record it replaces and cannot pass for success; `_persist_fields` returns whether the bytes landed, the floor can only rise and the unknown set only grow, and a run whose write-ahead (or whose create record) cannot be saved sends nothing and says so. The complete-record top-up branch honours the same unknown set and floor, and marks the record incomplete before its first send.
- A repeat inside the inline create is unattributable until a read answers it, and never re-sent on a page that cannot. The create carried one videoId twice, so a stale page showing one copy could authorise the second - and land a third if the create had kept both. Unknowns are now durable by videoId (`unsure_ids`) and carry the multiplicity they were recorded against (`unsure_need`); a complete read that holds that many copies proves the repeat landed (duplicates are allowed), and only the doubt a read does not account for stays `unverified` with the manual recovery.
- An unknown outlives the plan it was recorded in. Adopting a fresh plan no longer drops an unknown id the new plan does not contain, so a later run that matches that song again still knows the copy is unproven and never resends it. A doubt with no recorded multiplicity is never cleared, and a record whose unknown positions have no plan to read them against is refused rather than guessed.
- The write-ahead persists the multiplicity of every copy it queues (`inflight_need`) in the same save as the positions. Without it, a slice that died before its outcomes were known left a doubt no later read could answer: the song stayed frozen even when a complete read showed every copy.
- A doubt is cleared only by a complete read that holds as many copies of the id as the doubt was recorded against. `_converge` re-examines its frozen copies on every complete read, so it can no longer return done while its own record says a copy is unknown; a doubt the read cannot answer ends the run unresolved, naming it. The resume, top-up and converge paths all write `complete:true` only when no unknown remains.
- `_append_verify` starts its floor at the authorising read's own entry count as well as the stored floor, so an older, lower floor cannot let a later short read pass as complete.
- The top-up persists the plan its positions index (ids, slots) and re-expresses the unknown copies in that plan's positions in one write (`_adopt_plan`) before the first send, so a top-up against a fresh match never queues positions that point into an older record's plan. Its read minimum is the last run's proven floor, not this run's distinct count: a plan the source has grown could never be held yet, so demanding it refused every newly added track. Its "nothing to send" branch writes `complete:true` only from a read that reached the end of the playlist and left nothing unknown: a partial or below-floor read proves nothing about the tail.
- A corrupt or unreadable `created.json` fails closed: `load_created` raises `RecordUnreadable` (a missing file is still a first run), so a run cannot treat an unreadable record as empty, create a second playlist over it, and overwrite it. `save_created` writes a temp file and replaces it, so a failed save cannot truncate the record either.
- A create whose reply is lost leaves the create's intent on disk (`create_pending`) before the request goes out, and the failure no longer advises a retry: it names the manual check (look for a playlist with this title, delete it if it is there, Reset, start again), and a later run refuses to create over a pending record.
- An unknown write freezes the whole song, not one row: two copies of one videoId are indistinguishable in a read, so no further copy of that id is sent by the run.
- `complete` no longer counts a refused duplicate or ignores the read: it is written only when the final read reached the end of the playlist and every intended copy was read back. A duplicate pair used to persist `complete: true` over a playlist one copy short.
- A refusal blocks its own copy, not its videoId: refusal and unknown sets are keyed by position in the plan, so a refused occurrence cannot deny a later occurrence that was never sent.
- The repair pass now takes the live-progress hooks: its phase, the copies it sends and the rows its own read proves reach `/api/run` while it works, instead of the page showing the first pass's last state.
- A failed run that matched nothing recounts its counters from its rows, so `source` is the number of tracks read and `skipped` the number that did not match, instead of four zeros.

### Removed

- The 1:1 setting: `one_to_one`, `/api/one-to-one`, `oneToOne` in `/api/run`, and the tray of text that carried it. Nothing decides whether an occurrence is kept any more; it is kept.
- The rank-1 fallback guess. A row that crosses scripts and has no identified candidate is skipped with its reason (`not identified` in the ledger), because rank 1 is the search engine's opinion and the app cannot tell you it is right. The `best_guess` path is gone from the matcher; a record written by an older version still replays its label.

### Added

- The Spotify read carries `album` per row when the player query supplies `albumOfTrack.name`. The album joins the search cache key (folded name plus edition signature, so `Night Drive` and `Night Drive (Deluxe Edition)` cannot share one lookup), an album-bearing query is tried last, and an edition word in the source album breaks a near-tie among candidates already within 0.05 of the leader. No hard edition gate: a row the album query cannot identify skips as before.
- A title is not a match on its own. A candidate whose title agrees and whose artist does not agree at all, on a reply that carried no duration, is refused by name (`title only`) and the next query variant is tried, instead of being accepted at a score of 0.70. An exact title from a reply with no artist and no duration reading was enough to put an unrelated curator upload in a playlist. Artist agreement alone, or a duration that is not plainly wrong, still matches.
- Skipped rows whose search never answered (timeout, closed connection, 429, 5xx) are searched once more - the row's own first query, the same evidence bar, at most `SECOND_SEARCH_MAX` (8) rows per run, one request each, stopping at the first row that still fails on the wire or is refused outright. A row resolved this way says `found on a second search`. A skip that answered about the song is never re-searched, and a row still unresolved keeps its skip.
- Tests: `tests/test_slices.py` (a 2,500-row transfer, live progress, a broken continuation), `tests/test_editions.py` (album carry-through, cache key, edition tie-break, compound `Slowed + Reverb` labels), and the counts/API contract in `tests/test_counts.py`.

### Known limits

- The Spotify read is still sequential: 100 tracks per request, ~0.2 s apart. Measured 1,101 tracks in 10.3–10.9 s; 2,500 tracks extrapolates to ~20–25 s before YouTube Music is touched. Not addressed here.
- One playlist read per 100 tracks is the cost of verified progress: ~25 full read-backs for 2,500 tracks, bounded by the 200-page read cap.
- A copy the server silently drops on a repeated videoId cannot be repaired by the convergence pass (the id is already present), so it is reported `unverified`/`missing` rather than re-sent blind.
- The second search does not widen the query. A row skipped because no candidate carried artist or duration evidence stays skipped: a different query shape might find it, but that is unproven without a real recording, so it is not shipped as a guess. Manual nearest-match selection is not offered either - a picker that cannot prove which copy is right is the same error with a person's name on it.
- A lost reply is not retried by any automatic path. The run freezes that copy, reports it `unverified` with a manual recovery, and ends `gaveup` naming it; a fresh run (or the user, in YouTube Music) is the recovery. The cost is real: a dropped reply, and now a 429 as well, leaves that copy for a person to resolve instead of possibly landing it twice, so a throttled playlist ends with its unproven copies named rather than retried.
- The write-ahead is per slice (up to 100 copies), not per copy: a close in the middle of a slice leaves that slice's copies unknown - named and never re-sent - which is conservative in the direction of no duplicates, at the cost of not re-sending copies the server never received.
- An unknown write freezes the whole song for the run, so a plan that repeats one videoId can end a copy short even where the server would have taken the other occurrence. A playlist read cannot attribute copies of one id, so the run names the shortfall instead of guessing.
- A record that cannot be written stops the transfer. That is deliberate, but it means an unwritable app-data folder now ends a run that would previously have carried on without a resume record.
- A corrupt `created.json` also stops every transfer until it is fixed or deleted: the app will not create a playlist over a record it cannot read, and the escape hatch is deleting the file (Reset the whole run).
- A create whose reply was lost cannot be resolved by the app at all: the playlist may exist with an id nobody saw. The run stops and asks the user to check their library; it never retries, because a retry is how a second playlist gets made.
- A repeat inside the first 50 tracks of a plan is `unverified` only when the read cannot account for it. A complete read that holds both copies clears it (duplicates are allowed, and a count proves multiplicity without attributing copies); a read that shows one copy while the doubt was recorded against two keeps it unknown, and that doubt is never cleared by a plan that has since shrunk to one copy.
- A top-up re-expresses its unknown copies in the plan it adopts, so a song the fresh match no longer contains has no position to carry its unknown. The id is kept (`unsure_ids`), so a later plan that matches the song again still refuses to resend it; it is not named per row in the run that dropped it.
- An unknown recorded by an older version without a multiplicity (`unsure_need`, `inflight_need`) is never cleared by a read, however many copies it shows: the evidence that could answer it was not kept. The copy stays `unverified` for a manual check.
- A resolved doubt needs a complete read that counts enough copies; a playlist that shrank outside the app, or a server that drops a repeated copy, leaves the doubt standing and the run ends naming it. Deleting and re-running is the recovery.

## [0.4.0] - 2026-11-13

This release is about the app telling the truth about what it did. Earlier versions were quick to say Done: a run that gave up halfway could still read as finished, a row whose copy nobody had checked looked the same as one that had landed, and the playlist read could stop at the first page of a long list and call the rest absent. So the claims now cost something. The playlist is read to its end, the counters are counted from the rows instead of accumulated, and Done means a completed read-back proves the playlist holds what the app says it holds.

That shows up in the deck as seven counts that never disagree with each other — source, unique, added, skipped, duplicate, unverified, refused — with a 1:1 control for whether a song listed twice should land twice, and a Copy button for the list of tracks that did not make it. Unverified is its own word, because "sent but never proven" is neither a success nor a refusal.

A run that meets a throttle or a dead read now stands by with a clock and a reason, realigns against the playlist once it can see the whole of it, and gives up bounded and out loud rather than quietly reshaping the playlist. Restarting in the middle of one resumes the playlist it was already building from the plan it wrote down, and a plan it cannot vouch for is reported as interrupted instead of guessed at.

### Known limits

- Mid-run resume across an app restart is best-effort: the plan is persisted when the playlist is created, never re-derived, so a record that cannot name its own plan is reported as interrupted and the transfer has to be started fresh.
- A settings file that cannot be written surfaces as an error rather than a silent success — a setting is only in force once the bytes are on disk.
- The playlist read is capped at 200 pages and reports `incomplete` above that instead of claiming the tail is absent.
- The WebView render is not covered by the automated tests: the page script is parsed and its logic is checked, but no test proves the window draws.

## [0.3.1] - 2026-11-11

### Fixed

- The cover tile can no longer show a broken-image glyph after a failed cover load: the error handler repaints a transparent placeholder pixel and the gradient instead of removing `src`, which WebView2 keeps painting.
- The app page is served `no-store` (with `Pragma: no-cache`), so a rebuilt exe cannot render a cached older page.

## [0.3.0] - 2026-11-11

### Added

- Script-aware matching: a Japanese-script title and its romaji spelling — in either direction — now align, and a script-crossing row with no confident match is added as a labelled best guess (`best guess` in the ledger and the done line) instead of leaving a hole in the playlist.
- The new playlist inherits the source Spotify cover when YouTube Music accepts it. The upload is best-effort and silent: a failed cover is a skip that never affects the transfer, and a resume never touches an existing cover.

### Changed

- The acceptance gate replays 36 fixture rows and now runs the language tests and the cover tests as well.

## [0.2.1] - 2026-11-11

### Fixed

- The link row reads as one row: the playlist input, the cover tile and the Public/Unlisted/Private control now share a single height and top edge instead of three staggered ones.
- The PRIVACY label can no longer be stranded from its control when the row wraps in a narrow window (it could sit 61.5px away).
- The cover placeholder no longer breaks mid-phrase and leaves a single orphaned word on its second line.
- Key hints in the footer no longer clip by 2px.

## [0.2.0] - 2026-11-11

### Added

- One-step Connect card for the YouTube Music cookie: Choose file, Paste, Replace, Remove.
- Desktop and Downloads are scanned for a cookie export, including `music.youtube.com_cookies.txt`, and a file the user chooses stays chosen.
- A value-free cookie state API, so the page can say Connected, Saved, Expired or Try again without ever holding a cookie value.

### Changed

- The advanced drawer is gone. The watch folder and Copy rows live in `More options`.
- The start button gates on a usable cookie instead of letting the run fail at the first write.

### Fixed

- An expired or junk export no longer replaces a working cookie.
- A new cookie is checked before it is trusted.
- Remove stays removed until the user chooses a file.

## [0.1.0] - 2026-11-05

### Added

- Initial public release: keyless public Spotify playlist read, InnerTube `WEB_REMIX` matching, playlist create and append with a pasted YouTube Music cookie, a read-back ledger that reconciles every landed row, repeat-preserving writes, resume on re-run, a DPAPI-encrypted cookie vault, and a WebView2 desktop shell built as one portable `sp2yt.exe`.
- Offline acceptance gate replaying 30 recorded rows through the real matcher.
