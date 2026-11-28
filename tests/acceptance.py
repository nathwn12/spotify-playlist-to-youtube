#!/usr/bin/env python3
import atexit
import json
import os
import shutil
import sys
import tempfile
import urllib.request
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)
sys.path.insert(0, HERE)


def _isolate_state():
    root = tempfile.mkdtemp(prefix="sp2yt-acceptance-")
    dirs = {
        name: os.path.join(root, name)
        for name in ("appdata", "localappdata", "userprofile", "temp")
    }
    try:
        for p in dirs.values():
            os.makedirs(p, exist_ok=True)
    except OSError:
        shutil.rmtree(root, ignore_errors=True)
        raise
    os.environ["APPDATA"] = dirs["appdata"]
    os.environ["LOCALAPPDATA"] = dirs["localappdata"]
    os.environ["USERPROFILE"] = dirs["userprofile"]
    os.environ["HOME"] = dirs["userprofile"]
    os.environ["TEMP"] = os.environ["TMP"] = dirs["temp"]
    tempfile.tempdir = dirs["temp"]
    return root


STATE_ROOT = _isolate_state()


def _drop_scratch():
    shutil.rmtree(STATE_ROOT, ignore_errors=True)
    if os.path.exists(STATE_ROOT):
        sys.stdout.write(f"FAIL cleanup: acceptance scratch survived at {STATE_ROOT}" + "\n")
        return False
    return True


atexit.register(_drop_scratch)

import fixture_lib  # noqa: E402

import backend  # noqa: E402


def _state_escapes():
    root = os.path.normcase(os.path.abspath(STATE_ROOT)) + os.sep
    paths = {
        "STATE": backend.STATE,
        "LOGF": backend.LOGF,
        "CREATEDF": backend.CREATEDF,
        "SETTINGF": backend.SETTINGF,
        "COOKIEF": backend.COOKIEF,
        "VAULTF": backend.VAULTF,
        "WATCHF": backend.WATCHF,
        "home_dir": backend.home_dir(),
    }
    escaped = {
        k: v for k, v in paths.items() if not os.path.normcase(os.path.abspath(v)).startswith(root)
    }
    want = os.path.join(os.environ["APPDATA"], "sp2yt")
    if os.path.normcase(os.path.abspath(backend.STATE)) != os.path.normcase(want):
        escaped["STATE"] = f"{backend.STATE} (this run's state dir is {want})"
    elif not os.path.isdir(backend.STATE):
        escaped["STATE"] = f"{backend.STATE} (missing)"
    return escaped


class MissingResponse(BaseException):
    """BaseException on purpose: yt_match must not swallow a fixture gap."""


def done_counts(added=0, refused=0, skipped=0, unverified=0, duplicate=0, source=None, unique=None):
    total = added + refused + skipped + unverified + duplicate
    return {
        "source": total if source is None else source,
        "unique": total if unique is None else unique,
        "added": added,
        "skipped": skipped,
        "duplicate": duplicate,
        "unverified": unverified,
        "refused": refused,
    }


class FakeResponse:
    status = 200

    def __init__(self, payload):
        self._body = json.dumps(payload, ensure_ascii=False).encode("utf-8")

    def read(self):
        return self._body


