#!/usr/bin/env python3
import json
import os
import shutil
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)

import backend  # noqa: E402

DESKTOP_NAME = "music.youtube.com_cookies.txt"

HEADER = "SID=abc123def456; HSID=def456ghi789; SSID=ghi789jkl012; APISID=jkl012mno345; SAPISID=AbCdEfGhIjKlMnOp"
SP_HEADER = "sp_dc=SpOtIfYdC1234567890; sp_key=SpOtIfYk1234567890"

NETSCAPE = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tAbCdEfGhIjKlMnOp",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)

OLD_NETSCAPE = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tOldOldOldOldOld1",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)

NEW_NETSCAPE = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tNewNewNewNewNew2",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)

HTTPONLY = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        "#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\tHtTpOnLyOnLy1234",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)

EXPIRED = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".youtube.com\tTRUE\t/\tTRUE\t1600000000\tSAPISID\tExpExpExpExpExp12",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)

JUNK = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\t<paste the real value here>",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)

HTML = "<!doctype html><html><body><p>SAPISID=AbCdEfGhIjKlMnOp</p></body></html>"
JSON_BLOB = '{"SAPISID": "AbCdEfGhIjKlMnOp", "PREF": "tz=UTC"}'
NOTES = "my cookie notes\nfoo=bar\n"


def api(path, body=None):
    srv = backend.ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    try:
        url = f"http://127.0.0.1:{srv.server_address[1]:d}{path}"
        req = urllib.request.Request(
            url,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Content-Type": "application/json"},
            method="GET" if body is None else "POST",
        )
        try:
            with urllib.request.urlopen(req, timeout=10) as r:
                return r.status, json.loads(r.read().decode())
        except urllib.error.HTTPError as e:
            with e:
                return e.code, json.loads(e.read().decode())
    finally:
        srv.shutdown()
        srv.server_close()


class LockProbe:
    def __init__(self, real):
        self.real = real
        self.cv = threading.Condition(threading.Lock())
        self.arrived = []  # tids that called the gate, in call order
        self.inside = []  # tids currently inside the section, entry order, repeats for a re-entrant hold
        self.acquired = []  # tids, in the order the lock was granted
        self.released = []  # tids, in the order the section was left
        self.overlap = []  # (holder, intruder) pairs: a second thread got in while one was inside

    def __enter__(self):
        tid = threading.get_ident()
        with self.cv:
            self.arrived.append(tid)
            self.cv.notify_all()
        self.real.__enter__()
        with self.cv:
            others = [t for t in self.inside if t != tid]  # a re-entrant hold is the same thread
            if others:
                self.overlap.append((others[0], tid))
            self.inside.append(tid)
            self.acquired.append(tid)
        return self

    def __exit__(self, *exc):
        tid = threading.get_ident()
        with self.cv:
            if tid in self.inside:
                self.inside.remove(tid)  # one occurrence: a re-entrant hold leaves one level
            self.released.append(tid)
            self.cv.notify_all()
        return self.real.__exit__(*exc)

    def wait_arrival(self, not_tid, timeout=10):
        deadline = time.time() + timeout
        with self.cv:
            while not [t for t in self.arrived if t != not_tid]:
                left = deadline - time.time()
                if left <= 0:
                    return False
                self.cv.wait(left)
            return True

    def inside_now(self):
        with self.cv:
            return list(self.inside)


class CookieTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="sp2yt-cookie-")
        self.watch = os.path.join(self.tmp, "watch")
        os.makedirs(self.watch)
        self._saved = {
            k: getattr(backend, k) for k in ("VAULTF", "WATCHF", "COOKIEF", "LOGF", "cookie_dirs")
        }
        backend.VAULTF = os.path.join(self.tmp, "vault.json")
        backend.WATCHF = os.path.join(self.tmp, "watch.json")
        backend.COOKIEF = os.path.join(self.tmp, "cookie_state.json")
        backend.LOGF = os.path.join(self.tmp, "server.log")
        backend.cookie_dirs = lambda: [self.watch]

    def tearDown(self):
        for k, v in self._saved.items():
            setattr(backend, k, v)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def write(self, name, text, mtime=None):
        p = os.path.join(self.watch, name)
        with open(p, "w", encoding="utf-8", newline="") as f:
            f.write(text)
        if mtime is not None:
            os.utime(p, (mtime, mtime))
        return p

    def probe_lock(self):
        real = backend._COOKIE_LOCK
        probe = LockProbe(real)
        backend._COOKIE_LOCK = probe
        self.addCleanup(lambda: setattr(backend, "_COOKIE_LOCK", real))
        return probe

    def assert_shared_lock_held(self, probe, msg):
        got = probe.real.acquire(blocking=False)
        if got:
            probe.real.release()
        assert not got, msg

    def test_desktop_export_filename_is_a_yt_cookie(self):
        assert backend.cookie_site(NETSCAPE, DESKTOP_NAME) == "yt"
        shp = backend.cookie_shape(NETSCAPE, "yt")
        assert shp["ok"], shp
        assert shp["state"] == "valid"
        assert shp["expires_at"] == 0

    def test_header_paste_is_valid_and_never_expired(self):
        assert backend.cookie_site(HEADER) == "yt"
        shp = backend.cookie_shape(HEADER, "yt")
        assert shp["state"] == "valid"
        assert shp["expires_at"] == 0

    def test_text_file_without_marker_is_junk_even_with_the_right_name(self):
        assert backend.cookie_site(NOTES) == ""
        shp = backend.cookie_shape(NOTES, "yt")
        assert shp["state"] == "junk"
        assert backend.cookie_shape(NOTES, "yt")["state"] == "junk"

    def test_a_filename_alone_never_makes_junk_valid(self):
        assert backend.cookie_site(NOTES, DESKTOP_NAME) == "yt"
        assert backend.cookie_shape(NOTES, "yt")["state"] == "junk"

    def test_html_and_json_exports_are_junk(self):
        assert backend.cookie_shape(HTML, "yt")["state"] == "junk"
        assert backend.cookie_shape(JSON_BLOB, "yt")["state"] == "junk"

    def test_expired_netscape_auth_cookie_is_expired_and_not_adopted(self):
        shp = backend.cookie_shape(EXPIRED, "yt")
        assert shp["state"] == "expired"
        assert shp["expires_at"] == 1600000000
        self.write(DESKTOP_NAME, EXPIRED)
        v = backend.vault_load()
        assert v["yt_cookie"] == ""
        assert v["state"]["yt"] == "none"

    def test_httponly_netscape_line_survives_normalize(self):
        norm = backend.normalize_cookie(HTTPONLY)
        assert "SAPISID=HtTpOnLyOnLy1234" in norm
        assert backend.cookie_site(HTTPONLY) == "yt"
        assert backend.cookie_shape(HTTPONLY, "yt")["state"] == "valid"

    def test_only_a_newer_file_is_adopted(self):
        old = self.write(DESKTOP_NAME, OLD_NETSCAPE, mtime=time.time() - 3600)
        v = backend.vault_load()
        assert v["yt_cookie"] == backend.normalize_cookie(OLD_NETSCAPE)
        assert v["state"]["yt"] == "unverified"
        assert v["meta"]["yt"]["source"] == "extra"
        assert v["refreshed"] == ["yt:" + DESKTOP_NAME]

        assert backend.vault_save("yt", HEADER, source="manual")["ok"]
        v = backend.vault_load()
        assert v["yt_cookie"] == backend.normalize_cookie(HEADER), (
            "an older disk file overwrote a newer manual latch"
        )

        self.write("yt-new.txt", NEW_NETSCAPE, mtime=time.time() + 120)
        v = backend.vault_load()
        assert v["yt_cookie"] == backend.normalize_cookie(NEW_NETSCAPE)
        assert "yt:yt-new.txt" in v["refreshed"]
        assert os.path.getmtime(old) > 0

    def test_rejected_files_are_ignored_not_best(self):
        self.write(DESKTOP_NAME, JUNK, mtime=time.time())
        self.write("yt-old.txt", EXPIRED, mtime=time.time() - 60)
        scan = backend.scan_disk_cookies()
        assert "yt" not in scan["best"]
        states = sorted(i["state"] for i in scan["ignored"])
        assert states == ["expired", "junk"]
        names = sorted(i["name"] for i in scan["ignored"])
        assert names == [DESKTOP_NAME, "yt-old.txt"]
        assert scan["dirs"] == [self.watch]

    def test_vault_save_writes_nothing_for_junk_or_empty(self):
        r = backend.vault_save("yt", NOTES)
        assert not r["ok"]
        assert r["state"] == "junk"
        assert not os.path.exists(backend.VAULTF)
        r = backend.vault_save("yt", "")
        assert not r["ok"]
        assert r["state"] == "empty"
        assert backend.vault_load()["yt_cookie"] == ""

    def test_check_rejects_only_the_value_that_failed(self):
        real = backend.check_yt_cookie
        try:
            assert backend.vault_save("yt", HEADER)["ok"]
            backend.check_yt_cookie = lambda _c: {
                "ok": False,
                "msg": "expired - export a fresh cookie",
            }
            r = backend.cookie_check("yt", backend.normalize_cookie(HEADER))
            assert r["state"] == "expired"
            assert backend.vault_load()["yt_cookie"] == ""

            backend.check_yt_cookie = lambda _c: {
                "ok": False,
                "msg": "could not reach music.youtube.com",
            }
            assert backend.vault_save("yt", HEADER)["ok"]
            r = backend.cookie_check("yt", backend.normalize_cookie(HEADER))
            assert r["state"] == "network"
            assert "your file is saved" in r["msg"]
            assert backend.vault_load()["yt_cookie"] == backend.normalize_cookie(HEADER)

            backend.check_yt_cookie = lambda _c: {
                "ok": False,
                "msg": "expired - export a fresh cookie",
            }
            r = backend.cookie_check("yt", OLD_NETSCAPE)
            assert r["state"] == "expired"
            assert backend.vault_load()["yt_cookie"] == backend.normalize_cookie(HEADER), (
                "a posted value removed the cookie that was stored"
            )
        finally:
            backend.check_yt_cookie = real

    def test_a_connected_verdict_never_survives_a_different_cookie(self):
        real = backend.check_yt_cookie
        try:
            assert backend.vault_save("yt", OLD_NETSCAPE)["ok"]
            backend.check_yt_cookie = lambda _c: {"ok": True, "msg": ""}
            assert (
                backend.cookie_check("yt", backend.normalize_cookie(OLD_NETSCAPE))["state"]
                == "connected"
            )
            assert backend.vault_load()["state"]["yt"] == "connected"

            self.write("yt-new.txt", NEW_NETSCAPE, mtime=time.time() + 120)
            v = backend.vault_load()
            assert v["yt_cookie"] == backend.normalize_cookie(NEW_NETSCAPE)
            assert v["state"]["yt"] == "unverified", (
                "a connected verdict was carried onto a different cookie"
            )
            assert backend.cookies_state()["yt"]["state"] == "unverified"

            assert (
                backend.cookie_check("yt", backend.normalize_cookie(NEW_NETSCAPE))["state"]
                == "connected"
            )
            assert backend.vault_load()["state"]["yt"] == "connected"
        finally:
            backend.check_yt_cookie = real

    def test_remove_stays_removed_until_an_explicit_use(self):
        self.write(DESKTOP_NAME, NETSCAPE, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"] == backend.normalize_cookie(NETSCAPE)
        backend.vault_remove("yt")
        v = backend.vault_load()
        assert v["yt_cookie"] == "", "a removed cookie came back from the disk file"
        assert v["state"]["yt"] == "none"
        body = backend.cookies_state()
        assert not body["yt"]["has"]
        assert body["yt"]["state"] == "none"
        assert body["yt"]["msg"] == "Not connected yet"
        assert body["detected"]["yt"] is not None, (
            "the file is still there - the user must be able to pick it"
        )

        code, used = api("/api/cookies/use", {"site": "yt"})
        assert code == 200, used
        assert used["file"] == DESKTOP_NAME
        v = backend.vault_load()
        assert v["yt_cookie"] == backend.normalize_cookie(NETSCAPE)
        assert v["state"]["yt"] == "unverified"

    def test_an_expired_paste_is_rejected_and_the_working_cookie_survives(self):
        assert backend.vault_save("yt", HEADER)["ok"]
        before = backend.vault_load()["yt_cookie"]
        r = backend.vault_save("yt", EXPIRED)
        assert not r["ok"]
        assert r["state"] == "expired"
        assert r["msg"]
        assert backend.vault_load()["yt_cookie"] == before, (
            "an expired paste replaced the stored working cookie"
        )

        code, body = api("/api/latch", {"yt_cookie": EXPIRED})
        assert code == 400, body
        assert not body["ok"]
        assert body["state"] == "expired"
        assert backend.vault_load()["yt_cookie"] == before

    def test_check_cannot_resurrect_a_removed_cookie(self):
        self.write(DESKTOP_NAME, NETSCAPE, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"]
        assert api("/api/cookies/remove", {"site": "yt"})[0] == 200

        real, calls = backend.check_yt_cookie, []
        backend.check_yt_cookie = lambda c: calls.append(c) or {"ok": True, "msg": ""}
        try:
            code, r = api("/api/cookies/check", {"site": "yt"})
        finally:
            backend.check_yt_cookie = real
        assert code == 200, r
        assert not r["ok"]
        assert r["state"] == "none"
        assert r["msg"] == "Not connected yet"
        assert calls == [], "a removed file was checked and could have been latched again"
        assert backend.vault_load()["yt_cookie"] == ""
        body = api("/api/cookies")[1]
        assert not body["yt"]["has"]
        assert body["yt"]["state"] == "none"

    def test_latch_reports_the_spotify_verdict_and_never_calls_junk_saved(self):
        backend.HISTORY.clear()
        code, body = api("/api/latch", {"spotify_cookie": NOTES, "yt_cookie": HEADER})
        assert code == 400, body
        assert not body["ok"]
        assert not body["sp"]["ok"]
        assert body["sp"]["state"] == "junk"
        assert body["sp"]["msg"]
        assert not [ev for ev in backend.HISTORY if "cookies latched" in ev], (
            "a junk Spotify paste was logged as latched"
        )
        assert backend.vault_load()["yt_cookie"] == backend.normalize_cookie(HEADER), (
            "the yt path is unchanged: a valid yt cookie is still saved"
        )

        code, body = api("/api/latch", {"spotify_cookie": SP_HEADER})
        assert code == 200, body
        assert body["ok"]
        assert body["sp"]["ok"]
        assert body["sp"]["state"] == "unverified"
        assert backend.vault_load()["sp_cookie"] == backend.normalize_cookie(SP_HEADER)

    def test_remove_is_idempotent_and_keeps_its_block(self):
        self.write(DESKTOP_NAME, NETSCAPE, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"]
        assert api("/api/cookies/remove", {"site": "yt"})[0] == 200
        first = dict(backend.cookie_states()["yt"])
        assert first["state"] == "removed"
        assert first["hash"] == backend.cookie_hash(NETSCAPE)
        assert api("/api/cookies/remove", {"site": "yt"})[0] == 200
        assert backend.cookie_states()["yt"]["hash"] == first["hash"], (
            "a second remove forgot which value was removed"
        )
        body = api("/api/cookies")[1]
        assert body["yt"]["state"] == "none"
        assert not body["yt"]["has"]
        assert backend.vault_load()["yt_cookie"] == ""

    def test_a_verdict_is_only_shown_for_the_value_it_describes(self):
        real = backend.check_yt_cookie
        try:
            assert backend.vault_save("yt", OLD_NETSCAPE)["ok"]
            assert backend.vault_load()["state"]["yt"] == "unverified"
            backend.check_yt_cookie = lambda _c: {"ok": True, "msg": ""}
            probe = backend.cookie_check("yt", backend.normalize_cookie(NEW_NETSCAPE))
            assert probe["state"] == "connected", (
                "the probe's verdict must still come back to its caller"
            )
        finally:
            backend.check_yt_cookie = real
        v = backend.vault_load()
        assert v["yt_cookie"] == backend.normalize_cookie(OLD_NETSCAPE), (
            "a probe replaced the stored value"
        )
        assert v["state"]["yt"] == "unverified", "a probe's verdict was shown for the stored value"
        body = api("/api/cookies")[1]
        assert body["yt"]["has"]
        assert body["yt"]["state"] == "unverified"
        assert (backend.cookie_states().get("yt") or {}).get("state") == "unverified", (
            "a probe overwrote the stored verdict"
        )

        backend._cookie_state_set("yt", "connected", "ok", "manual", NEW_NETSCAPE)
        assert backend.vault_load()["state"]["yt"] == "unverified"
        body = api("/api/cookies")[1]
        assert body["yt"]["state"] == "unverified"
        assert body["yt"]["checked_at"] == 0, "a foreign record's checked_at was reported"

    def test_an_empty_yt_key_is_rejected_and_writes_nothing(self):
        code, body = api("/api/latch", {"yt_cookie": "", "spotify_cookie": SP_HEADER})
        assert code == 400, body
        assert not body["ok"]
        assert body["state"] == "empty"
        assert body["error"] == "missing - upload the cookie file"
        assert backend.cookie_states() == {}, "an empty yt still wrote a verdict"
        assert backend.vault_load()["sp_cookie"] == "", "an empty yt still reached the sp path"

        code, body = api("/api/latch", {"spotify_cookie": SP_HEADER})
        assert code == 200, body
        assert body["ok"]
        assert backend.vault_load()["sp_cookie"] == backend.normalize_cookie(SP_HEADER)

    def test_an_empty_probe_writes_nothing_and_the_removed_record_survives(self):
        self.write(DESKTOP_NAME, NETSCAPE, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"]
        assert api("/api/cookies/remove", {"site": "yt"})[0] == 200
        blocked = dict(backend.cookie_states()["yt"])
        assert blocked["state"] == "removed"
        assert blocked["hash"] == backend.cookie_hash(NETSCAPE)

        code, r = api("/api/check", {"yt_cookie": ""})
        assert code == 200, r
        assert r["ytm"]["state"] == "none"
        assert not r["ytm"]["ok"]

        os.remove(os.path.join(self.watch, DESKTOP_NAME))  # no candidate left to fall back to
        code, r = api("/api/cookies/check", {"site": "yt"})
        assert code == 200, r
        assert r["state"] == "none"
        assert r["msg"] == "Not connected yet"

        assert backend.cookie_states()["yt"] == blocked, "an empty probe rewrote the removed record"
        assert backend.cookie_states()["yt"]["hash"] != backend.cookie_hash(""), (
            "the removed hash was replaced by the hash of nothing"
        )
        assert backend.vault_load()["yt_cookie"] == ""

        self.write(DESKTOP_NAME, NETSCAPE, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"] == "", (
            "an empty probe let the removed file back in"
        )

    def test_a_verdict_never_lands_on_a_record_it_did_not_see(self):
        assert backend.vault_save("yt", HEADER)["ok"]
        started, release = threading.Event(), threading.Event()
        real = backend.check_yt_cookie

        def slow(c):
            started.set()
            release.wait(10)
            return {"ok": True, "msg": ""}

        backend.check_yt_cookie = slow
        out = {}
        try:
            t = threading.Thread(
                target=lambda: out.update(
                    backend.cookie_check("yt", backend.normalize_cookie(HEADER))
                )
            )
            t.start()
            assert started.wait(10), "the check never reached the network stub"
            backend.vault_remove("yt")  # the record changes while the check is in flight
            release.set()
            t.join(10)
        finally:
            backend.check_yt_cookie = real
        assert out.get("state") == "connected", "the verdict must still come back to its caller"
        record = backend.cookie_states()["yt"]
        assert record["state"] == "removed", "an in-flight verdict overwrote the removal"
        assert record["hash"] == backend.cookie_hash(HEADER), "the removed value lost its identity"
        assert backend.vault_load()["yt_cookie"] == ""

        self.write("headers.txt", HEADER, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"] == "", (
            "an in-flight verdict let the removed value back in on the next scan"
        )

    def test_a_named_file_can_be_chosen_even_when_it_is_not_the_newest(self):
        self.write("yt-old.txt", OLD_NETSCAPE, mtime=time.time() - 600)
        self.write("yt-new.txt", NEW_NETSCAPE, mtime=time.time() - 60)
        scan = backend.scan_disk_cookies()
        assert scan["best"]["yt"]["name"] == "yt-new.txt"
        assert [c["name"] for c in scan["all"]["yt"]] == ["yt-new.txt", "yt-old.txt"]

        code, r = api("/api/cookies/use", {"site": "yt", "file": "yt-old.txt"})
        assert code == 200, r
        assert r["file"] == "yt-old.txt"
        assert backend._decode(backend._vault_read(), "yt") == backend.normalize_cookie(
            OLD_NETSCAPE
        ), "the named file was not the one latched"
        body = api("/api/cookies")[1]
        assert backend.vault_load()["yt_cookie"] != backend.normalize_cookie(NEW_NETSCAPE), (
            "a later read swapped the chosen value for the newest file"
        )
        assert body["yt"]["state"] == "unverified"
        assert body["detected"]["yt"]["name"] == "yt-new.txt", "detected must still name the newest"

    def test_a_removal_that_lands_during_the_verdict_write_still_wins(self):
        assert backend.vault_save("yt", HEADER)["ok"]
        probe = self.probe_lock()
        at_barrier, resume, out = threading.Event(), threading.Event(), {}
        real_hook, real = backend._COOKIE_HOOK, backend.check_yt_cookie

        def hook(name):
            if name == "check":
                at_barrier.set()
                assert resume.wait(10), "the test never released the parked check"

        backend._COOKIE_HOOK = hook
        backend.check_yt_cookie = lambda _c: {"ok": True, "msg": ""}
        check = remove = None
        try:
            check = threading.Thread(
                target=lambda: out.update(
                    backend.cookie_check("yt", backend.normalize_cookie(HEADER))
                )
            )
            check.start()
            assert at_barrier.wait(10), "the check never reached its compare-and-write"
            assert probe.inside_now() == [check.ident], (
                "the check's compare-and-write does not hold the shared lock"
            )
            self.assert_shared_lock_held(probe, "the check's critical section holds no lock")
            remove = threading.Thread(target=backend.vault_remove, args=("yt",))
            remove.start()
            assert probe.wait_arrival(check.ident), "the removal never reached the shared lock"
            assert probe.inside_now() == [check.ident], (
                "the removal got inside the check's critical section"
            )
        finally:
            backend._COOKIE_HOOK = real_hook
            backend.check_yt_cookie = real
            resume.set()
            for th in (check, remove):
                if th:
                    th.join(10)
        assert not check.is_alive(), "the check never finished"
        assert not remove.is_alive(), "the removal never finished"
        assert probe.overlap == [], "two threads were inside the critical section at once"
        assert remove.ident in probe.acquired, "the removal never took the shared lock"
        assert probe.released.index(check.ident) < probe.acquired.index(remove.ident), (
            "the removal was let in before the check's write finished"
        )
        assert out.get("state") == "connected", "the verdict must still come back to its caller"
        record = backend.cookie_states()["yt"]
        assert record["state"] == "removed", "a verdict written during a removal overwrote it"
        assert record["hash"] == backend.cookie_hash(HEADER), "the removed value lost its identity"
        assert backend.vault_load()["yt_cookie"] == ""

        self.write("headers.txt", HEADER, mtime=time.time() - 60)
        assert backend.vault_load()["yt_cookie"] == "", (
            "the removed value came back on the next scan"
        )

    def test_a_removal_that_lands_during_a_disk_adoption_still_wins(self):
        assert backend.vault_save("yt", OLD_NETSCAPE)["ok"]
        self.write(DESKTOP_NAME, NETSCAPE, mtime=time.time() + 120)  # newer than the held value
        probe = self.probe_lock()
        at_adopt, resume, out = threading.Event(), threading.Event(), {}
        real_hook = backend._COOKIE_HOOK

        def hook(name):
            if name == "adopt":
                at_adopt.set()
                assert resume.wait(10), "the test never released the parked adoption"

        backend._COOKIE_HOOK = hook
        adopt = remove = None
        try:
            adopt = threading.Thread(target=lambda: out.update(backend.vault_load()))
            adopt.start()
            assert at_adopt.wait(10), "the adoption never reached its write boundary"
            assert probe.inside_now() == [adopt.ident], "the adoption does not hold the shared lock"
            self.assert_shared_lock_held(probe, "the adoption's critical section holds no lock")
            remove = threading.Thread(target=backend.vault_remove, args=("yt",))
            remove.start()
            assert probe.wait_arrival(adopt.ident), "the removal never reached the shared lock"
            assert probe.inside_now() == [adopt.ident], (
                "the removal got inside the adoption's critical section"
            )
        finally:
            backend._COOKIE_HOOK = real_hook
            resume.set()
            for th in (adopt, remove):
                if th:
                    th.join(10)
        assert not adopt.is_alive(), "the adoption never finished"
        assert not remove.is_alive(), "the removal never finished"
        assert probe.overlap == [], "two threads were inside the critical section at once"
        assert remove.ident in probe.acquired, "the removal never took the shared lock"
        assert probe.released.index(adopt.ident) < probe.acquired.index(remove.ident), (
            "the removal was let in before the adoption's write finished"
        )
        record = backend.cookie_states()["yt"]
        assert record["state"] == "removed", "an adoption wrote over a completed removal"
        assert record["hash"] == backend.cookie_hash(NETSCAPE), (
            "the removal did not remember the value it dropped"
        )
        assert backend._decode(backend._vault_read(), "yt") == "", (
            "a removed value stayed in the vault"
        )
        assert backend.vault_load()["yt_cookie"] == "", (
            "the removed file was re-adopted by the next load"
        )
        assert backend.cookies_state()["yt"]["state"] == "none"

    def test_a_removal_that_lands_during_a_save_still_wins(self):
        assert backend.vault_save("yt", OLD_NETSCAPE)["ok"]
        probe = self.probe_lock()
        at_save, resume, out = threading.Event(), threading.Event(), {}
        real_hook = backend._COOKIE_HOOK

        def hook(name):
            if name == "save":
                at_save.set()
                assert resume.wait(10), "the test never released the parked save"

        backend._COOKIE_HOOK = hook
        save = remove = None
        try:
            save = threading.Thread(target=lambda: out.update(backend.vault_save("yt", HEADER)))
            save.start()
            assert at_save.wait(10), "the save never reached its write boundary"
            assert probe.inside_now() == [save.ident], "the save does not hold the shared lock"
            self.assert_shared_lock_held(probe, "the save's critical section holds no lock")
            remove = threading.Thread(target=backend.vault_remove, args=("yt",))
            remove.start()
            assert probe.wait_arrival(save.ident), "the removal never reached the shared lock"
            assert probe.inside_now() == [save.ident], (
                "the removal got inside the save's critical section"
            )
        finally:
            backend._COOKIE_HOOK = real_hook
            resume.set()
            for th in (save, remove):
                if th:
                    th.join(10)
        assert not save.is_alive(), "the save never finished"
        assert not remove.is_alive(), "the removal never finished"
        assert probe.overlap == [], "two threads were inside the critical section at once"
        assert remove.ident in probe.acquired, "the removal never took the shared lock"
        assert probe.released.index(save.ident) < probe.acquired.index(remove.ident), (
            "the removal was let in before the save's write finished"
        )
        assert out.get("ok"), f"the save did not land: {out!r}"
        record = backend.cookie_states()["yt"]
        assert record["state"] == "removed", "a save wrote over a completed removal"
        assert record["hash"] == backend.cookie_hash(HEADER), (
            "the removal did not remember the value it dropped"
        )
        assert backend.vault_load()["yt_cookie"] == "", "a removed value stayed in the vault"

        assert backend.vault_save("yt", OLD_NETSCAPE)["ok"]
        assert backend.vault_load()["yt_cookie"] == backend.normalize_cookie(OLD_NETSCAPE)
        backend.vault_remove("yt")
        assert backend.vault_load()["yt_cookie"] == ""
        assert backend.cookie_states()["yt"]["state"] == "removed"

    def test_a_reset_is_one_critical_section_and_a_concurrent_save_cannot_be_lost(self):
        assert backend.vault_save("yt", OLD_NETSCAPE)["ok"]
        probe = self.probe_lock()
        at_forget, resume, out = threading.Event(), threading.Event(), {}
        real_hook = backend._COOKIE_HOOK

        def hook(name):
            if name == "forget":
                at_forget.set()
                assert resume.wait(10), "the test never released the parked reset"

        backend._COOKIE_HOOK = hook
        forget = save = None
        try:
            forget = threading.Thread(target=backend.vault_forget)
            forget.start()
            assert at_forget.wait(10), "the reset never reached its file deletion"
            assert probe.inside_now() == [forget.ident], (
                "reset does not hold the shared lock across its window"
            )
            self.assert_shared_lock_held(probe, "reset's window holds no lock")
            save = threading.Thread(target=lambda: out.update(backend.vault_save("yt", HEADER)))
            save.start()
            assert probe.wait_arrival(forget.ident), "the save never reached the shared lock"
            assert probe.inside_now() == [forget.ident], (
                "the save got inside the reset's critical section"
            )
        finally:
            backend._COOKIE_HOOK = real_hook
            resume.set()
            for th in (forget, save):
                if th:
                    th.join(10)
        assert not forget.is_alive(), "the reset never finished"
        assert not save.is_alive(), "the save never finished"
        assert probe.overlap == [], "two threads were inside the critical section at once"
        assert out.get("ok"), f"the save did not land after the reset: {out!r}"
        assert backend.vault_load()["yt_cookie"] == backend.normalize_cookie(HEADER), (
            "the save was lost to the reset"
        )
        record = backend.cookie_states()["yt"]
        assert record["state"] == "unverified", "the record did not describe the saved value"
        assert record["hash"] == backend.cookie_hash(HEADER), (
            "vault and record disagree after a reset"
        )

    def test_api_cookies_never_carries_a_value(self):
        assert backend.vault_save("yt", HEADER)["ok"]
        srv = backend.ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
        t = threading.Thread(target=srv.serve_forever, daemon=True)
        t.start()
        try:
            url = f"http://127.0.0.1:{srv.server_address[1]:d}/api/cookies"
            with urllib.request.urlopen(url, timeout=10) as r:
                body = r.read().decode()
        finally:
            srv.shutdown()
            srv.server_close()
        data = json.loads(body)
        assert data["ok"]
        assert data["yt"]["has"]
        assert data["yt"]["state"] == "unverified"
        assert data["yt"]["source"] == "manual"
        assert data["sp"]["state"] == "none"
        assert data["detected"]["yt"] is None
        for secret in ("AbCdEfGhIjKlMnOp", "SAPISID", "yt_cookie", "sp_cookie"):
            assert secret not in body


if __name__ == "__main__":
    unittest.main(verbosity=2)
