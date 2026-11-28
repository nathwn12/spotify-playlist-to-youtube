#!/usr/bin/env python3
import contextlib
import json
import os
import re
import shutil
import sys
import tempfile
import time
import unittest
import urllib.error
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)
import backend  # noqa: E402

PLID = "PLrepairTest0001"
SPOTIFY_URL = "https://open.spotify.com/playlist/PLrepairTest0001"
COOKIE = "SID=test-only; HSID=test-only; SAPISID=test-only-value"
PAGE = 100  # InnerTube musicPlaylistShelfRenderer page size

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
    return f"R{i:010d}"


def tracks_for(n: int, repeat_of=None):
    titles = [f"Track {i:03d}" for i in range(1, n + 1)]
    if repeat_of is not None:
        titles.append(titles[repeat_of - 1])
    return [
        {
            "uri": f"spotify:track:{i:022d}",
            "title": t,
            "artist": f"Artist {i:03d}",
            "duration_ms": 180000 + i,
        }
        for i, t in enumerate(titles, 1)
    ]


def fake_fetch(tracks, name="Repair Test"):
    def fetch(url, cookie=""):
        return {
            "playlist_id": "SPOTREPAIR",
            "playlist_name": name,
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


class Crash(BaseException):
    """A process that ends mid-run: BaseException on purpose, so no `except Exception`
    in the transfer turns a crash into a skipped copy."""


class Resp:
    def __init__(self, body=b"", status=200):
        self._body = body if isinstance(body, bytes) else json.dumps(body).encode("utf-8")
        self.status = status

    def read(self, *a):
        return self._body[: a[0]] if a else self._body

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


class Upstream:
    def __init__(
        self,
        page=PAGE,
        extra=(),
        throttle=0,
        paging_broken=False,
        break_after=0,
        drop=(),
        blind_rows=False,
        empty_reads=0,
        lose_reply=(),
        fail_read_after_loss=False,
        browse_broken=False,
        lose_before_apply=(),
        add_script=(),
        accept_repeats=False,
        create_keeps_repeats=False,
        relabel=None,
        fatal=0,
        crash_on_read=0,
    ):
        self.relabel = dict(relabel or {})  # ids the server stores under another id
        self.fatal = fatal  # every append answers this HTTP code, unapplied
        self.crash_on_read = crash_on_read  # this read burst dies with the process
        self.page = page
        self.playlist = list(extra)  # ids the playlist really holds, in order
        self.appends = []  # every id an ACTION_ADD_VIDEO asked for
        self.sends = []  # every add attempt, failures included
        self.creates = 0
        self.create_keeps_repeats = create_keeps_repeats  # a create that kept both copies
        self.throttle = throttle  # how many appends answer 429 before one lands
        self.throttled = 0
        self.paging_broken = paging_broken
        self.break_after = break_after  # let this many page reads through, then stall
        self.drop = set(drop)  # ids an append accepts but never stores
        self.blind_rows = blind_rows  # rows the parser cannot name (no videoId)
        self.empty_reads = empty_reads  # initial browses served as a stale empty shelf
        self.lose_reply = set(lose_reply)  # appends YTM applies, whose reply is lost
        self.lose_before_apply = set(lose_before_apply)  # the reply is lost, nothing applied
        self.add_script = list(add_script)  # per-append behaviour: failed/lost, consumed in order
        self.accept_repeats = accept_repeats  # a server that honours the skip for a held id
        self.fail_read_after_loss = fail_read_after_loss  # the read after one cannot complete
        self.browse_broken = browse_broken  # every read fails on the wire
        self.deletes = []  # every playlist id a delete asked for
        self.actions = []  # every ACTION_ADD_VIDEO entry an edit carried
        self.reads = 0
        self.continuations = []

    def __call__(self, req, timeout=None):
        url = getattr(req, "full_url", "") or str(req)
        try:
            body = json.loads((getattr(req, "data", b"") or b"{}").decode("utf-8"))
        except Exception:
            body = {}
        if "playlist/delete" in url:
            self.deletes.append(body.get("playlistId", ""))
            return Resp({})
        if "edit_playlist" in url:
            return self.edit(body, url)
        if "youtubei/v1/playlist/create" in url:
            return self.create(body)
        if "youtubei/v1/browse" in url:
            return self.browse(body)
        raise AssertionError("no fake for " + url)

    def create(self, body):
        self.creates += 1
        ids = list(body.get("videoIds") or [])
        for v in ids if self.create_keeps_repeats else dict.fromkeys(ids):
            stored = self.relabel.get(v, v)
            if self.create_keeps_repeats or stored not in self.playlist:
                self.playlist.append(stored)
        return Resp({"playlistId": PLID})

    def edit(self, body, url=""):
        v = ""
        for act in body.get("actions") or []:
            v = act.get("addedVideoId") or ""
        self.sends.append(v)  # every attempt, including the ones that failed
        if self.fatal:
            raise urllib.error.HTTPError(url, self.fatal, "refused", {}, None)
        if self.throttled < self.throttle:
            self.throttled += 1
            raise urllib.error.HTTPError(url, 429, "Too Many Requests", {}, None)
        step = self.add_script.pop(0) if self.add_script else ""
        self.appends.append(v)
        if step == "lost" or v in self.lose_before_apply:
            self.lose_before_apply.discard(v)
            raise urllib.error.URLError("reply lost before it was applied")
        self.actions.append(dict((body.get("actions") or [{}])[0]))
        if step == "failed":
            return Resp({"status": "STATUS_FAILED"})
        stored = self.relabel.get(v, v)
        if stored in self.playlist and not (
            self.accept_repeats and self.actions[-1].get("dedupeOption") == "DEDUPE_OPTION_SKIP"
        ):
            return Resp(DUP_REPLY)
        if v not in self.drop:
            self.playlist.append(stored)
        if v in self.lose_reply:
            self.lose_reply.discard(v)
            if self.fail_read_after_loss:
                self._fail_next_read = True
            raise urllib.error.URLError("reply lost")
        return Resp({"status": "STATUS_SUCCEEDED"})

    def browse(self, body):
        self.reads += 1
        if self.crash_on_read and self.reads == self.crash_on_read:
            raise Crash("process died between the add and its proof")
        if self.browse_broken:
            raise urllib.error.URLError("browse failed")
        if getattr(self, "_fail_next_read", False):
            self._fail_next_read = False
            raise urllib.error.URLError("browse failed after a lost reply")
        held = list(self.playlist)
        token = body.get("continuation")
        if not token and self.empty_reads:
            self.empty_reads -= 1
            return Resp({"contents": {"musicPlaylistShelfRenderer": {"contents": []}}})
        if token:
            self.continuations.append(token)
            if self.paging_broken or (self.break_after and self.reads > self.break_after):
                raise urllib.error.URLError("continuation stalled")
            start = int(re.sub(r"\D", "", token) or 0)
        else:
            start = 0
        page = held[start : start + self.page]
        shelf = {
            "contents": [
                {
                    "musicResponsiveListItemRenderer": (
                        {} if self.blind_rows else {"playlistItemData": {"videoId": v}}
                    )
                }
                for v in page
            ]
        }
        if start + len(page) < len(held):
            shelf["continuations"] = [
                {"nextContinuationData": {"continuation": f"page:{start + len(page):d}"}}
            ]
        return Resp({"contents": {"musicPlaylistShelfRenderer": shelf}})


class Repair(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="sp2yt-repair-")
        self._saved = {k: getattr(backend, k) for k in ("LOGF", "CREATEDF", "_SEARCH_CACHE")}
        backend.LOGF = os.path.join(self.tmp, "server.log")
        backend.CREATEDF = os.path.join(self.tmp, "created.json")
        backend._SEARCH_CACHE = {}
        self.waits = []
        self.upstream = None
        self._patches = [
            mock.patch("time.sleep", return_value=None),
            mock.patch.object(backend, "_standby_wait", self._wait, create=True),
        ]
        for p in self._patches:
            p.start()

    def _wait(self, seconds):
        self.waits.append(
            {
                "delay": seconds,
                "snap": backend.run_snapshot(),
                "appends": list(self.upstream.appends) if self.upstream else [],
            }
        )

    def tearDown(self):
        for p in self._patches:
            p.stop()
        for k, v in self._saved.items():
            setattr(backend, k, v)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def transfer(self, upstream, tracks, batch=None):
        self.upstream = upstream
        with contextlib.ExitStack() as stack:
            stack.enter_context(mock.patch("urllib.request.urlopen", upstream))
            stack.enter_context(
                mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(tracks))
            )
            stack.enter_context(mock.patch.object(backend, "yt_search_batch", batch or fake_batch))
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        return backend.run_snapshot()

    def created(self):
        try:
            with open(backend.CREATEDF, encoding="utf-8") as f:
                return json.load(f)
        except Exception:
            return {}

    def test_a_429_from_an_append_is_an_unknown_write_not_success(self):
        def throttled(req, timeout=None):
            raise urllib.error.HTTPError(req.full_url, 429, "Too Many Requests", {}, None)

        with mock.patch("urllib.request.urlopen", throttled):
            st = backend.yt_add_one(PLID, vid(1), COOKIE)
        assert str(st).startswith(backend.STATUS_UNSURE), st
        assert "SUCCEEDED" not in str(st).upper()
        assert backend.is_unsure_status(st)
        assert not hasattr(backend, "is_retry_status"), (
            "a predicate that authorises re-sending an append is back"
        )

    def test_a_refused_copy_keeps_the_record_incomplete(self):
        upstream = Upstream()  # refuses a second copy of an id
        with mock.patch("urllib.request.urlopen", upstream):
            backend._create_new(
                COOKIE,
                "Repair Test",
                "",
                [vid(i) for i in (1, 2, 3, 4, 3)],
                "PRIVATE",
                "SPOTREPAIR",
            )
        rec = self.created()["SPOTREPAIR"]
        assert rec["complete"] is False, "the create's record counts a refused copy as complete"

    def test_a_partial_read_keeps_the_record_incomplete(self):
        class PlanFirst(Upstream):
            def create(self, body):
                self.playlist[0:0] = list(dict.fromkeys(body.get("videoIds") or []))
                return Resp({"playlistId": PLID})

        upstream = PlanFirst(extra=[f"X{i:010d}" for i in range(60)], paging_broken=True)
        with mock.patch("urllib.request.urlopen", upstream):
            backend._create_new(
                COOKIE, "Repair Test", "", [vid(i) for i in range(1, 51)], "PRIVATE", "SPOTREPAIR"
            )
        rec = self.created()["SPOTREPAIR"]
        assert rec["complete"] is False, (
            "a partial read of a playlist that held every copy read as complete"
        )

    def test_a_repeat_inside_the_inline_create_is_never_re_sent(self):
        tracks = tracks_for(4, repeat_of=3)  # 5 rows, rows 3 and 5 are one videoId
        upstream = Upstream()
        snap = self.transfer(upstream, tracks)

        assert snap["phase"] == "done", snap.get("error")
        rows = snap["rows"]
        states = [r.get("state") for r in rows]
        assert states.count("landed") == 4, states
        assert [r for r in rows if r.get("unverified")] == [rows[4]], (
            "the unattributable copy is not filed as unknown"
        )
        assert states.count("duplicate") == 0, states
        assert states.count("refused") == 0, states
        assert upstream.playlist.count(vid(3)) == 1
        assert upstream.appends.count(vid(3)) == 0, "a copy the create carried twice was sent again"
        assert snap["counts"]["unverified"] == 1, snap["counts"]
        assert "unverified" in snap["summary"]
        assert snap["state"] == "gaveup"
        assert snap["residual"] == [vid(3)]
        assert self.created()["SPOTREPAIR"]["complete"] is False

    def test_a_stale_read_cannot_resend_an_inline_repeat(self):
        a = vid(1)
        upstream = Upstream(accept_repeats=True)
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [a, a], refused=[], unsure=[0, 1])
        assert out["state"] == "gaveup", out
        assert upstream.sends == [], "a copy the create carried twice was re-sent"
        assert out["residual"] == [a, a]

    def test_a_throttled_append_is_named_unverified_and_never_re_sent(self):
        tracks = tracks_for(60)  # 50 inline at create, 10 appended
        upstream = Upstream(throttle=2)  # the first two appends answer 429
        snap = self.transfer(upstream, tracks)

        assert snap["phase"] == "done", snap.get("error")
        assert snap["state"] == "gaveup"
        assert self.waits == [], "no append is waited out: a wait is not a proof"
        assert snap["counts"]["unverified"] == 2, snap["counts"]
        assert snap["counts"]["added"] == 58, snap["counts"]
        assert snap["residual"] == [vid(51), vid(52)]
        assert len(upstream.sends) == len(set(upstream.sends)), "a copy was sent twice"
        assert upstream.playlist == [vid(i) for i in list(range(1, 51)) + list(range(53, 61))]
        rec = self.created()["SPOTREPAIR"]
        assert rec["state"] == "gaveup"
        assert rec["complete"] is False
        assert rec["unsure"] == [50, 51]
        assert rec["expected_min"] == 58

    def test_an_incomplete_read_back_stands_by_and_appends_nothing(self):
        tracks = tracks_for(40)  # all 40 land inline at create
        extras = [f"X{i:010d}" for i in range(70)]
        upstream = Upstream(extra=extras, paging_broken=True)  # 110 entries, tail unreadable
        snap = self.transfer(upstream, tracks)

        assert self.waits, "the run never stood by"
        stood = self.waits[0]
        assert stood["snap"]["state"] == "standby"
        assert stood["snap"]["reason"] == "read incomplete"
        assert stood["snap"]["attempt"] == 1
        assert stood["snap"]["next_attempt_at"] > 0
        assert stood["appends"] == []
        assert upstream.appends == []
        assert snap["unverified"] == 10
        assert snap["refused"] == 0
        assert snap["missing"] == 0
        assert "10 unverified" in snap["summary"]
        assert len(upstream.playlist) == 110
        assert len(self.waits) == backend.RUN_RETRY_MAX
        assert snap["state"] == "gaveup"
        assert snap["residual"] == [vid(i) for i in range(31, 41)]

    def test_an_incomplete_read_back_holds_back_a_pending_repair(self):
        tracks = tracks_for(60)
        extras = [f"X{i:010d}" for i in range(70)]  # 130 entries: two pages
        upstream = Upstream(extra=extras, break_after=6, drop={vid(60)})
        snap = self.transfer(upstream, tracks)

        assert self.waits, "the run never stood by"
        stood = self.waits[0]
        assert stood["snap"]["state"] == "standby"
        assert stood["snap"]["reason"] == "read incomplete"
        held_at_standby = len(stood["appends"])
        assert len(upstream.appends) == held_at_standby, (
            "an append was sent while the read was incomplete"
        )
        assert snap["state"] == "gaveup"
        assert snap["residual"] == [vid(60)]
        assert len(self.waits) == backend.RUN_RETRY_MAX
        assert upstream.creates == 1

    def test_a_dropped_append_terminates_instead_of_spinning(self):
        tracks = tracks_for(60)
        upstream = Upstream(drop={vid(60)})  # accepted, never stored
        started = time.monotonic()
        snap = self.transfer(upstream, tracks)
        elapsed = time.monotonic() - started

        assert elapsed < 5.0, f"the bounded loop took {elapsed:.1f}s"
        assert snap["state"] in ("standby", "gaveup"), snap
        assert snap["state"] == "gaveup"
        assert snap["residual"] == [vid(60)]
        assert snap["rows"][-1]["state"] != "landed", (
            "a copy no complete read-back proved must never land"
        )
        assert upstream.appends.count(vid(60)) <= 2, upstream.appends

    def test_a_copy_the_read_never_shows_is_named_and_never_re_sent(self):
        tracks = tracks_for(60)
        hidden = vid(60)
        upstream = Upstream(relabel={hidden: "Z0000000060"}, accept_repeats=True)
        snap = self.transfer(upstream, tracks)

        assert snap["state"] == "gaveup", snap.get("reason")
        assert hidden in snap["residual"]
        assert upstream.sends.count(hidden) == 1, (
            f"a copy an already-accepted write covered was sent again: {upstream.sends!r}"
        )
        assert sorted(upstream.sends) == sorted(set(upstream.sends)), (
            f"a copy was written twice: {upstream.sends!r}"
        )
        assert len(upstream.sends) == len(tracks) - backend.CREATE_INLINE_MAX, (
            f"the run sent more appends than the plan has copies left: {upstream.sends!r}"
        )
        written = [v for v in upstream.playlist if v.startswith("R")]
        assert sorted(written) == sorted(set(written)), (
            f"a copy was written twice: {upstream.playlist!r}"
        )
        row = next(r for r in snap["rows"] if r.get("videoId") == hidden)
        assert row.get("unsure"), row
        assert row.get("unverified"), row
        assert "check the playlist" in row.get("status", "")
        rec = self.created()["SPOTREPAIR"]
        assert rec["complete"] is False
        assert rec.get("unsure_ids") == [hidden], rec.get("unsure_ids")
        assert rec.get("unsure_need") == {hidden: 1}

    def test_a_resume_after_an_unnameable_write_sends_nothing(self):
        tracks = tracks_for(60)
        hidden = vid(60)
        upstream = Upstream(relabel={hidden: "Z0000000060"}, accept_repeats=True)
        self.transfer(upstream, tracks)
        sends = len(upstream.sends)

        self.transfer(upstream, tracks)  # Ctrl+Enter: resume, never a second create
        assert len(upstream.sends) == sends, (
            "the resume re-sent copies whose writes it could not see"
        )
        assert upstream.creates == 1

    def _legacy_record(self, n=12, held=6):
        plan = [vid(i) for i in range(1, n + 1)]
        queued = list(range(held, min(held + 3, n)))
        return {
            "yt_id": PLID,
            "url": "https://music.youtube.com/playlist?list=" + PLID,
            "title": "Repair Test",
            "expected": n,
            "complete": False,
            "state": "gaveup",
            "attempt": 0,
            "next_run_at": 0.0,
            "expected_min": held,
            "unsure": [],
            "unsure_ids": [],
            "unsure_need": {},
            "inflight": queued,
            "inflight_need": {plan[i]: 1 for i in queued},
            "video_ids": plan,
            "plan_slots": plan,
            "plan_guesses": {},
            "pending": plan[held:],
        }

    def test_a_legacy_record_refuses_to_resume_instead_of_re_appending(self):
        tracks = tracks_for(12)
        rec = self._legacy_record()
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump({"SPOTREPAIR": rec}, f)
        upstream = Upstream()
        upstream.playlist = [vid(i) for i in range(1, 7)]  # what the old run proved
        snap = self.transfer(upstream, tracks)

        assert upstream.sends == [], "a legacy record was retried blanket-wise"
        assert upstream.creates == 0, "a second playlist was created"
        assert upstream.playlist == [vid(i) for i in range(1, 7)], (
            "the playlist was written to anyway"
        )
        assert snap["state"] == "failed", snap
        assert snap.get("kind") == "user", snap
        assert "older version" in snap.get("error", ""), snap
        err = str(snap.get("error", "")) + " " + str(snap.get("hint", ""))
        with mock.patch("urllib.request.urlopen", upstream):
            try:
                backend.transfer_create_append(
                    COOKIE,
                    "Repair Test",
                    "",
                    [vid(i) for i in range(1, 13)],
                    "PRIVATE",
                    "SPOTREPAIR",
                )
            except RuntimeError as _exc:
                ctx = _exc
            else:
                raise AssertionError("expected RuntimeError")
        full = str(ctx)
        assert "older version" in full
        assert PLID in full, "the message did not name the playlist"
        for text in (full, err, backend.classify(full).get("hint", "")):
            assert "Reset" not in text
            assert "reset" not in text.lower()
            assert "delete" not in text.lower()
            assert "created.json" not in text.lower()
        assert os.path.exists(backend.CREATEDF), "the record was removed"
        with open(backend.LOGF, encoding="utf-8") as f:
            log = f.read()
        assert PLID in log, "the message did not name the playlist"
        assert "6 of the 12 copies" in log
        after = self.created()["SPOTREPAIR"]
        assert after.get("yt_id") == PLID
        assert after.get("video_ids") == rec["video_ids"]

    def test_a_legacy_record_that_says_complete_still_tops_up(self):
        plan = [vid(i) for i in range(1, 9)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "yt_id": PLID,
                        "url": "https://music.youtube.com/playlist?list=" + PLID,
                        "title": "Repair Test",
                        "expected": 8,
                        "complete": True,
                        "state": "done",
                        "video_ids": plan,
                        "plan_slots": plan,
                        "plan_guesses": {},
                    }
                },
                f,
            )
        upstream = Upstream()
        upstream.playlist = list(plan)
        snap = self.transfer(upstream, tracks_for(9))  # the source gained a track

        assert upstream.creates == 0, "a second playlist was created"
        assert upstream.appends == [vid(9)], "the top-up sent more than the track that was missing"
        assert snap["state"] == "done", snap

    def test_an_inline_copy_a_complete_read_does_not_show_is_never_appended(self):
        tracks = tracks_for(3)
        hidden = vid(1)
        upstream = Upstream(relabel={hidden: "Z0000000001"}, accept_repeats=True)
        snap = self.transfer(upstream, tracks)

        assert upstream.sends == [], (
            f"an inline copy the read did not show was appended: {upstream.sends!r}"
        )
        assert upstream.appends == []
        assert hidden in snap["residual"], snap
        assert snap["counts"]["added"] == 2, snap["counts"]
        assert snap["state"] == "gaveup", snap
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("unsure_ids") == [hidden], rec.get("unsure_ids")

    def test_an_auth_refusal_reaches_the_run_as_its_own_status(self):
        tracks = tracks_for(60)
        upstream = Upstream(fatal=401)
        snap = self.transfer(upstream, tracks)

        assert snap["state"] == "gaveup"
        assert "401" in str(snap.get("error", "")), snap
        assert snap.get("kind") == "auth", snap
        hint = str(snap.get("hint", ""))
        assert "may have expired" in hint
        assert "permission" in hint
        assert "cookie expired" not in hint
        assert snap["counts"]["added"] == 50, snap["counts"]
        assert snap["counts"]["refused"] == 1, snap["counts"]
        assert upstream.sends == [vid(51)], (
            f"the run kept writing after a fatal answer: {upstream.sends!r}"
        )
        assert snap["missing"] == 0, "a copy the run never sent was counted as absent"
        not_sent = [r for r in snap["rows"] if r.get("not_sent")]
        assert len(not_sent) == 9, not_sent
        assert all("not sent" in r.get("status", "") for r in not_sent), not_sent

    def test_a_crash_between_the_add_and_its_proof_keeps_the_copy_unknown(self):
        tracks = tracks_for(60)
        hidden = vid(60)
        upstream = Upstream(
            relabel={hidden: "Z0000000060"}, accept_repeats=True, crash_on_read=2
        )  # read 1 = the create's, 2 = the proof
        try:
            self.transfer(upstream, tracks)
        except Crash:
            pass
        else:
            raise AssertionError("expected Crash")

        rec = self.created()["SPOTREPAIR"]
        assert rec.get("inflight") == list(range(50, 60)), (
            "the accepted copies were not left queued: {!r}".format(rec.get("inflight"))
        )
        assert rec.get("inflight_need", {}).get(hidden) == 1, rec.get("inflight_need")
        before = len(upstream.sends)

        upstream.crash_on_read = 0
        self.transfer(upstream, tracks)  # the resume
        assert len(upstream.sends) == before, (
            f"the resume re-sent a copy whose write the crash left unknown: {upstream.sends[before:]!r}"
        )
        assert upstream.creates == 1, "the resume created a second playlist"

    def test_a_freeze_that_cannot_be_persisted_stops_the_run(self):
        vids = [vid(i) for i in range(1, 4)]
        hidden = vids[2]
        upstream = Upstream(relabel={hidden: "Z0000000003"}, accept_repeats=True)
        real = backend._persist_fields
        seen = []

        def stubborn(spotify_id, **fields):
            if "unsure" in fields and "inflight" not in fields:  # the freeze write
                seen.append(dict(fields))
                return False
            return real(spotify_id, **fields)

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "_persist_fields", stubborn),
        ):
            try:
                backend._converge(PLID, COOKIE, vids, spotify_id="SPOTFREEZE")
            except RuntimeError as _exc:
                ctx = _exc
            else:
                raise AssertionError("expected RuntimeError")

        assert "resume record could not be written" in str(ctx)
        assert seen, "the freeze was never attempted"
        assert len(upstream.sends) == len(set(upstream.sends)), (
            f"a copy was re-sent after the record refused it: {upstream.sends!r}"
        )

    def test_a_fatal_answer_during_a_top_up_stops_the_run(self):
        plan = [vid(i) for i in range(1, 9)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://music.youtube.com/playlist?list=" + PLID,
                        "title": "Repair Test",
                        "expected": 8,
                        "complete": True,
                        "state": "done",
                        "video_ids": plan,
                        "plan_slots": plan,
                        "plan_guesses": {},
                    }
                },
                f,
            )
        upstream = Upstream(fatal=401)
        upstream.playlist = list(plan)
        snap = self.transfer(upstream, tracks_for(9))  # the source gained a track

        assert upstream.sends == [vid(9)], (
            f"the run wrote again after a fatal answer: {upstream.sends!r}"
        )
        assert upstream.appends == [], "a refused append was recorded as landed"
        assert upstream.creates == 0
        assert snap["state"] == "gaveup", snap
        assert "401" in str(snap.get("error", "")), snap
        assert snap.get("kind") == "auth", snap
        assert "may have expired" in snap.get("hint", "")

    def test_freezing_a_song_removes_every_occurrence_from_the_repair(self):
        a = vid(1)
        upstream = Upstream(relabel={a: "Z0000000001"}, accept_repeats=True)
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [a, a, a], sent={0: "STATUS_SUCCEEDED"})

        assert upstream.sends == [], f"a frozen song's other copies were sent: {upstream.sends!r}"
        assert upstream.playlist == [], "the playlist was written to"
        assert out["state"] == "gaveup", out
        assert a in out["residual"], out["residual"]

    def test_a_lost_create_reply_keeps_the_playlist_it_may_have_made(self):
        plan = [vid(1), vid(2), vid(3)]

        class LostReply(Upstream):
            def __call__(self, req, timeout=None):
                if "playlist/create" in (getattr(req, "full_url", "") or ""):
                    raise urllib.error.URLError("reply lost")
                return super().__call__(req, timeout)

        upstream = LostReply()
        upstream.playlist = plan  # the playlist the create really made
        with mock.patch("urllib.request.urlopen", upstream):
            try:
                backend.transfer_create_append(
                    COOKIE, "Repair Test", "", plan, "PRIVATE", "SPOTREPAIR"
                )
            except RuntimeError as _exc:
                caught = _exc
            else:
                raise AssertionError("expected RuntimeError")
        first = str(caught)
        assert "library" in first.lower()
        assert "keep it" in first.lower()
        assert "retry" not in first.lower()
        for text in (first, backend.classify(first).get("hint", "")):
            assert "delete" not in text.lower()
            assert "reset" not in text.lower()
            assert "start again" not in text.lower()
        assert upstream.creates == 0
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("create_pending"), "the create intent was not recorded"

        with mock.patch("urllib.request.urlopen", Upstream()):
            try:
                backend.transfer_create_append(
                    COOKIE, "Repair Test", "", plan, "PRIVATE", "SPOTREPAIR"
                )
            except RuntimeError as _exc:
                again = _exc
            else:
                raise AssertionError("expected RuntimeError")
        second = str(again)
        assert "second one" in second.lower()
        assert "keep it" in second.lower()
        for text in (second, backend.classify(second).get("hint", "")):
            assert "delete" not in text.lower()
            assert "reset" not in text.lower()
            assert "start again" not in text.lower()

        class NoId(Upstream):
            def create(self, body):
                self.creates += 1
                return Resp({})

        noid = NoId()
        with mock.patch("urllib.request.urlopen", noid):
            try:
                backend._create_new(COOKIE, "Repair Test", "", plan, "PRIVATE", "SPOTOTHER")
            except RuntimeError as _exc:
                third = _exc
            else:
                raise AssertionError("expected RuntimeError")
        text = str(third)
        assert "keep it" in text.lower()
        assert "delete" not in text.lower()
        assert "reset" not in text.lower()

        """A record that cannot be read is the likeliest place the playlist link still is.

        The old wording said to fix or delete it and Reset, which throws away the only
        copy of the link, the plan and the log of a run whose playlist may exist. The
        message - and the hint the page shows - now say to keep a safe copy and check the
        playlist, and nothing writes over the file."""
        bad = "{ this is not json"
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            f.write(bad)
        try:
            backend.load_created()
        except backend.RecordUnreadableError as _exc:
            ctx = _exc
        else:
            raise AssertionError("expected backend.RecordUnreadableError")
        msg = str(ctx)
        assert os.path.exists(backend.CREATEDF), "the record was removed"
        with open(backend.CREATEDF, encoding="utf-8") as f:
            assert f.read() == bad, "the record was rewritten"
        for text in (msg, backend.classify(msg).get("hint", "")):
            assert "copy" in text.lower()  # keep a safe copy first
            assert "playlist" in text.lower()  # check the playlist
            assert "delete" not in text.lower()
            assert "reset" not in text.lower()
            assert "start again" not in text.lower()

        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(["not", "a", "record"], f)
        try:
            backend.load_created()
        except backend.RecordUnreadableError as _exc:
            ctx2 = _exc
        else:
            raise AssertionError("expected backend.RecordUnreadableError")
        assert "delete" not in str(ctx2).lower()

        upstream = Upstream()
        snap = self.transfer(upstream, tracks_for(6))
        assert upstream.sends == [], "a run wrote over an unreadable record"
        assert upstream.creates == 0
        assert snap["state"] == "failed", snap
        assert "delete" not in str(snap.get("hint", "")).lower()
        assert "reset" not in str(snap.get("hint", "")).lower()
        with open(backend.CREATEDF, encoding="utf-8") as f:
            assert json.load(f) == ["not", "a", "record"], (
                "the run overwrote the record it could not read"
            )

        """A record that names copies whose outcome is unknown but not the plan they belong
        to cannot be resumed: rebuilding its rows from a fresh match would reconcile them
        against copies the playlist never held and append a second copy of every track.

        So it stops - and it stops without spending the evidence. The old wording sent the
        person to start again from scratch, which throws away the only copy of the log, the
        plan and the playlist link that finishing this by hand needs."""
        plan = [vid(i) for i in range(1, 7)]
        orphan = {
            "record_version": backend.RECORD_VERSION,
            "yt_id": PLID,
            "url": "https://music.youtube.com/playlist?list=" + PLID,
            "title": "Repair Test",
            "expected": 6,
            "complete": False,
            "state": "gaveup",
            "attempt": 0,
            "video_ids": [],
            "plan_slots": [],  # the plan is not on record
            "unsure": [3],
            "unsure_need": {plan[3]: 1},
            "inflight": [],
            "pending": [],
        }
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump({"SPOTREPAIR": orphan}, f)
        upstream = Upstream()
        upstream.playlist = plan[:3]
        snap = self.transfer(upstream, tracks_for(6))

        assert upstream.sends == [], "a plan-less record was written to"
        assert upstream.creates == 0, "a second playlist was created"
        assert upstream.playlist == plan[:3], "the playlist was changed"
        assert snap["state"] == "failed", snap
        assert snap.get("kind") == "user", snap
        assert PLID in snap.get("error", ""), snap
        for text in (snap.get("error", ""), snap.get("hint", "")):
            assert "Reset" not in text
            assert "reset" not in text.lower()
            assert "scratch" not in text.lower()
            assert "delete" not in text.lower()
        after = self.created()["SPOTREPAIR"]
        assert after.get("yt_id") == PLID
        assert after.get("unsure") == [3]
        try:
            backend._unknown_ids_in(orphan)
        except backend.RecordUnreadableError as _exc:
            ctx = _exc
        else:
            raise AssertionError("expected backend.RecordUnreadableError")
        msg = str(ctx)
        assert "Reset" not in msg
        assert "reset" not in msg.lower()
        assert "delete" not in msg.lower()
        assert "add what is missing by hand" in msg
        assert "add what is missing by hand" in backend.classify(msg).get("hint", "")

        """A version stamped by whichever write happened to touch the file would promote a
        record whose evidence is still from the old protocol: a top-up's plan write, a
        progress write, a standby - any of them would make an unsafe record look current
        and open the gate on evidence nobody verified.

        Only a record BORN here carries the version, and a legacy one is promoted only
        after a read proves its writes."""
        self._write_legacy(self._legacy_record())
        before = self.created()["SPOTREPAIR"]
        assert "record_version" not in before

        backend._persist_fields("SPOTREPAIR", state="standby", attempt=2)
        backend._persist_progress(
            "SPOTREPAIR",
            PLID,
            "https://example.invalid/p",
            "Repair Test",
            12,
            state="standby",
            attempt=2,
            pending=[],
            plan=before["video_ids"],
        )
        backend._adopt_plan("SPOTREPAIR", list(before["video_ids"]), None, None, 6, [50], [])

        rec = self.created()["SPOTREPAIR"]
        assert "record_version" not in rec, f"an unrelated save promoted a legacy record: {rec!r}"

    def test_a_legacy_record_that_says_complete_but_hides_a_missing_copy_fails_closed(self):
        plan = [vid(i) for i in range(1, 13)]
        self._write_legacy(
            {
                "yt_id": PLID,
                "url": "https://music.youtube.com/playlist?list=" + PLID,
                "title": "Repair Test",
                "expected": 12,
                "complete": True,
                "state": "done",
                "video_ids": plan,
                "plan_slots": plan,
                "plan_guesses": {},
            }
        )
        upstream = Upstream()
        upstream.playlist = plan[:11]  # one copy the old run cannot account
        snap = self.transfer(upstream, tracks_for(12))

        assert upstream.sends == [], "a legacy complete record was topped up"
        assert upstream.creates == 0
        assert len(upstream.playlist) == 11, "the playlist was written to"
        assert snap["state"] == "failed", snap
        assert snap.get("kind") == "user", snap
        err = str(snap.get("error", "")) + " " + str(snap.get("hint", ""))
        assert "older version" in err
        assert "Reset" not in err
        assert "reset" not in err.lower()
        assert "delete" not in err.lower()
        assert "record_version" not in self.created()["SPOTREPAIR"], "a refused record was promoted"

    def test_a_legacy_record_is_promoted_only_after_a_read_proves_its_writes(self):
        plan = [vid(i) for i in range(1, 9)]
        self._write_legacy(
            {
                "yt_id": PLID,
                "url": "https://music.youtube.com/playlist?list=" + PLID,
                "title": "Repair Test",
                "expected": 8,
                "complete": True,
                "video_ids": plan,
                "plan_slots": plan,
                "plan_guesses": {},
            }
        )
        upstream = Upstream()
        upstream.playlist = list(plan)
        snap = self.transfer(upstream, tracks_for(9))  # the source gained a track

        assert upstream.creates == 0
        assert upstream.appends == [vid(9)]
        assert snap["state"] == "done", snap
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("record_version") == backend.RECORD_VERSION, rec

    def test_a_create_crash_before_the_first_read_keeps_every_inline_copy_unknown(self):
        tracks = tracks_for(60)
        hidden = vid(1)  # inline, stored under another name
        upstream = Upstream(
            relabel={hidden: "Z0000000001"}, accept_repeats=True, crash_on_read=1
        )  # read 1 is the create's own seed
        try:
            self.transfer(upstream, tracks)
        except Crash:
            pass
        else:
            raise AssertionError("expected Crash")

        rec = self.created()["SPOTREPAIR"]
        assert rec.get("unsure") == list(range(50)), rec.get("unsure")
        assert rec.get("unsure_ids") == [vid(i) for i in range(1, 51)], rec.get("unsure_ids")
        assert rec.get("record_version") == backend.RECORD_VERSION, (
            "a playlist created here is not a legacy record"
        )

        upstream.crash_on_read = 0
        self.transfer(upstream, tracks)  # the resume
        assert upstream.sends == [vid(i) for i in range(51, 61)], (
            f"an inline copy was re-sent: {upstream.sends!r}"
        )
        assert upstream.creates == 1

    def _write_legacy(self, rec):
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump({"SPOTREPAIR": rec}, f)

    def test_a_wire_that_refuses_every_append_is_bounded_and_names_each_copy(self):
        tracks = tracks_for(60)
        upstream = Upstream(throttle=99)  # every append answers 429
        started = time.monotonic()
        snap = self.transfer(upstream, tracks)
        elapsed = time.monotonic() - started

        assert elapsed < 5.0, f"the bounded loop took {elapsed:.1f}s"
        assert self.waits == [], "an append was waited out"
        assert snap["state"] == "gaveup"
        assert snap["counts"]["added"] == 50, snap["counts"]
        assert snap["counts"]["unverified"] == 10, snap["counts"]
        assert snap["counts"]["refused"] == 0, snap["counts"]
        assert snap["residual"] == [vid(i) for i in range(51, 61)]
        assert len(upstream.sends) == 10, upstream.sends
        assert len(upstream.sends) == len(set(upstream.sends))
        assert upstream.playlist == [vid(i) for i in range(1, 51)]
        assert upstream.creates == 1
        rec = self.created()["SPOTREPAIR"]
        assert rec["state"] == "gaveup"
        assert rec["complete"] is False
        assert rec["unsure"] == list(range(50, 60))
        assert rec["expected_min"] == 50

    def test_a_persisted_run_resumes_in_place_with_its_own_attempt_count(self):
        tracks = tracks_for(60)
        upstream = Upstream()  # holds everything it is given
        upstream.playlist = [vid(i) for i in range(1, 56)]  # five copies still absent
        due = time.time() + 600
        plan = [vid(i) for i in range(1, 56)] + [vid(i) for i in range(60, 55, -1)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 60,
                        "complete": False,
                        "state": "standby",
                        "attempt": 3,
                        "next_run_at": due,
                        "video_ids": plan,
                        "pending": [],
                    }
                },
                f,
            )
        snap = self.transfer(upstream, tracks)

        assert upstream.creates == 0, "a resume must never create a playlist"
        assert snap["state"] == "done"
        assert snap["attempt"] == 3, "the resumed run kept its own attempt count"
        assert snap["landed"] == 60
        assert self.waits, "the resume ignored the persisted retry time"
        stood = self.waits[0]
        assert stood["snap"]["state"] == "standby"
        assert stood["snap"]["attempt"] == 3
        assert stood["delay"] >= 590, "the resume waited less than the record asked"
        assert stood["appends"] == [], "the resume appended before its retry time"
        assert upstream.appends == [vid(i) for i in range(60, 55, -1)]
        assert upstream.actions, "no append was sent"
        for act in upstream.actions:
            assert act.get("dedupeOption") == "DEDUPE_OPTION_SKIP", act

    def test_a_resume_uses_the_plan_the_interrupted_run_persisted(self):
        tracks = tracks_for(8)
        self.transfer(Upstream(browse_broken=True), tracks)  # the create, then no reads
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("yt_id") == PLID
        assert rec.get("complete") is False, rec
        plan = [vid(i) for i in range(1, 9)]
        assert rec.get("video_ids") == plan, (
            "the interrupted record did not carry the plan it was sent"
        )

        second = Upstream()
        second.playlist = list(plan)
        searches = []

        def shifted(chunk, workers=8):
            searches.append([(t or {}).get("title") for t in chunk])
            return [
                {"ok": True, "query": (t or {}).get("title", ""), "videoId": f"X{k + 1:010d}"}
                for k, t in enumerate(chunk)
            ]

        snap = self.transfer(second, tracks, batch=shifted)

        assert searches == [], "a resume matched the source again"
        assert second.appends == [], "a resume appended off a fresh match"
        assert second.playlist == plan, "the resume changed the playlist"
        assert [r.get("videoId") for r in snap["rows"]] == plan, (
            "the rows were reconciled against the new match"
        )
        assert snap["landed"] == 8
        assert snap["phase"] == "done", snap.get("error")

    def test_a_record_without_a_plan_reports_the_interrupted_run(self):
        tracks = tracks_for(5)
        upstream = Upstream()
        upstream.playlist = [vid(i) for i in range(1, 6)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 5,
                        "complete": False,
                        "state": "standby",
                        "attempt": 1,
                        "next_run_at": 0,
                        "pending": [],
                    }
                },
                f,
            )
        searches = []

        def shifted(chunk, workers=8):
            searches.append([(t or {}).get("title") for t in chunk])
            return [
                {"ok": True, "query": (t or {}).get("title", ""), "videoId": f"X{k + 1:010d}"}
                for k, t in enumerate(chunk)
            ]

        snap = self.transfer(upstream, tracks, batch=shifted)

        assert snap["phase"] == "failed", snap
        assert "interrupted" in str(snap.get("error", "")).lower(), snap.get("error")
        assert searches == [], "a record without a plan was rematched"
        assert upstream.appends == [], "a run without a plan appended off a guess"
        assert upstream.playlist == [vid(i) for i in range(1, 6)]

    def test_a_read_that_parsed_no_ids_never_deletes_the_playlist(self):
        tracks = tracks_for(40)
        extras = [f"X{i:010d}" for i in range(70)]
        upstream = Upstream(extra=extras, blind_rows=True, paging_broken=True)
        snap = self.transfer(upstream, tracks)

        assert upstream.deletes == [], "an unread playlist was deleted"
        assert "husk deleted" not in snap.get("error", "")
        assert snap["phase"] in ("failed", "done"), snap

    def test_a_single_empty_complete_read_is_not_proof_the_playlist_is_empty(self):
        tracks = tracks_for(40)
        upstream = Upstream(empty_reads=6)  # the stale window, then the truth
        snap = self.transfer(upstream, tracks)

        assert upstream.deletes == [], "a stale empty read deleted the playlist"
        assert len(upstream.playlist) == len(tracks)
        assert "husk deleted" not in snap.get("error", "")
        assert snap["phase"] == "failed", snap

    def test_a_wholly_failed_read_is_a_failed_run_with_unverified_rows(self):
        tracks = tracks_for(30)
        upstream = Upstream(browse_broken=True)
        snap = self.transfer(upstream, tracks)

        assert snap["phase"] == "failed", snap.get("error")
        assert snap["state"] == "failed", "a failed phase must not claim a running state"
        assert snap["skipped"] == 0
        unproven = [r for r in snap["rows"] if r.get("unverified")]
        assert len(unproven) == 30, snap["rows"][:2]
        assert all(r.get("state") == "missing" for r in unproven), (
            "an unproven row must not be filed as a refusal"
        )
        assert snap["counts"]["added"] == 0
        assert snap["counts"]["unverified"] == 30
        assert snap["counts"]["refused"] == 0
        assert upstream.creates == 1

    def test_an_ambiguous_add_is_not_resent_without_a_complete_read(self):
        upstream = Upstream(lose_reply={vid(1)}, paging_broken=True)
        upstream.playlist = [f"X{i:010d}" for i in range(150)]  # more than one page
        with mock.patch("urllib.request.urlopen", upstream):
            st = backend.yt_add_one(PLID, vid(1), COOKIE)

        assert backend.is_unsure_status(st), st
        assert upstream.appends.count(vid(1)) == 1, (
            "an ambiguous add was resent without a complete read"
        )

    def test_a_lost_reply_on_an_append_is_never_sent_twice(self):
        tracks = tracks_for(60)
        upstream = Upstream(lose_reply={vid(55)}, fail_read_after_loss=True)
        snap = self.transfer(upstream, tracks)

        assert upstream.appends.count(vid(55)) == 1, (
            "an ambiguous add was resent without a complete read"
        )
        assert upstream.playlist.count(vid(55)) == 1
        assert snap["phase"] == "done", snap.get("error")
        assert snap["landed"] == 60

    def test_an_add_whose_reply_is_lost_is_not_resent_off_one_complete_read(self):
        held, sends = [], []

        def fake(req, timeout=None):
            url = getattr(req, "full_url", "") or ""
            try:
                body = json.loads((getattr(req, "data", b"") or b"{}").decode("utf-8"))
            except Exception:
                body = {}
            if "edit_playlist" in url:
                v = (body.get("actions") or [{}])[0].get("addedVideoId") or ""
                sends.append(v)
                held.append(v)  # the skip is honoured: a second copy lands
                raise urllib.error.URLError("timed out")
            rows = [
                {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": v}}}
                for v in held
            ]
            return Resp({"contents": {"musicPlaylistShelfRenderer": {"contents": rows}}})

        with mock.patch("urllib.request.urlopen", fake):
            st = backend.yt_add_one(PLID, vid(1), COOKIE)

        assert backend.is_unsure_status(st), st
        assert "SUCCEEDED" not in str(st).upper()
        assert sends == [vid(1)], "an add whose outcome is unknown was re-sent"
        assert held == [vid(1)], "one source row asked the server for two copies"

    def test_a_lost_reply_in_the_repair_pass_is_not_resent_either(self):
        upstream = Upstream(lose_reply={vid(6)}, fail_read_after_loss=True)
        self.upstream = upstream
        upstream.playlist = [vid(i) for i in range(1, 6)]
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [vid(i) for i in range(1, 7)])

        assert upstream.appends.count(vid(6)) == 1, (
            "the repair re-sent an add whose outcome was unknown"
        )
        assert out["state"] == "done", out
        assert self.waits == [], "the run waited out a retry it must never make"

    def test_a_stale_read_hiding_an_unknown_write_never_authorises_a_resend(self):
        held, appends = [vid(1)], []
        snapshot = {"reads": 0}

        def fake(req, timeout=None):
            url = getattr(req, "full_url", "") or ""
            body = json.loads((getattr(req, "data", b"") or b"{}").decode("utf-8"))
            if "edit_playlist" in url:
                v = (body.get("actions") or [{}])[0].get("addedVideoId") or ""
                appends.append(v)
                held.append(v)  # the write lands...
                raise urllib.error.URLError("reply lost")  # ...and the reply does not
            snapshot["reads"] += 1
            rows = [
                {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": v}}}
                for v in held[:1]
            ]  # a stale page: only what the first read saw
            return Resp({"contents": {"musicPlaylistShelfRenderer": {"contents": rows}}})

        with mock.patch("urllib.request.urlopen", fake):
            out = backend._converge(PLID, COOKIE, [vid(1), vid(2)])

        assert appends == [vid(2)], "an unknown write was sent again off a stale read"
        assert out["state"] == "gaveup", out
        assert "outcome is unknown" in out["reason"]
        assert out["residual"] == [vid(2)]
        assert backend.is_unsure_status(out["statuses"].get(1, "")), out["statuses"]

    def test_an_unknown_write_that_did_not_land_is_unverified_not_resent(self):
        tracks = tracks_for(60)
        upstream = Upstream(lose_before_apply={vid(55)})
        snap = self.transfer(upstream, tracks)

        assert upstream.appends.count(vid(55)) == 1, "an unknown write was re-sent automatically"
        assert snap["counts"]["added"] == 59, snap["counts"]
        assert snap["counts"]["unverified"] == 1, snap["counts"]
        assert snap["counts"]["refused"] == 0, snap["counts"]
        assert snap["state"] == "gaveup"
        assert "outcome is unknown" in snap["reason"]
        assert snap["residual"] == [vid(55)]
        row = snap["rows"][54]
        assert row["state"] == "missing", row
        assert row.get("unverified"), row
        assert "outcome unknown" in row["status"]
        assert "not re-sent" in row["status"]
        assert snap["tail_unverified"] == 0, snap
        assert "1 unverified" in snap["summary"]
        assert "read stopped" not in snap["summary"]
        assert self.created()["SPOTREPAIR"]["complete"] is False

    def test_an_unknown_write_reads_back_as_unverified_not_missing(self):
        vids = [vid(1), vid(2), vid(3)]
        ledger = backend._reconcile(
            vids,
            [vid(1)],
            {1: backend.STATUS_UNSURE + " URLError", 2: backend.STATUS_UNSURE + " HTTPError 429"},
        )
        assert ledger[0]["outcome"] == "landed"
        for i in (1, 2):
            assert ledger[i]["outcome"] == "missing", ledger[i]
            assert ledger[i].get("unverified"), ledger[i]
            assert ledger[i].get("unsure"), ledger[i]
            assert "outcome unknown" in ledger[i]["status"]
            assert "not re-sent" in ledger[i]["status"]
        refused = backend._reconcile(vids, [vid(1)], {1: "STATUS_FAILED"})
        assert refused[1]["outcome"] == "rejected"
        assert not refused[1].get("unverified"), refused[1]

    def test_a_429_is_an_unknown_write_and_is_never_re_sent(self):
        assert backend.is_unsure_status(backend.STATUS_UNSURE + " HTTPError 429")
        tracks = tracks_for(60)
        upstream = Upstream(throttle=2)
        snap = self.transfer(upstream, tracks)

        assert snap["state"] == "gaveup", snap
        assert snap["counts"]["added"] == 58, snap["counts"]
        assert snap["counts"]["unverified"] == 2, snap["counts"]
        assert len(upstream.sends) == len(set(upstream.sends))

    def test_a_refused_copy_does_not_block_another_occurrence_of_the_same_song(self):
        a = vid(1)
        upstream = Upstream(accept_repeats=True)
        upstream.playlist = [a]
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [a, a, a], refused=[1])

        assert upstream.sends, "the refused copy blocked a later occurrence"
        assert set(upstream.sends) == {a}
        assert upstream.playlist == [a, a, a]
        assert out["state"] == "done", out
        assert out["statuses"] == {2: "STATUS_SUCCEEDED"}, out["statuses"]

    def test_a_copy_a_read_attributes_to_a_refused_slot_is_not_reported_absent(self):
        a, b = vid(1), vid(2)
        upstream = Upstream(accept_repeats=True)
        upstream.playlist = [b]  # A's first copy was refused; only B is held
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [a, b, a], refused=[0])

        with open(backend.LOGF, encoding="utf-8") as f:
            log = f.read()
        assert "not on the playlist read" not in log, "a slice that landed was reported unproven"
        assert out["state"] == "done", out
        assert sorted(upstream.playlist) == sorted([a, a, b])

    def test_progress_is_measured_against_the_previous_read_not_the_union(self):
        a, b, c = vid(1), vid(2), vid(3)
        scripted = [[a], [b], [a], [a, b, c]]
        calls = []

        def reader(plid, cookie):
            calls.append(plid)
            entries = scripted[min(len(calls) - 1, len(scripted) - 1)]
            return {"entries": list(entries), "complete": True, "why": ""}

        upstream = Upstream()
        self.upstream = upstream
        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "yt_playlist_read", reader),
        ):
            out = backend._converge(PLID, COOKIE, [a, b, c])

        assert out["state"] == "done", out
        assert self.waits == [], "a playlist that changed was read as no progress"
        assert len(calls) == 4, "the run stopped before it could see the whole list"

    def test_the_repair_pass_publishes_its_own_progress(self):
        a, b, c = vid(1), vid(2), vid(3)
        upstream = Upstream()
        upstream.playlist = [a, c]
        seen = []

        def on_verified(ledger):
            seen.append(("verified", [e["i"] for e in ledger if e["outcome"] == "landed"]))

        hooks = {
            "on_phase": seen.append,
            "on_append_start": lambda pos: seen.append(("start", pos)),
            "on_append_one": lambda pos, st: seen.append(("one", pos, bool(st))),
            "on_verified": on_verified,
        }
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [a, b, c], hooks=hooks)

        assert out["state"] == "done", out
        assert "append" in seen, seen
        assert "verify" in seen, seen
        assert ("start", 1) in seen, seen  # position 1 is the absent copy
        assert any(isinstance(e, tuple) and e[0] == "one" and e[1] == 1 for e in seen), seen
        assert any(isinstance(e, tuple) and e[0] == "verified" and 2 in e[1] for e in seen), seen

    def test_a_seed_read_that_stopped_short_publishes_no_landed_row(self):
        tracks = tracks_for(60)
        extras = [f"X{i:010d}" for i in range(70)]
        upstream = Upstream(extra=extras, paging_broken=True)  # 130 entries, tail unreadable
        snap = self.transfer(upstream, tracks)

        assert self.waits, "the run never stood by"
        for stood in self.waits:
            assert stood["snap"]["counts"]["added"] == 0, (
                "a read that stopped short published verified progress"
            )
            assert not [r for r in stood["snap"]["rows"] if r.get("state") == "landed"], (
                "a partial read published landed rows"
            )
        assert snap["counts"]["added"] == 30, snap["counts"]
        assert snap["counts"]["unverified"] == 30, snap["counts"]

    def test_a_resume_seed_that_stopped_short_publishes_no_landed_row(self):
        tracks = tracks_for(60)
        plan = [vid(i) for i in range(1, 61)]
        upstream = Upstream(extra=[f"X{i:010d}" for i in range(70)] + plan, paging_broken=True)
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 60,
                        "complete": False,
                        "state": "verifying",
                        "attempt": 0,
                        "next_run_at": 0,
                        "video_ids": plan,
                        "pending": [],
                    }
                },
                f,
            )
        snap = self.transfer(upstream, tracks)

        assert self.waits, "the run never stood by"
        for stood in self.waits:
            assert stood["snap"]["counts"]["added"] == 0, (
                "a resume's partial read published verified progress"
            )
        assert snap["counts"]["unverified"] == 30, snap["counts"]

    def test_a_note_that_cannot_be_saved_stops_the_run(self):
        tracks = tracks_for(250)  # 50 inline, 200 appended: two slices
        upstream = Upstream()
        seen = []
        real_save = backend.save_created
        state = {"armed": False, "failed": False}

        def save(d):
            rec = (d or {}).get("SPOTREPAIR") or {}
            if rec.get("inflight") and not state["armed"]:
                state["armed"] = True  # the first slice's write-ahead landed
                return real_save(d)
            if state["armed"] and not state["failed"] and not rec.get("inflight"):
                state["failed"] = True  # its note is lost: the queue stays
                return False
            return real_save(d)

        def watch(req, timeout=None):
            rec = (backend.load_created() or {}).get("SPOTREPAIR") or {}
            if "edit_playlist" in (getattr(req, "full_url", "") or ""):
                seen.append(list(rec.get("inflight") or []))
            return upstream(req, timeout)

        with (
            mock.patch.object(backend, "save_created", save),
            mock.patch("urllib.request.urlopen", watch),
        ):
            rid = backend.run_begin("", "")
            with (
                mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(tracks)),
                mock.patch.object(backend, "yt_search_batch", fake_batch),
            ):
                snap = (
                    backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
                    or backend.run_snapshot()
                )

        assert snap["state"] == "failed", snap
        assert "could not be written" in snap.get("error", "")
        assert len(upstream.appends) == 100, upstream.appends[100:]
        assert len(seen) == 100, "the run kept writing past a lost note"
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("inflight") == list(range(50, 150)), rec.get("inflight")

    def test_a_new_playlist_does_not_inherit_an_old_records_evidence(self):
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "expected_min": 50,
                        "unsure": [3, 4],
                        "inflight": [5],
                        "complete": True,
                    }
                },
                f,
            )
        upstream = Upstream()
        with mock.patch("urllib.request.urlopen", upstream):
            backend._create_new(
                COOKIE, "Repair Test", "", [vid(i) for i in range(1, 11)], "PRIVATE", "SPOTREPAIR"
            )

        rec = self.created()["SPOTREPAIR"]
        assert rec.get("unsure") == [], "the new playlist inherited stale unknowns"
        assert rec.get("inflight") == []
        assert rec.get("expected_min") == 10, (
            "the floor is the new playlist's inline count, not the old record's"
        )
        assert rec.get("complete") is True

    def test_a_top_up_persists_the_plan_its_positions_index(self):
        old = [vid(i) for i in range(10, 16)]  # the record's older plan
        new = [vid(i) for i in range(20, 26)]  # this run's match
        upstream = Upstream()
        upstream.playlist = list(new[:5])  # the new plan, one copy absent
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 6,
                        "complete": True,
                        "video_ids": old,
                        "plan_slots": old,
                    }
                },
                f,
            )

        def mismatched(chunk, workers=8):
            return [
                {
                    "ok": True,
                    "query": (t or {}).get("title", ""),
                    "videoId": new[int(re.match(r"Track (\d+)$", t["title"]).group(1)) - 1],
                }
                for t in chunk
            ]

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(tracks_for(6))),
            mock.patch.object(backend, "yt_search_batch", mismatched),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)

        rec = self.created()["SPOTREPAIR"]
        assert rec.get("video_ids") == new, (
            "the record still describes the older plan its positions no longer mean"
        )
        assert rec.get("plan_slots") == new

    def test_the_append_floor_starts_at_the_reading_read(self):
        a, b, c = vid(1), vid(2), vid(3)
        scripted = [[a, b, c], [a]]  # the authorising read, then a stale page
        calls = []

        def reader(plid, cookie):
            calls.append(plid)
            entries = scripted[min(len(calls) - 1, len(scripted) - 1)]
            return {"entries": list(entries), "complete": True, "why": ""}

        upstream = Upstream()
        upstream.playlist = [a, b, c]
        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "yt_playlist_read", reader),
        ):
            _attempts, _entries, _complete, expected_min = backend._append_verify(
                PLID, [a, b, c], [], COOKIE, None, [a, b, c], True, floor=0
            )
        assert expected_min == 3, "the floor ignored the entries the authorising read returned"

    def test_a_corrupt_record_fails_closed_instead_of_creating_a_playlist(self):
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            f.write("{not json")
        upstream = Upstream()
        try:
            backend.transfer_create_append(
                COOKIE, "Repair Test", "", [vid(1), vid(2)], "PRIVATE", "SPOTREPAIR"
            )
        except backend.RecordUnreadableError:
            pass
        else:
            raise AssertionError("expected backend.RecordUnreadableError")
        assert upstream.creates == 0, "a playlist was created over a bad record"

    def test_a_missing_record_is_still_a_first_run(self):
        upstream = Upstream()
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend.transfer_create_append(
                COOKIE, "Repair Test", "", [vid(1), vid(2)], "PRIVATE", "SPOTREPAIR"
            )
        assert out["playlistId"] == PLID
        assert upstream.creates == 1

    def test_a_lost_create_reply_never_advises_a_retry(self):
        class LostReply(Upstream):
            def __call__(self, req, timeout=None):
                if "playlist/create" in (getattr(req, "full_url", "") or ""):
                    raise urllib.error.URLError("reply lost")
                return super().__call__(req, timeout)

        upstream = LostReply()
        with mock.patch("urllib.request.urlopen", upstream):
            try:
                backend.transfer_create_append(
                    COOKIE, "Repair Test", "", [vid(1), vid(2)], "PRIVATE", "SPOTREPAIR"
                )
            except RuntimeError as _exc:
                caught = _exc
            else:
                raise AssertionError("expected RuntimeError")
        msg = str(caught).lower()
        assert "library" in msg, "the failure does not send the user to check YTM"
        assert "retry" not in msg, "the failure advises a retry that would duplicate"
        assert upstream.creates == 0
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("create_pending"), "the create intent was not recorded"
        with mock.patch("urllib.request.urlopen", Upstream()):
            try:
                backend.transfer_create_append(
                    COOKIE, "Repair Test", "", [vid(1), vid(2)], "PRIVATE", "SPOTREPAIR"
                )
            except RuntimeError as _exc:
                again = _exc
            else:
                raise AssertionError("expected RuntimeError")
        assert "second one" in str(again).lower()

    def test_a_top_up_adds_a_track_the_source_gained(self):
        old = [vid(i) for i in range(1, 6)]
        new = [*old, vid(6)]
        upstream = Upstream()
        upstream.playlist = list(old)  # holds exactly what the last run proved
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 5,
                        "complete": True,
                        "video_ids": old,
                        "plan_slots": old,
                        "expected_min": 5,
                    }
                },
                f,
            )

        with mock.patch("urllib.request.urlopen", upstream):
            out = backend.transfer_create_append(
                COOKIE, "Repair Test", "", new, "PRIVATE", "SPOTREPAIR"
            )

        assert upstream.sends == [vid(6)], (
            "the new track was refused because the read could not hold it yet"
        )
        assert out["added"] == 6, out
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("video_ids") == new, "the record did not adopt the new plan"
        assert rec.get("complete") is True

    def test_a_saved_unknown_position_is_translated_through_its_own_plan(self):
        a, b, c = vid(1), vid(2), vid(3)
        rec = {"video_ids": [a, b, c], "unsure": [0], "expected_min": 2}
        floor, frozen, ids, _need = backend._persisted_unknown(rec, [b, a, c])
        assert floor == 2
        assert frozen == {1}, "the saved position was applied to the new plan as-is"
        assert ids == {a}, "the unknown copy lost its durable id"

    def test_an_unknown_id_survives_a_plan_that_drops_it(self):
        a, b, c = vid(1), vid(2), vid(3)
        rec = {"video_ids": [a, b, c], "unsure": [0], "expected_min": 2}
        _floor, frozen, ids, _need = backend._persisted_unknown(rec, [b, c])
        assert frozen == set(), "an id with no position cannot be frozen by name"
        assert ids == {a}, "the unknown was forgotten when the plan dropped it"
        _floor2, frozen2, ids2, _ = backend._persisted_unknown(
            {"video_ids": [a, b, c], "unsure_ids": sorted(ids)}, [c, b, a]
        )
        assert frozen2 == {2}, "the reintroduced copy was not frozen"
        assert ids2 == {a}

    def test_one_visible_copy_does_not_resolve_an_unknown_second_copy(self):
        a = vid(1)
        need = {a: 2}
        assert backend._unresolved_ids({a}, [a], need=need) == {a}, (
            "one visible copy resolved an unknown second copy"
        )
        assert backend._unresolved_ids({a}, [a, a], need=need) == set()
        assert backend._unresolved_ids({a}, [a, a, a]) == {a}, (
            "an unprovable doubt was cleared by a read that cannot prove it"
        )

    def test_an_unknown_id_is_not_forgotten_across_plans_and_is_never_resent(self):
        a, b, c = vid(1), vid(2), vid(3)
        upstream = Upstream()
        upstream.playlist = [b, c]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 3,
                        "complete": True,
                        "video_ids": [a, b, c],
                        "plan_slots": [a, b, c],
                        "unsure": [0],
                        "unsure_ids": [a],
                        "expected_min": 2,
                    }
                },
                f,
            )

        with mock.patch("urllib.request.urlopen", upstream):
            backend.transfer_create_append(
                COOKIE, "Repair Test", "", [b, c], "PRIVATE", "SPOTREPAIR"
            )
            rec = self.created()["SPOTREPAIR"]
            assert rec.get("video_ids") == [b, c]
            assert rec.get("unsure_ids") == [a], (
                "the unknown was dropped when the plan stopped naming it"
            )
            assert upstream.sends == []

            backend.transfer_create_append(
                COOKIE, "Repair Test", "", [a, b, c], "PRIVATE", "SPOTREPAIR"
            )

        assert upstream.sends == [], "a song whose earlier write was unknown was sent again"
        assert upstream.playlist.count(a) == 0
        rec = self.created()["SPOTREPAIR"]
        assert a in (rec.get("unsure_ids") or []), "the unknown was resolved for free"

    def test_a_rematch_cannot_resend_the_song_whose_write_was_unknown(self):
        a, b, c = vid(1), vid(2), vid(3)
        upstream = Upstream()
        upstream.playlist = [b, c]  # A absent from the read
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 3,
                        "complete": True,
                        "video_ids": [a, b, c],
                        "plan_slots": [a, b, c],
                        "unsure": [0],
                        "expected_min": 2,
                    }
                },
                f,
            )

        def rematched(chunk, workers=8):
            order = [b, a, c]
            return [
                {
                    "ok": True,
                    "query": (t or {}).get("title", ""),
                    "videoId": order[int(re.match(r"Track (\d+)$", t["title"]).group(1)) - 1],
                }
                for t in chunk
            ]

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "fetch_spotify_tracks", fake_fetch(tracks_for(3))),
            mock.patch.object(backend, "yt_search_batch", rematched),
        ):
            rid = backend.run_begin("", "")
            backend._transfer_thread(SPOTIFY_URL, COOKIE, "", "PRIVATE", rid)
        snap = backend.run_snapshot()

        assert upstream.sends == [], "a song whose write was unknown was sent again after a rematch"
        assert snap["state"] == "gaveup", snap
        assert "outcome is unknown" in snap["reason"]
        assert snap["counts"]["unverified"] == 1, snap["counts"]
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("video_ids") == [b, a, c]
        assert rec.get("unsure") == [1], "the unknown stayed in the old plan's coordinates"

    def test_a_sync_top_up_never_persists_complete_over_an_unknown_copy(self):
        plan = [vid(i) for i in range(1, 6)]
        upstream = Upstream()
        upstream.playlist = list(plan[:4])  # one copy absent, one write unknown
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 5,
                        "complete": True,
                        "video_ids": plan,
                        "plan_slots": plan,
                        "unsure": [4],
                        "expected_min": 4,
                    }
                },
                f,
            )

        with mock.patch("urllib.request.urlopen", upstream):
            out = backend.transfer_create_append(
                COOKIE, "Repair Test", "", plan, "PRIVATE", "SPOTREPAIR"
            )

        assert upstream.sends == [], "the unknown copy was re-sent"
        assert self.created()["SPOTREPAIR"].get("complete") is False, (
            "a run with an unknown copy persisted complete"
        )
        assert out.get("missing") == 1, out

    def test_a_partial_read_never_lets_a_top_up_declare_complete(self):
        plan = [vid(i) for i in range(1, 4)]
        upstream = Upstream()
        upstream.playlist = list(plan)
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 3,
                        "complete": True,
                        "video_ids": plan,
                        "plan_slots": plan,
                        "expected_min": 3,
                    }
                },
                f,
            )

        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "_read_back_retry", return_value=(list(plan), False)),
        ):
            backend.transfer_create_append(COOKIE, "Repair Test", "", plan, "PRIVATE", "SPOTREPAIR")

        assert upstream.sends == []
        assert self.created()["SPOTREPAIR"].get("complete") is False, (
            "a partial read was recorded as a whole playlist"
        )

    def test_two_visible_copies_do_prove_a_repeat_landed(self):
        tracks = tracks_for(4, repeat_of=3)  # 5 rows, rows 3 and 5 are one videoId
        upstream = Upstream(create_keeps_repeats=True)
        snap = self.transfer(upstream, tracks)

        assert snap["state"] == "done", snap
        assert snap["counts"]["added"] == 5, snap["counts"]
        assert snap["counts"]["unverified"] == 0, snap["counts"]
        assert upstream.playlist.count(vid(3)) == 2
        assert upstream.sends == [], "a copy the read proved was sent again"
        assert self.created()["SPOTREPAIR"]["complete"] is True

    def test_the_write_ahead_persists_the_multiplicity_it_queues(self):
        a = vid(1)
        assert backend._write_ahead("SPOTREPAIR", [0, 1], 0, plan=[a, a])
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("inflight") == [0, 1]
        assert (rec.get("inflight_need") or {}).get(a) == 2, (
            "the write-ahead queued copies without their multiplicity"
        )
        _floor, frozen, ids, need = backend._persisted_unknown(rec, [a, a])
        assert ids == {a}
        assert backend._unresolved_ids(ids, [a, a], need=need) == set(), (
            "a read holding every copy could not clear the unknown"
        )
        assert frozen == {0, 1}

    def test_a_crashed_slices_copy_clears_when_a_read_shows_every_copy(self):
        a = vid(1)
        upstream = Upstream(accept_repeats=True)
        upstream.playlist = [a, a]
        backend._write_ahead("SPOTREPAIR", [0, 1], 0, plan=[a, a])
        backend._persist_fields(
            "SPOTREPAIR",
            yt_id=PLID,
            url="https://example.invalid/p",
            title="Repair Test",
            expected=2,
        )
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend.transfer_create_append(
                COOKIE, "Repair Test", "", [a, a], "PRIVATE", "SPOTREPAIR"
            )

        assert upstream.sends == [], "a copy the read proved was sent again"
        assert out.get("unsure") == [], out.get("unsure")
        assert out.get("added") == 2, out
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("complete") is True, "a proven run left the record incomplete"
        assert (rec.get("unsure_ids") or []) == []

    def test_a_done_run_never_leaves_its_record_calling_a_copy_unknown(self):
        a = vid(1)
        upstream = Upstream(accept_repeats=True)
        upstream.playlist = [a, a]
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(
                PLID,
                COOKIE,
                [a, a],
                spotify_id="SPOTREPAIR",
                title="Repair Test",
                url="https://example.invalid/p",
                unsure=[1],
            )

        assert out["state"] == "done", out
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("complete") is True, (
            "the run said done while its record said a copy was unknown"
        )
        assert (rec.get("unsure_ids") or []) == []

    def test_a_done_run_refuses_when_the_doubt_cannot_be_answered(self):
        a = vid(1)
        upstream = Upstream(accept_repeats=True)
        upstream.playlist = [a]  # one copy seen, two in doubt
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(
                PLID,
                COOKIE,
                [a, a],
                spotify_id="SPOTREPAIR",
                title="Repair Test",
                url="https://example.invalid/p",
                unsure=[1],
            )

        assert out["state"] == "gaveup", out
        assert a in out["residual"]
        assert self.created()["SPOTREPAIR"].get("complete") is False

    def test_a_write_ahead_that_cannot_be_saved_sends_nothing(self):
        tracks = tracks_for(55)
        upstream = Upstream()
        real_save = backend.save_created

        def refuse_write_ahead(d):
            rec = (d or {}).get("SPOTREPAIR") or {}
            if rec.get("inflight"):
                return False  # the write-ahead of a slice cannot be saved
            return real_save(d)

        with mock.patch.object(backend, "save_created", refuse_write_ahead):
            snap = self.transfer(upstream, tracks)

        assert upstream.sends == [], "the run appended without a durable resume record"
        assert snap["phase"] == "failed", snap
        assert "resume record" in snap["error"]
        assert snap["counts"]["unverified"] == 5, snap["counts"]

    def test_a_top_up_honours_an_unknown_write_from_the_record(self):
        plan = [vid(i) for i in range(1, 7)]
        upstream = Upstream()
        upstream.playlist = list(plan[:5])  # copy 6 absent
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 6,
                        "complete": True,
                        "video_ids": plan,
                        "plan_slots": plan,
                        "inflight": [5],
                        "expected_min": 5,
                    }
                },
                f,
            )
        snap = self.transfer(upstream, tracks_for(6))

        assert upstream.sends == [], "a top-up re-sent a copy whose write was unknown"
        assert snap["state"] == "gaveup", snap
        assert "outcome is unknown" in snap["reason"]
        assert snap["counts"]["unverified"] == 1, snap["counts"]
        assert self.created()["SPOTREPAIR"]["complete"] is False

    def test_a_new_slice_never_erases_an_earlier_write_ahead(self):
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "complete": False,
                    }
                },
                f,
            )

        assert backend._write_ahead("SPOTREPAIR", [3], 1)
        assert self.created()["SPOTREPAIR"]["inflight"] == [3]
        with mock.patch.object(backend, "save_created", return_value=False):
            backend._note_outcomes("SPOTREPAIR", [3], [3], 1)
        backend._write_ahead("SPOTREPAIR", [7], 2)

        rec = self.created()["SPOTREPAIR"]
        assert rec["inflight"] == [3, 7], "a new write-ahead erased the queue the failed note left"
        backend._note_outcomes("SPOTREPAIR", [7], [7], 3)
        rec = self.created()["SPOTREPAIR"]
        assert rec["inflight"] == [3]
        assert rec["unsure"] == [7]
        assert rec["expected_min"] == 3

    def test_the_created_floor_is_on_disk_before_the_first_read_back(self):
        upstream = Upstream(browse_broken=True)  # the create works, every read fails
        snap = self.transfer(upstream, tracks_for(60))

        assert snap["phase"] == "failed", snap.get("error")
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("expected_min") == 50, "the inline floor was not recorded at create time"
        assert rec.get("complete") is False

    def test_an_unknown_write_freezes_every_copy_of_that_song(self):
        a = vid(1)
        upstream = Upstream(accept_repeats=True)
        upstream.playlist = []  # both copies absent from the read
        with mock.patch("urllib.request.urlopen", upstream):
            out = backend._converge(PLID, COOKIE, [a, a], unsure=[1])

        assert upstream.sends == [], "another copy of a song with an unknown write was sent"
        assert out["state"] == "gaveup", out
        assert out["residual"] == [a, a]

    def test_a_later_write_never_lowers_the_persisted_floor(self):
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "complete": False,
                        "expected_min": 50,
                        "unsure": [3],
                    }
                },
                f,
            )

        backend._persist_progress(
            "SPOTREPAIR",
            PLID,
            "https://example.invalid/p",
            "Repair Test",
            6,
            state="repairing",
            attempt=1,
            expected_min=2,
            unsure=[],
        )
        rec = self.created()["SPOTREPAIR"]
        assert rec["expected_min"] == 50, "a stale floor was written back"
        assert rec["unsure"] == [3], "a persisted unknown was dropped"

    def test_every_slice_is_written_ahead_before_it_is_sent(self):
        tracks = tracks_for(55)
        upstream = Upstream()
        seen = []
        real_rec = backend.load_created

        def watch():
            rec = (real_rec() or {}).get("SPOTREPAIR") or {}
            seen.append((list(rec.get("inflight") or []), int(rec.get("expected_min") or 0)))
            return real_rec()

        with mock.patch.object(backend, "load_created", watch):
            snap = self.transfer(upstream, tracks)

        assert snap["phase"] == "done", snap.get("error")
        assert ([50, 51, 52, 53, 54], 50) in seen, seen
        rec = self.created()["SPOTREPAIR"]
        assert rec.get("inflight") == [], "the write-ahead list was never cleared"
        assert rec.get("expected_min") == 55
        assert rec.get("unsure") == []

    def test_a_resume_does_not_resend_a_copy_whose_write_was_unknown(self):
        for field in ("unsure", "inflight"):
            with self.subTest(field=field):
                upstream = Upstream()
                upstream.playlist = [vid(i) for i in range(1, 6)]  # copy 6 is absent
                with open(backend.CREATEDF, "w", encoding="utf-8") as f:
                    json.dump(
                        {
                            "SPOTREPAIR": {
                                "record_version": backend.RECORD_VERSION,
                                "yt_id": PLID,
                                "url": "https://example.invalid/p",
                                "title": "Repair Test",
                                "expected": 6,
                                "complete": False,
                                "state": "verifying",
                                "attempt": 0,
                                "next_run_at": 0,
                                "video_ids": [vid(i) for i in range(1, 7)],
                                "plan_slots": [vid(i) for i in range(1, 7)],
                                "pending": [],
                                field: [5],
                            }
                        },
                        f,
                    )
                snap = self.transfer(upstream, tracks_for(6))

                assert upstream.appends == [], f"a resume re-sent a copy whose write was {field}"
                assert snap["state"] == "gaveup", snap
                assert snap["counts"]["unverified"] == 1, snap["counts"]
                assert snap["residual"] == [vid(6)]
                assert "outcome is unknown" in snap["reason"]
                assert self.created()["SPOTREPAIR"]["complete"] is False

    def test_a_resume_restores_the_accepted_floor(self):
        upstream = Upstream()
        upstream.playlist = [vid(i) for i in range(1, 6)]  # holds 5, floor says 6
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 6,
                        "complete": False,
                        "state": "verifying",
                        "attempt": 0,
                        "next_run_at": 0,
                        "video_ids": [vid(i) for i in range(1, 7)],
                        "plan_slots": [vid(i) for i in range(1, 7)],
                        "pending": [],
                        "expected_min": 6,
                    }
                },
                f,
            )
        snap = self.transfer(upstream, tracks_for(6))

        assert upstream.appends == [], "a resume appended off a read below the floor it inherited"
        assert snap["state"] == "gaveup", snap
        assert self.waits, "the run did not stand by on the short read"
        assert self.waits[0]["snap"]["reason"] == "read incomplete"

    def test_a_resume_without_a_floor_still_repairs_what_is_missing(self):
        upstream = Upstream()
        upstream.playlist = [vid(i) for i in range(1, 6)]
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(
                {
                    "SPOTREPAIR": {
                        "record_version": backend.RECORD_VERSION,
                        "yt_id": PLID,
                        "url": "https://example.invalid/p",
                        "title": "Repair Test",
                        "expected": 6,
                        "complete": False,
                        "state": "verifying",
                        "attempt": 0,
                        "next_run_at": 0,
                        "video_ids": [vid(i) for i in range(1, 7)],
                        "plan_slots": [vid(i) for i in range(1, 7)],
                        "pending": [],
                    }
                },
                f,
            )
        snap = self.transfer(upstream, tracks_for(6))

        assert upstream.appends == [vid(6)]
        assert snap["state"] == "done", snap
        assert snap["counts"]["added"] == 6, snap["counts"]

    def test_a_token_complete_read_below_the_minimum_is_not_complete(self):
        upstream = Upstream()
        upstream.playlist = [f"A{i:010d}" for i in range(3)]
        with mock.patch("urllib.request.urlopen", upstream):
            entries, complete = backend._read_back_retry(PLID, COOKIE, tries=2, minimum=5)
        assert entries == [f"A{i:010d}" for i in range(3)]
        assert not complete, "a read below the expected minimum called itself complete"
        upstream.reads = 0
        with mock.patch("urllib.request.urlopen", upstream):
            entries, complete = backend._read_back_retry(PLID, COOKIE, tries=2, minimum=0)
        assert complete, "an unknown minimum was treated as a short read"

    def test_a_repair_read_shorter_than_the_last_one_is_incomplete(self):
        scripted = [[vid(1), vid(2), vid(3), vid(4)], [vid(1), vid(2), vid(3)]]
        calls = []

        def reader(plid, cookie):
            calls.append(plid)
            entries = scripted[min(len(calls) - 1, len(scripted) - 1)]
            return {"entries": list(entries), "complete": True, "why": ""}

        upstream = Upstream()
        self.upstream = upstream
        with (
            mock.patch("urllib.request.urlopen", upstream),
            mock.patch.object(backend, "yt_playlist_read", reader),
        ):
            backend._converge(PLID, COOKIE, [vid(i) for i in range(1, 6)])

        assert self.waits, "a read that shrank was trusted"
        assert self.waits[0]["snap"]["reason"] == "read incomplete"
        assert self.waits[0]["appends"] == [vid(5)], "one send for the absent copy"
        assert len(scripted) >= 2

    def test_a_sent_row_is_pending_until_a_completed_read_confirms_it(self):
        tracks = tracks_for(60)
        upstream = Upstream(drop={vid(60)})  # accepted, never stored
        snap = self.transfer(upstream, tracks)

        assert self.waits, "the run never stood by"
        stood = self.waits[0]["snap"]
        rows = stood["rows"]
        landed = [r for r in rows if r["state"] == "landed"]
        pending = [r for r in rows if r["state"] in ("pending", "appending")]
        assert rows[-1]["state"] == "pending", (
            "an accepted add was marked landed before any read proved it"
        )
        assert pending, "no row was waiting on a read-back"
        assert stood["counts"]["added"] == len(landed), stood["counts"]
        assert stood["counts"]["pending"] == len(pending), stood["counts"]
        assert stood["counts"]["unverified"] == 0, stood["counts"]
        assert stood["landed"] == len(landed)
        assert snap["rows"][-1]["state"] != "landed"
        assert snap["landed"] == 59

    def test_retry_now_only_cuts_short_a_standby(self):
        backend.run_set(state="done", next_attempt_at=0.0)
        assert not backend.run_retry_now()
        backend.run_set(state="standby", next_attempt_at=time.time() + 600)
        assert backend.run_retry_now()
        assert backend.RUN["next_attempt_at"] < time.time() + 600
        assert backend.RUN["reason"] == "retry now"
        backend.RUN_WAKE.clear()


if __name__ == "__main__":
    unittest.main(verbosity=2)
