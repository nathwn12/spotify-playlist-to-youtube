#!/usr/bin/env python3

import atexit
import contextlib
import json
import os
import re
import shutil
import sys
import tempfile
import unittest
import urllib.error
import warnings
from unittest import mock

warnings.filterwarnings("ignore", category=ResourceWarning)  # HTTPError holds a file object

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))


def _inside(path, root):
    path = os.path.normcase(os.path.abspath(path))
    root = os.path.normcase(os.path.abspath(root))
    return path == root or path.startswith(root + os.sep)


def _bootstrap():
    scratch = os.environ.get("SP2YT_SCRATCH", "")
    if "backend" in sys.modules:
        mod = sys.modules["backend"]
        if not scratch or not _inside(mod.STATE, scratch):
            raise SystemExit(
                f"refusing to run: backend was already imported and its STATE ({mod.STATE!r}) is not "
                f"inside SP2YT_SCRATCH ({scratch!r}). Run this file standalone or through "
                "tests/state_guard.py."
            )
        return mod, scratch, None
    owned = tempfile.mkdtemp(prefix="sp2yt-fatal-")
    atexit.register(shutil.rmtree, owned, ignore_errors=True)
    os.environ["APPDATA"] = owned
    os.environ["USERPROFILE"] = owned
    os.environ["HOME"] = owned
    import backend as mod

    if not _inside(mod.STATE, owned):
        raise SystemExit(
            f"refusing to run: backend resolved STATE to {mod.STATE!r}, outside the temp profile {owned!r}"
        )
    return mod, owned, owned


backend, ROOT, OWNED = _bootstrap()

PLID = "PLfatalMask0001"
COOKIE = "SID=test-only; SAPISID=test-only-value"
PAGE = 100


def vid(i):
    return f"F{i:010d}"


def tracks_for(n):
    return [
        {
            "uri": f"spotify:track:{i:022d}",
            "title": f"Track {i:03d}",
            "artist": f"Artist {i:03d}",
            "duration_ms": 180000 + i,
        }
        for i in range(1, n + 1)
    ]


def fake_fetch(tracks):
    def fetch(url, cookie=""):
        return {
            "playlist_id": "SPOTFATAL",
            "playlist_name": "Fatal Mask",
            "cover_url": "",
            "tracks": list(tracks),
            "declared_total": len(tracks),
        }

    return fetch


def fake_batch(chunk, workers=8):
    out = []
    for t in chunk:
        m = re.match(r"Track (\d+)$", str((t or {}).get("title", "")))
        out.append(
            {
                "ok": True,
                "query": (t or {}).get("title", ""),
                "videoId": vid(int(m.group(1))) if m else None,
            }
        )
    return out


class Resp:
    def __init__(self, body):
        self._body = json.dumps(body).encode("utf-8")

    def read(self, *a):
        return self._body[: a[0]] if a else self._body

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


def unauthorized(url):
    return urllib.error.HTTPError(url, 401, "Unauthorized", None, None)