def test_clear():
    import tempfile
    import threading
    from http.server import ThreadingHTTPServer

    tmp = tempfile.mkdtemp(prefix="sp2yt-clear-")
    real_created, real_setting = backend.CREATEDF, backend.SETTINGF
    backend.CREATEDF = os.path.join(tmp, "created.json")
    backend.SETTINGF = os.path.join(tmp, "settings.json")
    try:
        backend.run_begin("seedsp", "Seed Title")
        with backend._RUN_LOCK:
            backend.RUN["total"] = 2
            backend.RUN["declared"] = 2
            backend.RUN["landed"] = 1
            backend.RUN["skipped"] = 1
            backend.RUN["url"] = "https://music.youtube.com/playlist?list=PLSEED"
            backend.RUN["created"] = True
            backend.RUN["title"] = "Seed Title"
            backend.RUN["phase"] = "done"
            backend.RUN["rows"] = [
                {
                    "i": 1,
                    "title": "A",
                    "artist": "B",
                    "videoId": "dQw4w9WgXcQ",
                    "state": "landed",
                    "status": "",
                    "row_seq": 1,
                },
                {
                    "i": 2,
                    "title": "C",
                    "artist": "D",
                    "videoId": "",
                    "state": "skipped",
                    "status": "no match",
                    "row_seq": 2,
                },
            ]
        backend._persist_incomplete(
            "seedsp", "PLSEED", "https://music.youtube.com/playlist?list=PLSEED", "Seed Title", 2
        )
        backend.save_settings({"privacy": "UNLISTED"})
        assert os.path.exists(backend.CREATEDF), "seed created.json missing"
        assert backend._latest_incomplete() is not None, "seed interrupted record missing"

        srv = ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
        port = srv.server_address[1]
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            base = f"http://127.0.0.1:{port:d}"

            def get(p):
                return json.loads(urllib.request.urlopen(base + p, timeout=10).read())

            pre = get("/api/run?since=0")
            assert pre["ok"], "seeded run not served: not ok"
            assert len(pre["rows"]) == 2, "seeded run not served: rows"
            assert pre["created"] is True, "seeded run not served: created"
            req = urllib.request.Request(
                base + "/api/reset", data=b"{}", headers={"Content-Type": "application/json"}
            )
            cleared = json.loads(urllib.request.urlopen(req, timeout=10).read())
            assert cleared.get("ok"), f"reset not ok: {cleared!r}"
            post = get("/api/run?since=0")
            assert post["ok"], "run not ok after clear"
            assert post["run_id"] == "", "served run id survived clear"
            assert post["rows"] == [], "served rows survived clear"
            assert post["total"] == 0, "served total survived clear"
            assert post["declared"] == 0, "served declared count survived clear"
            assert post["created"] is False, "served created flag survived clear"
            assert not post["url"], "served link survived clear"
            assert "interrupted" not in post, "interrupted ghost survived clear"
            assert not os.path.exists(backend.CREATEDF), "created.json survived clear"
            fresh = get("/api/run?since=0")
            assert fresh["rows"] == [], "fresh start after clear has rows"
            assert fresh["run_id"] == "", "fresh start after clear has a run id"
            assert "interrupted" not in fresh, "fresh start after clear not empty"
            assert backend.load_settings().get("privacy") == "UNLISTED", "settings not kept"
        finally:
            srv.shutdown()
            srv.server_close()
        sys.stdout.write(
            "clear: served state empty after reset, fresh start serves nothing, settings kept"
            + "\n"
        )
        return None
    except AssertionError as e:
        return f"FAIL clear: {e}"
    except Exception as e:
        return f"FAIL clear: {type(e).__name__}: {e}"
    finally:
        backend.CREATEDF, backend.SETTINGF = real_created, real_setting
        backend.run_reset()


