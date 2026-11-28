#!/usr/bin/env python3
import json
import os
import re
import shutil
import sys
import tempfile
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)
import backend  # noqa: E402

PLID = "PLcountsTest0001"
SPOTIFY_URL = "https://open.spotify.com/playlist/PLcountsTest0001"
COOKIE = "SID=test-only; HSID=test-only; SAPISID=test-only-value"
PAGE = 100  # InnerTube musicPlaylistShelfRenderer page size
SOURCE = 508  # the owner's real run: rows read from Spotify
REPEATS = 28  # of those, second copies of an id already in the plan
SKIP = "DEDUPE_OPTION_SKIP"
COUNTS_KEYS = (
    "source",
    "unique",
    "added",
    "skipped",
    "duplicate",
    "unverified",
    "refused",
    "pending",
)

DUP_REPLY = {
    "status": "STATUS_FAILED",
    "actions": [
        {
            "addToToastAction": {
                "item": {
                    "notificationTextRenderer": {
                        "successResponseRenderer": {
                            "text": {"runs": [{"text": "This song is already in the playlist"}]}
                        }
                    }
                }
            }
        }
    ],
}


def vid(i: int) -> str:
    return f"C{i:010d}"


def tracks(unique: int, repeats: int = 0):
    titles = [f"Track {i:03d}" for i in range(1, unique + 1)]
    titles += titles[:repeats]
    return [
        {
            "uri": f"spotify:track:{i:022d}",
            "title": t,
            "artist": f"Artist {i:03d}",
            "duration_ms": 180000 + i,
        }
        for i, t in enumerate(titles, 1)
    ]


