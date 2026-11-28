#!/usr/bin/env python3

import http.client
import json
import os
import shutil
import sys
import tempfile
import threading
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

import backend  # noqa: E402

SECRET = "SyntheticGuardValue01"
SYNTH_YT = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\t" + SECRET,
        ".youtube.com\tTRUE\t/\tTRUE\t0\tPREF\ttz=UTC",
    ]
)
SYNTH_SP = "\n".join(
    [
        "# Netscape HTTP Cookie File",
        ".spotify.com\tTRUE\t/\tTRUE\t0\tsp_dc\t" + SECRET,
        ".spotify.com\tTRUE\t/\tTRUE\t0\tsp_key\t" + SECRET,
    ]
)


class GuardCase(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="sp2yt-guard-")
        self.watch = os.path.join(self.tmp, "watch")
        os.makedirs(self.watch)
        self._saved = {
            k: getattr(backend, k)
            for k in ("VAULTF", "WATCHF", "COOKIEF", "LOGF", "CREATEDF", "SETTINGF", "cookie_dirs")
        }
        backend.VAULTF = os.path.join(self.tmp, "cookie_vault.json")
        backend.WATCHF = os.path.join(self.tmp, "cookie_watch.json")
        backend.COOKIEF = os.path.join(self.tmp, "cookie_state.json")
        backend.CREATEDF = os.path.join(self.tmp, "created.json")
        backend.SETTINGF = os.path.join(self.tmp, "settings.json")
        backend.LOGF = os.path.join(self.tmp, "server.log")
        backend.cookie_dirs = lambda: [self.watch]
        backend._BLOCKED.clear()
        self.srv = backend.ThreadingHTTPServer(("127.0.0.1", 0), backend.H)
        self.port = self.srv.server_address[1]
        threading.Thread(target=self.srv.serve_forever, daemon=True).start()

    def tearDown(self):
        self.srv.shutdown()
        self.srv.server_close()
        for k, v in self._saved.items():
            setattr(backend, k, v)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def call(self, method, path, body=None, host=None, origin=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        headers = {}
        data = None
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        if host is not None:
            headers["Host"] = host
        if origin is not None:
            headers["Origin"] = origin
        try:
            conn.request(method, path, body=data, headers=headers)
            r = conn.getresponse()
            raw = r.read().decode()
            return r.status, raw, {k.lower(): v for k, v in r.getheaders()}
        finally:
            conn.close()

    def vault_text(self):
        try:
            with open(backend.VAULTF, encoding="utf-8") as f:
                return f.read()
        except FileNotFoundError:
            return ""

    def write_created(self, rec):
        with open(backend.CREATEDF, "w", encoding="utf-8") as f:
            json.dump(rec, f)

    def read_created(self):
        try:
            with open(backend.CREATEDF, encoding="utf-8") as f:
                return json.load(f)
        except FileNotFoundError:
            return None

    def test_forged_host_is_refused_on_reads_and_writes(self):
        forged = f"attacker.example:{self.port:d}"
        for method, path, body in (
            ("GET", "/api/cookies", None),
            ("GET", "/api/run", None),
            ("GET", "/api/vault", None),
            ("GET", "/health", None),
            ("POST", "/api/latch", {"yt_cookie": SYNTH_YT}),
            ("POST", "/api/reset", {}),
        ):
            status, raw, _ = self.call(method, path, body, host=forged)
            assert status == 403, f"{method} {path} answered {status:d}"
            assert not json.loads(raw)["ok"], f"{method} {path} looked successful"
        assert self.vault_text() == "", "a refused write still reached the vault"

    def test_rebinding_name_that_resolves_to_loopback_is_refused(self):
        for host in (
            f"127.0.0.1.nip.io:{self.port:d}",
            f"localhost.attacker.example:{self.port:d}",
            f"0.0.0.0:{self.port:d}",
            "attacker.example",
        ):
            status, _, _ = self.call("GET", "/api/cookies", host=host)
            assert status == 403, host + " was accepted"

    def test_cross_origin_write_is_refused(self):
        for origin in (
            "https://attacker.example",
            "http://127.0.0.1.evil.example",
            "null",
            "http://127.0.0.1",  # port 80 is not this server
            "http://localhost:9999",
        ):  # some other local server
            status, _raw, _ = self.call(
                "POST", "/api/latch", {"yt_cookie": SYNTH_YT}, origin=origin
            )
            assert status == 403, origin + " was accepted"
        assert self.vault_text() == "", "a refused write still reached the vault"

    def test_same_origin_write_is_accepted(self):
        for host in (f"127.0.0.1:{self.port:d}", f"localhost:{self.port:d}"):
            origin_host = host.split(":")[0]
            status, raw, _ = self.call(
                "POST",
                "/api/latch",
                {"yt_cookie": SYNTH_YT},
                host=host,
                origin=f"http://{origin_host}:{self.port:d}",
            )
            assert status == 200, raw
            assert json.loads(raw)["ok"]

    def test_no_origin_caller_is_allowed(self):
        status, raw, _ = self.call("POST", "/api/latch", {"yt_cookie": SYNTH_YT})
        assert status == 200, raw
        assert json.loads(raw)["ok"]

    def test_health_and_page_stay_readable_for_the_shell_and_the_build(self):
        status, raw, _ = self.call("GET", "/health")
        assert status == 200, raw
        assert json.loads(raw)["ok"]
        status, raw, headers = self.call("GET", "/")
        assert status == 200
        assert "text/html" in headers["content-type"]

    def test_vault_route_returns_flags_not_values(self):
        assert (
            self.call("POST", "/api/latch", {"yt_cookie": SYNTH_YT, "spotify_cookie": SYNTH_SP})[0]
            == 200
        )
        blob = json.loads(self.vault_text())
        status, raw, _ = self.call("POST", "/api/vault", {})
        assert status == 200, raw
        body = json.loads(raw)
        assert body["ok"]
        assert body["has_yt"]
        assert body["has_sp"]
        assert body["yt_len"] > 0
        assert body["sp_len"] > 0
        for leak in (SECRET, "cookie", blob["yt"], blob["sp"]):
            assert leak not in raw, "the vault route published a value"
        assert "yt_cookie" not in body
        assert "sp_cookie" not in body

    def test_no_cors_grant_is_ever_answered(self):
        for method in ("OPTIONS", "HEAD"):
            _, _, headers = self.call(method, "/api/latch")
            assert "access-control-allow-origin" not in headers
            assert "access-control-allow-methods" not in headers

    def test_reset_reports_a_record_it_could_not_rewrite(self):
        self.write_created({"sid-1": {"yt_id": "PLone", "complete": False}})
        os.makedirs(backend.CREATEDF + ".tmp")  # the atomic write cannot land
        status, raw, _ = self.call("POST", "/api/reset", {"spotify_id": "sid-1"})
        assert status == 500, raw
        body = json.loads(raw)
        assert not body["ok"], "a failed reset was reported as success"
        assert body.get("reset_partial") is True, (
            "the page keys on reset_partial; this 500 did not carry it"
        )
        assert "sid-1" in self.read_created(), "the record was lost by its own failure"
        self.assert_says_record_survived(body["error"])

    def test_reset_reports_a_record_it_could_not_remove(self):
        os.makedirs(backend.CREATEDF)
        status, raw, _ = self.call("POST", "/api/reset", {})
        assert status == 500, raw
        body = json.loads(raw)
        assert not body["ok"], "a failed reset was reported as success"
        assert body.get("reset_partial") is True, (
            "the page keys on reset_partial; this 500 did not carry it"
        )
        self.assert_says_record_survived(body["error"])

    def assert_says_record_survived(self, error):
        assert "could not be cleared" in error
        assert "may still be used" in error
        assert "resum" not in error.lower(), "a reset failure promised a resume"

    def test_reset_still_clears_a_record_it_can(self):
        self.write_created(
            {
                "sid-1": {"yt_id": "PLone", "complete": False},
                "sid-2": {"yt_id": "PLtwo", "complete": False},
            }
        )
        status, raw, _ = self.call("POST", "/api/reset", {"spotify_id": "sid-1"})
        assert status == 200, raw
        assert "reset_partial" not in json.loads(raw), (
            "a completed reset carried a partial-reset verdict"
        )
        assert list(self.read_created()) == ["sid-2"]
        status, raw, _ = self.call("POST", "/api/reset", {})
        assert status == 200, raw
        assert "reset_partial" not in json.loads(raw), (
            "a completed reset carried a partial-reset verdict"
        )
        assert self.read_created() is None

    def test_repeated_refusals_do_not_grow_the_audit_log(self):
        for _ in range(20):
            self.call("GET", "/api/cookies", host="attacker.example")
            self.call(
                "POST", "/api/latch", {"yt_cookie": SYNTH_YT}, origin="https://attacker.example"
            )
        try:
            with open(backend.LOGF, encoding="utf-8") as f:
                blocked = [ln for ln in f.read().splitlines() if " block " in ln]
        except FileNotFoundError:
            blocked = []
        assert len(blocked) == 2, blocked

    def test_a_refused_reset_carries_no_partial_verdict(self):
        self.write_created({"sid-1": {"yt_id": "PLone", "complete": False}})
        saved = backend.RUN["phase"]
        backend.RUN["phase"] = "append"
        try:
            status, raw, _ = self.call("POST", "/api/reset", {"spotify_id": "sid-1"})
        finally:
            backend.RUN["phase"] = saved
        assert status == 409, raw
        body = json.loads(raw)
        assert not body["ok"]
        assert "reset_partial" not in body, "a refusal claimed a half-done reset"
        assert "sid-1" in self.read_created(), "a refused reset removed the record"


if __name__ == "__main__":
    unittest.main(verbosity=2)