def test_cover_wiring():
    import tempfile
    import threading
    from http.server import ThreadingHTTPServer

    tmp = tempfile.mkdtemp(prefix="sp2yt-cover-")
    real_created, real_setting = backend.CREATEDF, backend.SETTINGF
    backend.CREATEDF = os.path.join(tmp, "created.json")
    backend.SETTINGF = os.path.join(tmp, "settings.json")
    try:
        backend.run_begin("seedcover", "Seed Cover")
        with backend._RUN_LOCK:
            backend.RUN["phase"] = "done"
            backend.RUN["cover_url"] = "https://i.scdn.co/image/seedcover"
            backend.RUN["title"] = "Seed Cover"
        srv = ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
        port = srv.server_address[1]
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            base = f"http://127.0.0.1:{port:d}"

            def get(p):
                return json.loads(urllib.request.urlopen(base + p, timeout=10).read())

            pre = get("/api/run?since=0")
            assert pre["ok"], "cover_url check: /api/run not ok"
            assert pre.get("cover_url") == "https://i.scdn.co/image/seedcover", (
                "cover_url missing from /api/run: {!r}".format(pre.get("cover_url"))
            )
            req = urllib.request.Request(
                base + "/api/reset", data=b"{}", headers={"Content-Type": "application/json"}
            )
            cleared = json.loads(urllib.request.urlopen(req, timeout=10).read())
            assert cleared.get("ok"), f"reset not ok: {cleared!r}"
            post = get("/api/run?since=0")
            assert post.get("cover_url", "") == "", "cover_url survived clear"
        finally:
            srv.shutdown()
            srv.server_close()
        page = Path(os.path.join(ROOT, "index.html")).read_text(encoding="utf-8")
        assert '<img id="pcover"' in page, "no <img id=pcover> in index.html"
        assert "setCover(r.cover_url" in page, "autoTitle drops cover_url"
        assert "d.cover_url!==undefined" in page, "mergeRun drops cover_url"
        assert 'id="srcx"' in page, "no inline URL-clear button"
        assert "clearLocal(true)" not in page, (
            "keepUrl(true) still present — Clear must empty the field"
        )
        assert "clearLocal(false)" not in page, (
            "keepUrl(false) still present — Clear must empty the field"
        )
        sys.stdout.write("cover: served over /api/run, cleared on reset, img+fallback wired" + "\n")
        return None
    except AssertionError as e:
        return f"FAIL cover: {e}"
    except Exception as e:
        return f"FAIL cover: {type(e).__name__}: {e}"
    finally:
        backend.CREATEDF, backend.SETTINGF = real_created, real_setting
        backend.run_reset()


def test_scoped_clear():
    import tempfile
    import threading
    from http.server import ThreadingHTTPServer

    tmp = tempfile.mkdtemp(prefix="sp2yt-scope-")
    real_created, real_setting = backend.CREATEDF, backend.SETTINGF
    backend.CREATEDF = os.path.join(tmp, "created.json")
    backend.SETTINGF = os.path.join(tmp, "settings.json")
    try:
        backend._persist_incomplete(
            "AAAA", "PLAAAA", "https://music.youtube.com/playlist?list=PLAAAA", "Playlist A", 10
        )
        backend._persist_incomplete(
            "BBBB", "PLBBBB", "https://music.youtube.com/playlist?list=PLBBBB", "Playlist B", 20
        )
        srv = ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
        port = srv.server_address[1]
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            base = f"http://127.0.0.1:{port:d}"

            def post_reset(payload):
                req = urllib.request.Request(
                    base + "/api/reset",
                    data=json.dumps(payload).encode(),
                    headers={"Content-Type": "application/json"},
                )
                return json.loads(urllib.request.urlopen(req, timeout=10).read())

            def get_run():
                return json.loads(
                    urllib.request.urlopen(base + "/api/run?since=0", timeout=10).read()
                )

            r = post_reset({"spotify_id": "BBBB"})
            assert r.get("ok"), f"scoped reset not ok: {r!r}"
            kept = backend.load_created()
            assert "AAAA" in kept, "unrelated playlist A lost on scoped clear"
            assert "BBBB" not in kept, "playlist B survived its own clear"
            assert get_run().get("interrupted", {}).get("spotify_id") == "AAAA", (
                "interrupted restore should name the surviving playlist"
            )
            r = post_reset({})
            assert r.get("ok"), f"unscoped reset not ok: {r!r}"
            assert backend.load_created() == {}, "unscoped reset kept keys"
            assert "interrupted" not in get_run(), "ghost survived unscoped clear"
        finally:
            srv.shutdown()
            srv.server_close()
        sys.stdout.write(
            "scope: box playlist cleared, unrelated playlist kept, empty payload clears all" + "\n"
        )
        return None
    except AssertionError as e:
        return f"FAIL scope: {e}"
    except Exception as e:
        return f"FAIL scope: {type(e).__name__}: {e}"
    finally:
        backend.CREATEDF, backend.SETTINGF = real_created, real_setting
        backend.run_reset()