def fake_fetch(rows, name="Counts Test"):
    def fetch(url, cookie=""):
        return {
            "playlist_id": "SPOTCOUNTS",
            "playlist_name": name,
            "cover_url": "",
            "tracks": list(rows),
            "declared_total": len(rows),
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
    def __init__(self, body=b""):
        self._body = body if isinstance(body, bytes) else json.dumps(body).encode("utf-8")

    def read(self, *a):
        return self._body[: a[0]] if a else self._body

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


class Upstream:
    def __init__(self, page=PAGE):
        self.page = page
        self.playlist = []
        self.actions = []  # every ACTION_ADD_VIDEO entry an edit call carried
        self.creates = 0
        self.refuse_vids = set()
        self.duplicate_despite_skip = False

    def __call__(self, req, timeout=None):
        url = getattr(req, "full_url", "") or str(req)
        try:
            body = json.loads((getattr(req, "data", b"") or b"{}").decode("utf-8"))
        except Exception:
            body = {}
        if "edit_playlist" in url:
            return self.edit(body)
        if "youtubei/v1/playlist/create" in url:
            return self.create(body)
        if "youtubei/v1/browse" in url:
            return self.browse(body)
        raise AssertionError("no fake for " + url)

    def create(self, body):
        self.creates += 1
        for v in dict.fromkeys(body.get("videoIds") or []):
            if v not in self.playlist:
                self.playlist.append(v)
        return Resp({"playlistId": PLID})

    def edit(self, body):
        act = (body.get("actions") or [{}])[0]
        self.actions.append(act)
        v = act.get("addedVideoId") or ""
        if v in self.refuse_vids:
            return Resp({"status": "STATUS_FAILED"})
        if v in self.playlist:
            if self.duplicate_despite_skip:
                return Resp(DUP_REPLY)
            if act.get("dedupeOption") != SKIP:
                return Resp({"status": "STATUS_FAILED"})
        self.playlist.append(v)
        return Resp({"status": "STATUS_SUCCEEDED"})

    def browse(self, body):
        held = list(self.playlist)
        token = body.get("continuation")
        start = int(re.sub(r"\D", "", token) or 0) if token else 0
        page = held[start : start + self.page]
        shelf = {
            "contents": [
                {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": v}}}
                for v in page
            ]
        }
        if start + len(page) < len(held):
            shelf["continuations"] = [
                {"nextContinuationData": {"continuation": f"page:{start + len(page):d}"}}
            ]
        return Resp({"contents": {"musicPlaylistShelfRenderer": shelf}})


class Counts(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="sp2yt-counts-")
        self._saved = {
            k: getattr(backend, k) for k in ("LOGF", "CREATEDF", "SETTINGF", "_SEARCH_CACHE")
        }
        backend.LOGF = os.path.join(self.tmp, "server.log")
        backend.CREATEDF = os.path.join(self.tmp, "created.json")
        backend.SETTINGF = os.path.join(self.tmp, "settings.json")
        backend._SEARCH_CACHE = {}
        self._sleep = mock.patch("time.sleep", return_value=None)
        self._sleep.start()
        self._wait = mock.patch.object(backend, "_standby_wait", return_value=None, create=True)
        self._wait.start()

    def tearDown(self):
        self._wait.stop()
        self._sleep.stop()
        for k, v in self._saved.items():
            setattr(backend, k, v)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def transfer(self, upstream, rows):
        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(rows)),
            mock.patch.object(backend, "yt_search_batch", fake_batch),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        return backend.run_snapshot()

    def test_a_508_row_run_with_28_repeats_reports_every_copy_landed(self):
        upstream = Upstream()
        snap = self.transfer(upstream, tracks(480, REPEATS))

        assert snap["phase"] == "done", snap.get("error")
        counts = snap["counts"]
        assert tuple(sorted(counts)) == tuple(sorted(COUNTS_KEYS)), counts
        assert counts == {
            "source": SOURCE,
            "unique": 480,
            "added": SOURCE,
            "skipped": 0,
            "duplicate": 0,
            "unverified": 0,
            "refused": 0,
            "pending": 0,
        }
        assert counts["source"] == len(tracks(480, REPEATS)), (
            "source must be the rows the Spotify read returned"
        )
        assert counts["unique"] == 480, "unique must be the distinct videoIds"
        assert (
            sum(
                counts[k]
                for k in ("added", "skipped", "duplicate", "unverified", "refused", "pending")
            )
            == counts["source"]
        )
        assert len(upstream.playlist) == SOURCE
        assert len(upstream.actions) == 458
        for act in upstream.actions:
            assert act.get("dedupeOption") == SKIP, act

    def test_a_repeated_video_id_lands_as_its_own_copy(self):
        upstream = Upstream()
        snap = self.transfer(upstream, tracks(60, 1))

        assert snap["phase"] == "done", snap.get("error")
        assert len(upstream.actions) == 11, "10 new ids + the repeated one"
        for act in upstream.actions:
            assert act.get("action") == "ACTION_ADD_VIDEO", act
            assert act.get("dedupeOption") == SKIP, act
        assert upstream.playlist.count(vid(1)) == 2, "the second copy did not land"
        counts = snap["counts"]
        assert counts["added"] == 61
        assert counts["duplicate"] == 0
        assert counts["unique"] == 60
        assert counts["source"] == 61
        assert snap["state"] == "done"

    def test_the_repair_pass_sends_with_the_same_skip(self):
        upstream = Upstream()
        upstream.playlist = [vid(i) for i in range(1, 6)]  # 6 intended, 5 held
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [vid(i) for i in range(1, 7)])
        assert out["state"] == "done", out
        assert [a.get("addedVideoId") for a in upstream.actions] == [vid(6)]
        assert upstream.actions[-1].get("dedupeOption") == SKIP
        assert len(upstream.playlist) == 6

    def test_a_row_whose_search_timed_out_is_searched_once_more_and_lands(self):
        rows = tracks(3)
        upstream = Upstream()
        searched = []

        def flaky_batch(chunk, workers=8):
            out = []
            for t in chunk:
                n = int(re.match(r"Track (\d+)$", str((t or {}).get("title", ""))).group(1))
                if n == 2:
                    out.append(
                        {
                            "ok": True,
                            "query": t.get("title", ""),
                            "videoId": None,
                            "skipped": "no match on any variant (URLError: timed out)",
                        }
                    )
                else:
                    out.append({"ok": True, "query": t.get("title", ""), "videoId": vid(n)})
            return out

        def second(q, title="", artist="", duration_ms=0, album="", tries=3):
            searched.append(q)
            return {
                "videoId": vid(2),
                "title": title,
                "artist": artist,
                "duration": "",
                "score": 0.9,
                "query": q,
            }

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(rows)),
            mock.patch.object(backend, "yt_search_batch", flaky_batch),
            mock.patch.object(backend, "yt_search", second),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        snap = backend.run_snapshot()

        assert snap["phase"] == "done", snap.get("error")
        assert searched == ["Track 002 Artist 002"], searched
        assert snap["rows"][1]["videoId"] == vid(2)
        assert snap["rows"][1]["status"] == "found on a second search"
        assert snap["counts"]["added"] == 3, snap["counts"]
        assert snap["counts"]["skipped"] == 0, snap["counts"]
        assert len(upstream.playlist) == 3

    def test_a_skip_that_answered_about_the_song_is_never_searched_again(self):
        rows = tracks(2)
        upstream = Upstream()
        searched = []

        def refusing_batch(chunk, workers=8):
            return [
                {
                    "ok": True,
                    "query": (t or {}).get("title", ""),
                    "videoId": vid(1) if i == 0 else None,
                    "skipped": ""
                    if i == 0
                    else "no match on any variant (RuntimeError: no confident match (best 0.55))",
                }
                for i, t in enumerate(chunk)
            ]

        def second(q, **kw):
            searched.append(q)
            return {"videoId": vid(2), "title": "", "artist": "", "duration": "", "score": 0.9}

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(rows)),
            mock.patch.object(backend, "yt_search_batch", refusing_batch),
            mock.patch.object(backend, "yt_search", second),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        snap = backend.run_snapshot()

        assert searched == [], "an answered skip was searched again"
        assert snap["counts"]["skipped"] == 1, snap["counts"]
        assert snap["counts"]["added"] == 1, snap["counts"]
        assert "no confident match" in snap["rows"][1]["status"]

    def test_a_second_search_that_still_fails_stops_the_pass(self):
        rows = tracks(4)
        upstream = Upstream()
        calls = []

        def dead_batch(chunk, workers=8):
            return [
                {
                    "ok": True,
                    "query": (t or {}).get("title", ""),
                    "videoId": None,
                    "skipped": "no match on any variant (URLError: timed out)",
                }
                for t in chunk
            ]

        def second(q, **kw):
            calls.append(q)
            raise RuntimeError("URLError: timed out")

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(rows)),
            mock.patch.object(backend, "yt_search_batch", dead_batch),
            mock.patch.object(backend, "yt_search", second),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        snap = backend.run_snapshot()

        assert len(calls) == 1, "the pass kept retrying a dead wire"
        assert snap["counts"]["skipped"] == 4, snap["counts"]
        assert snap["counts"]["added"] == 0, snap["counts"]

    def test_the_second_search_spends_one_request_per_row(self):
        import time as _time

        calls = []

        def dead(req, timeout=None):
            calls.append(getattr(req, "full_url", ""))
            raise urllib.error.URLError("timed out")

        st = {
            "title": "Track 001",
            "artist": "Artist 001",
            "duration_ms": 180001,
            "album": "",
            "skipped": "no match on any variant (URLError: timed out)",
        }
        backend._SEARCH_CACHE.clear()
        with (
            mock.patch("urllib.request.urlopen", dead),
            mock.patch.object(_time, "sleep", return_value=None),
        ):
            out, attempted, stop = backend._second_search_skipped([dict(st, i=0)])
        assert len(calls) == 1, f"one row cost {len(calls):d} requests"
        assert attempted == [0]
        assert out == {}
        assert stop, "a dead wire did not stop the pass"

        calls.clear()
        backend._SEARCH_CACHE.clear()
        with (
            mock.patch("urllib.request.urlopen", dead),
            mock.patch.object(_time, "sleep", return_value=None),
        ):
            try:
                backend.yt_search(
                    "Track 001 Artist 001",
                    title="Track 001",
                    artist="Artist 001",
                    duration_ms=180001,
                )
            except urllib.error.URLError:
                pass
            else:
                raise AssertionError("expected urllib.error.URLError")
        assert len(calls) == 3, "the matching pass lost its retries"

    def test_the_second_search_stops_at_its_hard_cap(self):
        rows = tracks(20)
        upstream = Upstream()
        calls = []

        def dead_batch(chunk, workers=8):
            return [
                {
                    "ok": True,
                    "query": (t or {}).get("title", ""),
                    "videoId": None,
                    "skipped": "no match on any variant (HTTPError: 503 Service Unavailable)",
                }
                for t in chunk
            ]

        def second(q, title="", artist="", duration_ms=0, album="", tries=3):
            calls.append(q)
            n = int(re.search(r"(\d+)$", title).group(1))
            return {
                "videoId": vid(n),
                "title": title,
                "artist": artist,
                "duration": "",
                "score": 0.9,
                "query": q,
            }

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(rows)),
            mock.patch.object(backend, "yt_search_batch", dead_batch),
            mock.patch.object(backend, "yt_search", second),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        snap = backend.run_snapshot()

        assert len(calls) == backend.SECOND_SEARCH_MAX, calls
        assert snap["counts"]["added"] == backend.SECOND_SEARCH_MAX, snap["counts"]
        assert snap["counts"]["skipped"] == 20 - backend.SECOND_SEARCH_MAX, snap["counts"]
        assert sum(snap["counts"][k] for k in ("added", "skipped")) == 20

    def test_a_server_that_still_refuses_a_copy_is_refused_not_duplicate(self):
        upstream = Upstream()
        upstream.refuse_vids = {vid(1)}
        snap = self.transfer(upstream, tracks(55, 1))

        assert snap["phase"] == "done", snap.get("error")
        counts = snap["counts"]
        assert counts["refused"] == 1, counts
        assert counts["duplicate"] == 0, counts
        assert counts["unverified"] == 0, counts
        assert counts["added"] == 55, counts
        assert [r["state"] for r in snap["rows"]].count("refused") == 1
        assert "1 refused" in snap["summary"]
        assert "1 duplicate" not in snap["summary"]

    def test_a_duplicate_toast_is_a_duplicate_even_with_the_skip(self):
        upstream = Upstream()
        upstream.duplicate_despite_skip = True
        snap = self.transfer(upstream, tracks(55, 1))

        assert snap["phase"] == "done", snap.get("error")
        counts = snap["counts"]
        assert counts["duplicate"] == 1, counts
        assert counts["refused"] == 0, counts
        assert counts["added"] == 55, counts
        assert [r["state"] for r in snap["rows"]].count("duplicate") == 1
        assert "1 duplicate" in snap["summary"]
        assert "1 refused" not in snap["summary"]

    def test_multiplicity_alone_never_makes_a_duplicate(self):
        ids = ["AAAAAAAAAAA", "AAAAAAAAAAA"]
        ledger = backend._reconcile(ids, ["AAAAAAAAAAA"], {1: ""}, True)
        assert ledger[1]["outcome"] == "missing", ledger[1]
        ledger = backend._reconcile(ids, ["AAAAAAAAAAA"], {1: "STATUS_FAILED"}, True)
        assert ledger[1]["outcome"] == "rejected", ledger[1]
        ledger = backend._reconcile(ids, ["AAAAAAAAAAA"], {1: backend.STATUS_DUPLICATE}, True)
        assert ledger[1]["outcome"] == "duplicate", ledger[1]

    def test_a_sent_copy_is_pending_and_pending_is_counted_as_attempted(self):
        backend.run_begin("", "")
        backend.run_set(total=5)
        with backend._RUN_LOCK:
            backend.RUN["rows"] = [
                {"i": 1, "title": "A", "videoId": "AAAAAAAAAAA", "state": "landed"},
                {"i": 2, "title": "B", "videoId": "BBBBBBBBBBB", "state": "pending"},
                {"i": 3, "title": "C", "videoId": "CCCCCCCCCCC", "state": "appending"},
                {"i": 4, "title": "D", "videoId": "DDDDDDDDDDD", "state": "matched"},
                {"i": 5, "title": "E", "videoId": "", "state": "skipped"},
            ]
            counts = backend._run_counts_locked()
        assert counts["added"] == 1, counts
        assert counts["pending"] == 2, counts
        assert counts["skipped"] == 1, counts
        assert backend._attempted_from(backend.run_snapshot()) == 4, (
            "pending and skipped are attempted; a matched row is not"
        )

    def test_the_done_line_is_one_line_in_the_shared_shape(self):
        upstream = Upstream()
        snap = self.transfer(upstream, tracks(480, REPEATS))

        line = snap["summary"]
        assert line.count("\n") == 0, line
        assert line.startswith(
            "landed 508 of 508 · 480 unique · 0 skipped · 0 duplicate · 0 unverified · 0 refused"
        ), line
        assert "landed " in line
        assert " of " in line
        assert "holds 508" in line

    def test_the_shape_holds_for_skips_and_a_topped_up_run(self):
        shape = (
            "landed 3 of 5 \u00b7 4 unique \u00b7 1 skipped \u00b7 0 duplicate "
            "\u00b7 0 unverified \u00b7 0 refused"
        )
        line = backend._done_summary(
            {
                "source": 5,
                "unique": 4,
                "added": 3,
                "skipped": 1,
                "duplicate": 0,
                "unverified": 0,
                "refused": 0,
            },
            3,
        )
        assert line.startswith(shape), line
        assert line.count("\n") == 0, line
        assert backend._done_summary(
            {
                "source": 5,
                "unique": 4,
                "added": 3,
                "skipped": 1,
                "duplicate": 0,
                "unverified": 0,
                "refused": 0,
            },
            3,
            topped_up=2,
            sent=4,
        ).startswith(shape)
        assert "topped up 2 of 4" in backend._done_summary(
            {
                "source": 5,
                "unique": 4,
                "added": 3,
                "skipped": 1,
                "duplicate": 0,
                "unverified": 0,
                "refused": 0,
            },
            3,
            topped_up=2,
            sent=4,
        )

    def _serve(self):
        srv = ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{srv.server_address[1]:d}"

        def get(p):
            return json.loads(urllib.request.urlopen(base + p, timeout=10).read())

        def post(p, obj):
            req = urllib.request.Request(
                base + p,
                data=json.dumps(obj).encode(),
                headers={"Content-Type": "application/json"},
            )
            try:
                return json.loads(urllib.request.urlopen(req, timeout=10).read()), 200
            except urllib.error.HTTPError as e:
                try:
                    return json.loads(e.read()), e.code
                finally:
                    e.close()

        return srv, get, post

    def test_a_settings_write_that_fails_is_an_error_not_an_acknowledgement(self):
        backend.save_settings({"privacy": "UNLISTED"})
        broken = os.path.join(self.tmp, "settings-is-a-directory")
        os.makedirs(broken, exist_ok=True)
        backend.SETTINGF = broken
        srv, _get, post = self._serve()
        try:
            body, code = post("/api/settings", {"privacy": "PUBLIC"})
            assert code == 500, body
            assert body.get("ok") is False, body
            assert body.get("privacy") != "PUBLIC", (
                "the reply acknowledged a privacy value that was never saved"
            )
        finally:
            srv.shutdown()
            srv.server_close()
            backend.run_reset()

    def test_api_run_serves_counts_and_the_toggle_is_gone(self):
        counts = {
            "source": SOURCE,
            "unique": 480,
            "added": SOURCE,
            "skipped": 0,
            "duplicate": 0,
            "unverified": 0,
            "refused": 0,
            "pending": 0,
        }
        backend.save_settings({"privacy": "UNLISTED"})
        backend.run_begin("", "")
        backend.run_set(phase="done", state="done", counts=dict(counts))
        srv, get, post = self._serve()
        try:
            run = get("/api/run?since=0")
            assert run["counts"] == counts, "counts must be served as-is"
            assert "oneToOne" not in run, "the 1:1 toggle is not a setting any more"
            assert run["state"] == "done"
            body, code = post("/api/one-to-one", {"on": False})
            assert code == 404, body
            assert "oneToOne" not in body
            backend.save_settings({"privacy": "UNLISTED"})
            with open(backend.SETTINGF, "w", encoding="utf-8") as f:
                json.dump({"privacy": "UNLISTED", "one_to_one": False}, f)
            settings = get("/api/settings")
            assert settings["privacy"] == "UNLISTED"
            assert "one_to_one" not in settings
            body, code = post("/api/settings", {"one_to_one": True})
            assert code == 200, body
            with open(backend.SETTINGF, encoding="utf-8") as f:
                assert "one_to_one" not in json.load(f), (
                    "a removed setting was written back to disk"
                )
        finally:
            srv.shutdown()
            srv.server_close()
            backend.run_reset()


if __name__ == "__main__":
    unittest.main(verbosity=2)