class DeadAfterFirstAppend:
    def __init__(self, held=None, empty_reads=0):
        self.held = list(held or [])
        self.empty_reads = empty_reads
        self.sends = []
        self.creates = 0
        self.reads = 0
        self.dead = False

    def __call__(self, req, timeout=None):
        url = getattr(req, "full_url", "") or str(req)
        if "playlist/create" in url:
            self.creates += 1
            return Resp({"playlistId": PLID})
        if "edit_playlist" in url:
            v = json.loads(req.data.decode())["actions"][0]["addedVideoId"]
            self.sends.append(v)
            self.dead = True
            raise unauthorized(url)
        if "youtubei/v1/browse" in url:
            if self.empty_reads:
                self.empty_reads -= 1
                return Resp({"contents": {"musicPlaylistShelfRenderer": {"contents": []}}})
            if self.dead:
                raise unauthorized(url)
            self.reads += 1
            body = json.loads(req.data.decode()) if req.data else {}
            start = int(re.sub(r"\D", "", body.get("continuation") or "0") or 0)
            page = self.held[start : start + PAGE]
            shelf = {
                "contents": [
                    {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": v}}}
                    for v in page
                ]
            }
            if start + len(page) < len(self.held):
                shelf["continuations"] = [
                    {"nextContinuationData": {"continuation": f"page:{start + len(page):d}"}}
                ]
            return Resp({"contents": {"musicPlaylistShelfRenderer": shelf}})
        raise AssertionError("no fake for " + url)


class FatalMask(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="sp2yt-fatal-case-")
        self._saved = {k: getattr(backend, k) for k in ("_SEARCH_CACHE", "LOGF", "CREATEDF")}
        backend._SEARCH_CACHE = {}
        backend.LOGF = os.path.join(self.tmp, "server.log")
        backend.CREATEDF = os.path.join(self.tmp, "created.json")
        self._patches = [
            mock.patch.object(backend, "_pause", return_value=None),
            mock.patch("time.sleep", return_value=None),
        ]
        for p in self._patches:
            p.start()

    def tearDown(self):
        for p in self._patches:
            p.stop()
        for k, v in self._saved.items():
            setattr(backend, k, v)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def record(self, sid):
        try:
            with open(backend.CREATEDF, encoding="utf-8") as f:
                return json.load(f).get(sid) or {}
        except FileNotFoundError:
            return {}

    def transfer(self, upstream, tracks, batch=None):
        with contextlib.ExitStack() as stack:
            stack.enter_context(mock.patch("urllib.request.urlopen", upstream))
            stack.enter_context(
                mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(tracks))
            )
            stack.enter_context(mock.patch.object(backend, "yt_search_batch", batch or fake_batch))
            rid = backend.run_begin("", "")
            backend._transfer_thread(
                "https://open.spotify.com/playlist/PLfatal", COOKIE, "", "PRIVATE", rid
            )
        return backend.run_snapshot()

    def test_isolated_state_is_the_scratch_root(self):
        for name in ("STATE", "VAULTF", "COOKIEF", "WATCHF", "SETTINGF"):
            value = getattr(backend, name)
            assert _inside(value, ROOT), f"{name} is outside {ROOT!r}: {value!r}"
        assert _inside(backend.home_dir(), ROOT), (
            f"home_dir() reached outside the isolated profile: {backend.home_dir()!r}"
        )
        for d in backend.cookie_dirs():
            assert _inside(d, ROOT), f"cookie_dirs() reached outside the isolated home: {d!r}"

    def test_a_create_whose_read_back_dies_with_the_cookie_reports_the_401(self):
        tracks = tracks_for(51)
        pad = [f"P{i:010d}" for i in range(50)]
        upstream = DeadAfterFirstAppend(held=pad)
        snap = self.transfer(upstream, tracks, batch=fake_batch)

        assert "401" in str(snap.get("error", "")), snap
        assert snap.get("kind") == "auth", snap
        hint = str(snap.get("hint", ""))
        assert "may have expired" in hint
        assert "permission" in hint
        assert "Nothing here can tell those apart" in hint
        assert "start again" not in hint
        assert "if it repeats" not in hint
        assert upstream.sends == [vid(51)], upstream.sends
        rec = self.record("SPOTFATAL")
        assert not rec.get("complete"), rec
        assert sorted(rec.get("unsure_ids") or []) == sorted(vid(i) for i in range(1, 51)), (
            "the inline copies the failed read could not name were dropped from the record"
        )

    def test_the_rows_say_refused_unknown_and_nothing_else(self):
        tracks = tracks_for(51)
        upstream = DeadAfterFirstAppend(held=[f"P{i:010d}" for i in range(50)])
        snap = self.transfer(upstream, tracks, batch=fake_batch)

        rows = {r.get("videoId"): r for r in snap.get("rows") or []}
        refused_row = rows[vid(51)]
        assert refused_row.get("state") == "refused", refused_row
        assert "401" in refused_row.get("status", ""), refused_row
        assert not refused_row.get("unverified"), refused_row
        assert not refused_row.get("not_sent"), refused_row
        for i in range(1, 51):
            row = rows[vid(i)]
            assert row.get("state") not in ("refused", "landed"), row
            assert row.get("unverified"), row
        counts = snap.get("counts") or {}
        assert counts.get("refused") == 1, counts
        assert counts.get("unverified") == 50, counts
        assert counts.get("added") == 0, counts
        assert counts.get("pending") == 0, counts
        assert snap.get("missing", 0) == 0, snap.get("missing")
        assert sum(
            int(counts.get(k) or 0)
            for k in ("added", "skipped", "duplicate", "unverified", "refused", "pending")
        ) == counts.get("source"), counts

    def test_only_the_source_row_whose_copy_was_refused_is_refused(self):
        tracks = [
            *tracks_for(50),
            {
                "uri": "spotify:track:unmatched",
                "title": "Unmatched source row",
                "artist": "Nobody",
                "duration_ms": 100000,
            },
            {
                "uri": "spotify:track:060a",
                "title": "Track 060",
                "artist": "Artist 060",
                "duration_ms": 180060,
            },
            {
                "uri": "spotify:track:060b",
                "title": "Track 060",  # the same song again
                "artist": "Artist 060",
                "duration_ms": 180060,
            },
        ]
        assert len(tracks) == 53
        upstream = DeadAfterFirstAppend(held=[f"P{i:010d}" for i in range(50)])
        snap = self.transfer(upstream, tracks, batch=fake_batch)

        assert upstream.sends == [vid(60)], upstream.sends
        assert snap.get("kind") == "auth", snap
        rows = snap.get("rows") or []
        refused = [r for r in rows if r.get("state") == "refused"]
        assert len(refused) == 1, [(r.get("i"), r.get("state"), r.get("videoId")) for r in rows]
        assert refused[0].get("i") == 52, refused[0]
        assert rows[51] == refused[0]
        assert refused[0].get("videoId") == vid(60), refused[0]
        assert "401" in refused[0].get("status", ""), refused[0]
        second = [r for r in rows if r.get("videoId") == vid(60) and r.get("i") != 52]
        assert len(second) == 1, second
        assert second[0].get("i") == 53, second[0]
        assert second[0].get("state") not in ("refused", "landed"), second[0]
        assert second[0].get("unverified"), second[0]
        assert rows[50].get("state") == "skipped", rows[50]
        for row in rows[:50]:
            assert row.get("state") not in ("refused", "landed"), row
        counts = snap.get("counts") or {}
        assert counts.get("refused") == 1, counts
        assert counts.get("skipped") == 1, counts
        assert counts.get("unverified") == 51, counts
        assert counts.get("added") == 0, counts
        assert sum(
            int(counts.get(k) or 0)
            for k in ("added", "skipped", "duplicate", "unverified", "refused", "pending")
        ) == counts.get("source"), counts

    def test_a_resume_whose_read_back_dies_with_the_cookie_reports_the_401(self):
        plan = [vid(1), vid(2), vid(3)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTFATAL": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://music.youtube.com/playlist?list=" + PLID,
                        "title": "Fatal Mask",
                        "expected": 3,
                        "expected_min": 0,
                        "complete": False,
                        "state": "incomplete",
                        "video_ids": plan,
                        "plan_slots": plan,
                        "plan_guesses": {},
                    }
                },
                f,
            )
        upstream = DeadAfterFirstAppend(held=[f"O{i:010d}" for i in range(3)])
        snap = self.transfer(upstream, tracks_for(3))

        assert "401" in str(snap.get("error", "")), snap
        assert snap.get("kind") == "auth", snap
        assert upstream.sends == [vid(1)], upstream.sends
        assert upstream.creates == 0, "the resume created a second playlist"
        rec = self.record("SPOTFATAL")
        assert rec.get("inflight") == [1, 2], (
            "the copies sent but not proved were cleared by the failed read"
        )
        assert not rec.get("complete"), rec

    def test_a_top_up_keeps_its_401_too(self):
        plan = [vid(1), vid(2)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTFATAL": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://music.youtube.com/playlist?list=" + PLID,
                        "title": "Fatal Mask",
                        "expected": 2,
                        "complete": True,
                        "state": "done",
                        "video_ids": plan,
                        "plan_slots": plan,
                        "plan_guesses": {},
                    }
                },
                f,
            )
        upstream = DeadAfterFirstAppend(held=[vid(1)])
        snap = self.transfer(upstream, tracks_for(3))  # the source gained a track

        assert upstream.creates == 0
        assert upstream.sends == [vid(2)], upstream.sends
        assert "401" in str(snap.get("error", "")), snap
        assert snap.get("kind") == "auth", snap
        assert snap.get("state") == "gaveup", snap

    def test_a_fatal_copy_is_refused_even_when_the_read_stopped_short(self):
        ledger = backend._reconcile(["a", "b"], ["a"], {1: "HTTPError 401"}, False)
        assert ledger[1]["outcome"] == "rejected", ledger[1]
        assert "401" in ledger[1]["status"]

    def test_raise_outcome_carries_the_status_and_nothing_else_changes(self):
        try:
            backend._raise_outcome("the playlist is at X", {0: "HTTPError 403"})
        except backend.FatalAppendError as _exc:
            got = _exc
        else:
            raise AssertionError("expected backend.FatalAppendError")
        assert got.status == "HTTPError 403"
        assert "403" in str(got)
        try:
            backend._raise_outcome("the playlist is at X", {0: "STATUS_UNSURE timeout"})
        except RuntimeError as _exc:
            plain = _exc
        else:
            raise AssertionError("expected RuntimeError")
        assert not isinstance(plain, backend.FatalAppendError)

    def test_the_advice_never_promises_a_record_or_asks_for_a_reset(self):
        for status in ("HTTPError 401", "HTTPError 403"):
            note = backend._write_verdict(status)
            hint = note["hint"]
            assert note["kind"] == "auth", note
            assert "If a safe recovery record exists" in hint
            assert "follow its own guidance" in hint
            assert "otherwise preserve the playlist" in hint
            assert "resume this run from its record" not in hint
            assert "start again" not in hint
        for status in ("HTTPError 404", "HTTPError 400"):
            hint = backend._write_verdict(status)["hint"]
            assert "Reset this run" not in hint, status
            assert "reset" not in hint.lower().replace("do not reset", ""), status
            assert "keep" in hint.lower(), status


if __name__ == "__main__":
    unittest.main(verbosity=2)