def test_reconcile_present_but_refused():
    try:
        vids = [f"VID{i:08d}" for i in range(5)]
        entries = list(vids)  # read-back holds every requested copy
        attempts = {
            0: "STATUS_FAILED",
            1: "STATUS_FAILED",
            2: "STATUS_SUCCEEDED",
            3: "STATUS_SUCCEEDED",
            4: "STATUS_SUCCEEDED",
        }
        ledger = backend._reconcile(vids, entries, attempts)
        landed = sum(1 for e in ledger if e["outcome"] == "landed")
        refused = sum(1 for e in ledger if e["outcome"] == "rejected")
        if landed != len(entries) or refused:
            return f"FAIL reconcile-present: landed={landed:d} refused={refused:d}, want 5/0"
        s = backend._done_summary(
            done_counts(added=landed, refused=refused, source=5), len(entries)
        )
        if "landed 5 of 5" not in s or "verified against the playlist (holds 5)" not in s:
            return f"FAIL reconcile-present: done line {s!r}"
        sys.stdout.write(
            "reconcile-present: refused-but-present flips to landed, done line verified (holds 5)"
            + "\n"
        )
        return None
    except Exception as e:
        return f"FAIL reconcile-present: {type(e).__name__}: {e}"


def test_reconcile_absent_stays_refused():
    try:
        vids = [f"VID{i:08d}" for i in range(5)]
        entries = vids[:3]  # last two copies never made the read-back
        attempts = {3: "STATUS_FAILED", 4: "STATUS_SUCCEEDED"}
        ledger = backend._reconcile(vids, entries, attempts)
        by = {e["videoId"]: e["outcome"] for e in ledger}
        if by[vids[3]] != "rejected" or by[vids[4]] != "missing":
            return f"FAIL reconcile-absent: {by!r}"
        if vids[3] in entries:
            return "FAIL reconcile-absent: refused row present at read-back, must be proven absent"
        landed = sum(1 for e in ledger if e["outcome"] == "landed")
        if landed != len(entries):
            return f"FAIL reconcile-absent: landed={landed:d}, read-back holds {len(entries):d}"
        s = backend._done_summary(
            done_counts(added=landed, refused=1, unverified=1, source=5), len(entries)
        )
        if "holds 3" not in s or "verified against the playlist" not in s:
            return f"FAIL reconcile-absent: done line {s!r}"
        sys.stdout.write("reconcile-absent: absent stays refused/missing, done line holds 3" + "\n")
        return None
    except Exception as e:
        return f"FAIL reconcile-absent: {type(e).__name__}: {e}"


def test_uncertain_writes_are_never_resent():
    try:
        import time

        real = urllib.request.urlopen
        real_sleep = time.sleep
        real_wait = backend._standby_wait
        time.sleep = lambda _s: None
        backend._standby_wait = lambda _s: None  # the wait between passes is not this check

        class FakeResp:
            def __init__(self, obj):
                self._body = obj if isinstance(obj, bytes) else json.dumps(obj).encode()

            def read(self, *a):
                return self._body[: a[0]] if a else self._body

            def __enter__(self):
                return self

            def __exit__(self, *exc):
                return False

        held, sends = [], []
        mode = {"browse": "broken", "fail": "timeout"}
        vid = "VID00000001"

        def fake(req, timeout=None):
            url = getattr(req, "full_url", "")
            if "edit_playlist" in url:
                sends.append(mode["fail"])
                if mode["fail"] == "timeout":
                    raise urllib.error.URLError("timed out")  # may have been applied
                if mode["fail"] == "429" and sends.count("429") <= 2:
                    raise urllib.error.HTTPError(url, 429, "Too Many Requests", {}, None)
                for act in json.loads((req.data or b"{}").decode()).get("actions") or []:
                    v = act.get("addedVideoId")
                    if v and v not in held:
                        held.append(v)
                return FakeResp({"status": "STATUS_SUCCEEDED"})
            if mode["browse"] == "broken":
                raise urllib.error.URLError("browse timed out")
            rows = [
                {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": v}}}
                for v in held
            ]
            return FakeResp({"contents": {"musicPlaylistShelfRenderer": {"contents": rows}}})

        try:
            urllib.request.urlopen = fake
            st = backend.yt_add_one("PLX", vid, "SAPISID=x")
            if "SUCCEEDED" in (st or "").upper() or not backend.is_unsure_status(st):
                return f"FAIL retry: a timeout read as {st!r}"
            if len(sends) != 1:
                return f"FAIL retry: an unknown outcome was re-sent blind (sends={len(sends):d})"

            mode["browse"] = "ok"
            out = backend._converge("PLX", "SAPISID=x", [vid], unsure=[0])
            if len(sends) != 1:
                return (
                    f"FAIL retry: the repair pass re-sent an unknown write (sends={len(sends):d})"
                )
            if out.get("state") != "gaveup":
                return "FAIL retry: an unknown write ended {!r}".format(out.get("state"))
            if vid not in (out.get("residual") or []):
                return "FAIL retry: the unknown copy is not named ({!r})".format(
                    out.get("residual")
                )
            if held:
                return f"FAIL retry: an unknown write read as landed ({held!r})"

            held.clear()
            sends.clear()
            mode["fail"] = "429"
            out = backend._converge("PLX", "SAPISID=x", [vid])
            if len(sends) != 1:
                return f"FAIL retry: a 429 was re-sent (sends={len(sends):d})"
            if out.get("state") != "gaveup":
                return "FAIL retry: a 429 ended {!r}".format(out.get("state"))
            if held:
                return f"FAIL retry: a 429 write read as landed ({held!r})"
        finally:
            urllib.request.urlopen = real
            time.sleep = real_sleep
            backend._standby_wait = real_wait
        sys.stdout.write(
            "retry: a lost reply and a 429 are unknowns; neither is ever re-sent" + "\n"
        )
        return None
    except Exception as e:
        return f"FAIL retry: {type(e).__name__}: {e}"


def test_done_line_never_splits():
    try:
        bad = []
        for landed, n in [(48, 73), (73, 48), (0, 5), (5, 0)]:
            s = backend._done_summary(
                done_counts(added=landed, source=75 if landed == 48 else 5), n
            )
            if f"holds {n}" not in s:
                bad.append(f"no holds in {s!r}")
            if landed != n and "verified against the playlist" in s:
                bad.append(f"false verified in {s!r}")
            if landed != n and (
                "short" not in s and "not attributed" not in s and "do not reconcile" not in s
            ):
                bad.append(f"unexplained split in {s!r}")
        if bad:
            return "FAIL done-line: {}".format("; ".join(bad))
        sys.stdout.write("done-line: every landed/holds split names itself" + "\n")
        return None
    except Exception as e:
        return f"FAIL done-line: {type(e).__name__}: {e}"


def test_guess_summary():
    s = backend._done_summary(done_counts(added=3), 3, guessed=1)
    if "best guess 1" not in s:
        return "FAIL guess summary: missing best guess count"
    if "best guess" in backend._done_summary(done_counts(added=3), 3):
        return "FAIL guess summary: silent guesses still counted"
    return None


def test_running_motion():
    try:
        page = Path(os.path.join(ROOT, "index.html")).read_text(encoding="utf-8")
        need = [
            ("pill dot element", '<span class="pdot"'),
            ("pill text element", 'class="ptxt"'),
            ("pill pulse keyframes", "@keyframes pulse"),
            ("pill run selector", "#statepill.run .pdot"),
            ("pill count from landedNow", "landedNow()"),
            ("pill label helper", "pillLabel"),
            ("indeterminate sweep keyframes", "@keyframes slidesweep"),
            ("indeterminate pseudo-element", ".rule.live::after"),
            ("determinate cap", "Math.min(100,100*a/"),
            ("unknown total guards sweep", "!known"),
            ("in-flight row class", "inflight"),
            ("in-flight only appending", 'r.state==="appending"'),
            ("in-flight pulse keyframes", "@keyframes rowpulse"),
            ("single 1s tick", "setInterval(()=>{paintFacts();},1000)"),
            ("tick guard", "if(S.tick)return"),
            ("tick cleared", "clearInterval(S.tick)"),
            ("tick stops off-live", "if(live)tickStart();else tickStop()"),
            ("reduced-motion block", "prefers-reduced-motion: reduce"),
        ]
        for label, s in need:
            if s not in page:
                return f"FAIL motion: missing {label} ({s!r})"
        seg = page.split("prefers-reduced-motion", 1)[1][:1500]
        for sel in ("rule.live", "pdot", "inflight"):
            if sel not in seg or "animation:none" not in seg:
                return f"FAIL motion: reduced-motion does not silence {sel}"
        if "pill.textContent=human(p)" in page:
            return "FAIL motion: pill still overwrites the dot (textContent wipe)"
        if "@keyframes sweep" in page:
            return "FAIL motion: dead --fill sweep still present"
        sys.stdout.write(
            "motion: pill dot+count, rule sweep-then-fill capped, appending row pulses, 1s tick, reduced-motion static"
            + "\n"
        )
        return None
    except Exception as e:
        return f"FAIL motion: {type(e).__name__}: {e}"


def main():
    escaped = _state_escapes()
    if escaped:
        sys.stdout.write(f"FAIL isolation: state path outside the scratch root: {escaped!r}" + "\n")
        return 1
    try:
        data = fixture_lib.load()
    except Exception as e:
        sys.stdout.write(
            f"FAIL fixtures: cannot read {fixture_lib.FIXTURE} ({type(e).__name__}: {e})" + "\n"
        )
        sys.stdout.write("0/0 fixtures" + "\n")
        return 1

    rows = data.get("rows") or []
    responses = data.get("responses") or {}
    if not rows:
        sys.stdout.write("FAIL fixtures: no rows recorded" + "\n")
        sys.stdout.write("0/0 fixtures" + "\n")
        return 1

    served = {"map": responses}

    def fake_urlopen(req, timeout=None):
        try:
            query = json.loads((req.data or b"{}").decode("utf-8", "ignore")).get("query", "")
        except Exception:
            query = ""
        recorded = served["map"]
        if query not in recorded:
            raise MissingResponse(f"no recorded response for search: {query!r}")
        return FakeResponse(fixture_lib.envelope(recorded[query]))

    real_urlopen = urllib.request.urlopen
    urllib.request.urlopen = fake_urlopen
    failures, failed_ids, replayed = [], set(), {}
    try:
        for row in rows:
            rid = row.get("id", "?")
            src = row.get("source") or {}
            title = src.get("title", "")
            artist = src.get("artist", "")
            ms = int(src.get("duration_ms") or 0)
            expect = row.get("expect") or {}
            want_sig = expect.get("signature", "")

            row_responses = dict(responses)
            row_responses.update(row.get("responses") or {})
            served["map"] = row_responses

            missing = [q for q in row.get("queries") or [] if q not in row_responses]
            if missing:
                failures.append(f"FAIL {rid}: fixture gap, no response recorded for {missing[0]!r}")
                failed_ids.add(rid)
                continue
            try:
                backend._SEARCH_CACHE.clear()
                result = backend.yt_match(title, artist, ms)
            except MissingResponse as e:
                failures.append(f"FAIL {rid}: {e}")
                failed_ids.add(rid)
                continue
            except Exception as e:
                failures.append(f"FAIL {rid}: matcher raised {type(e).__name__}: {e}")
                failed_ids.add(rid)
                continue

            result = result or {}
            got_sig = backend._sig_label(backend._version_sig(title))
            if got_sig != want_sig:
                failures.append(
                    f"FAIL {rid}: source signature is {got_sig}, fixture recorded {want_sig}"
                )
                failed_ids.add(rid)
                continue

            vid = result.get("videoId") or ""
            replayed[rid] = result
            if expect.get("videoId"):
                if not vid:
                    failures.append(
                        f"FAIL {rid}: expected videoId {expect['videoId']}, skipped: "
                        f"{str(result.get('skipped', ''))[:160]}"
                    )
                    failed_ids.add(rid)
                    continue
                chosen_sig = backend._sig_label(backend._version_sig(result.get("title", "")))
                if chosen_sig != want_sig:
                    failures.append(
                        f"FAIL {rid}: chosen version {chosen_sig}, want {want_sig} "
                        f"('{result.get('title', '')}')"
                    )
                    failed_ids.add(rid)
                    continue
                if vid != expect["videoId"]:
                    failures.append(
                        f"FAIL {rid}: expected {expect['videoId']}, got {vid} "
                        f"('{result.get('title', '')}')"
                    )
                    failed_ids.add(rid)
                    continue
                if bool(result.get("best_guess")) != bool(expect.get("guess")):
                    failures.append(
                        f"FAIL {rid}: best_guess={bool(result.get('best_guess'))}, "
                        f"fixture recorded guess={bool(expect.get('guess'))}"
                    )
                    failed_ids.add(rid)
                    continue
                if expect.get("guess") and not result.get("why"):
                    failures.append(f"FAIL {rid}: guess landed without a reason")
                    failed_ids.add(rid)
                    continue
                seen = []
                for q in row.get("queries") or []:
                    env = fixture_lib.envelope(row_responses[q])
                    seen += [c.get("videoId") for c in backend._candidates_from_search_json(env)]
                if expect["videoId"] not in seen:
                    failures.append(
                        f"FAIL {rid}: recorded responses do not contain {expect['videoId']}"
                    )
                    failed_ids.add(rid)
                    continue
            elif expect.get("skip"):
                if vid:
                    failures.append(
                        f"FAIL {rid}: expected skip ({expect['skip']}), got {vid} "
                        f"('{result.get('title', '')}')"
                    )
                    failed_ids.add(rid)
                    continue
                got_class = fixture_lib.skip_class(result.get("skipped", ""))
                if got_class != expect["skip"]:
                    failures.append(
                        f"FAIL {rid}: skip class {got_class}, want {expect['skip']} "
                        f"({str(result.get('skipped', ''))[:140]})"
                    )
                    failed_ids.add(rid)
                    continue
            else:
                failures.append(f"FAIL {rid}: fixture has neither videoId nor skip")
                failed_ids.add(rid)
                continue

        group = [
            r
            for r in rows
            if (r.get("source") or {}).get("title", "").startswith("MONTAGEM RETINAL PLATINA - ")
        ]
        if len(group) != 4:
            failures.append(
                f"FAIL versions: expected 4 MONTAGEM RETINAL PLATINA rows, found {len(group)}"
            )
        else:
            ids = [(replayed.get(r["id"]) or {}).get("videoId") or "" for r in group]
            sigs = [backend._sig_label(backend._version_sig(r["source"]["title"])) for r in group]
            repeats = backend._repeat_count(ids, sigs)
            if not all(ids):
                failures.append(f"FAIL versions: {sum(1 for v in ids if v)}/4 versions resolved")
            elif len(set(ids)) != 4:
                failures.append(
                    f"FAIL versions: 4 versions collapsed to {len(set(ids))} ids: {ids}"
                )
            elif repeats:
                failures.append(f"FAIL versions: {repeats} repeat(s): {ids}")
            else:
                sys.stdout.write("versions: 4/4 distinct, 0 repeats" + "\n")
    finally:
        urllib.request.urlopen = real_urlopen

    clear_err = test_clear()
    if clear_err:
        failures.append(clear_err)

    cover_err = test_cover_wiring()
    if cover_err:
        failures.append(cover_err)

    scope_err = test_scoped_clear()
    if scope_err:
        failures.append(scope_err)

    motion_err = test_running_motion()
    if motion_err:
        failures.append(motion_err)

    for fn in (
        test_reconcile_present_but_refused,
        test_reconcile_absent_stays_refused,
        test_uncertain_writes_are_never_resent,
        test_done_line_never_splits,
        test_guess_summary,
    ):
        try:
            err = fn()
        except Exception as e:
            err = f"FAIL {fn.__name__}: {type(e).__name__}: {e}"
        if err:
            failures.append(err)

    for line in failures:
        sys.stdout.write(str(line) + "\n")
    sys.stdout.write(f"{len(rows) - len(failed_ids)}/{len(rows)} fixtures" + "\n")
    return 1 if failures else 0


if __name__ == "__main__":
    code = main()
    if not _drop_scratch():
        code = 1
    sys.exit(code)
