#!/usr/bin/env python3
import json
import os
import sys
import unittest
import urllib.error
import urllib.request
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)

import backend  # noqa: E402

COVER_URL = "https://i.scdn.co/image/abc123"
UPLOAD_URL = "https://upload.example/u1"
YT_COOKIE = "SID=test-only; HSID=test-only; SAPISID=test-only-value"
JPEG = b"\xff\xd8\xff\xe0" + b"x" * 64
PLID = "PLtestplaylist"


class Headers:
    def __init__(self, d=None):
        self._d = {str(k).lower(): v for k, v in (d or {}).items()}

    def get(self, name, default=None):
        return self._d.get(str(name).lower(), default)

    def items(self):
        return list(self._d.items())


class Resp:
    def __init__(self, status=200, body=b"", headers=None):
        self.status = status
        self.headers = Headers(headers)
        self._body = body

    def read(self, *a):
        return self._body[: a[0]] if a else self._body

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return False


def hget(headers, name):
    low = str(name).lower()
    for k, v in (headers or {}).items():
        if str(k).lower() == low:
            return v
    return None


class Router:
    def __init__(self, download=None, handshake=None, upload=None, edit=None):
        self.calls = []
        self.routes = {"download": download, "handshake": handshake, "upload": upload, "edit": edit}

    def _route(self, url):
        if "playlist_image_upload/playlist_custom_thumbnail" in url:
            return "handshake"
        if "upload.example" in url:
            return "upload"
        if "browse/edit_playlist" in url:
            return "edit"
        return "download"

    def __call__(self, req, timeout=None):
        url = getattr(req, "full_url", "")
        self.calls.append(
            {
                "url": url,
                "headers": dict(getattr(req, "headers", {}) or {}),
                "data": getattr(req, "data", None),
                "timeout": timeout,
            }
        )
        r = self.routes.get(self._route(url))
        if isinstance(r, BaseException):
            raise r
        return r

    def urls(self):
        return [c["url"] for c in self.calls]


def ok_router(**over):
    routes = {
        "download": Resp(200, JPEG),
        "handshake": Resp(200, b"", {"X-Goog-Upload-URL": UPLOAD_URL}),
        "upload": Resp(200, json.dumps({"encryptedBlobId": "blob123"}).encode()),
        "edit": Resp(200, json.dumps({"status": "STATUS_SUCCEEDED"}).encode()),
    }
    routes.update(over)
    return Router(**routes)


class CoverTests(unittest.TestCase):
    def run_cover(self, router, cover_url=COVER_URL):
        with mock.patch("urllib.request.urlopen", router):
            return backend.yt_set_playlist_cover(PLID, cover_url, YT_COOKIE)

    def test_empty_cover_url_is_a_skip_with_no_request(self):
        router = ok_router()
        out = self.run_cover(router, "")
        assert not out["ok"]
        assert out["why"] == "no cover"
        assert router.calls == []

    def test_non_image_bytes_never_reach_the_handshake(self):
        r = ok_router(download=Resp(200, b"<html>not an image</html>"))
        out = self.run_cover(r)
        assert not out["ok"]
        assert out["why"] == "no image"
        assert len(r.calls) == 1, r.urls()

    def test_happy_path_uploads_the_bytes_and_sets_the_thumbnail(self):
        r = ok_router()
        out = self.run_cover(r)
        assert out["ok"], out
        assert [c["url"] for c in r.calls] == [
            COVER_URL,
            "https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail?authuser=0",
            UPLOAD_URL,
            "https://music.youtube.com/youtubei/v1/browse/edit_playlist?key="
            + backend.YT_KEY
            + "&prettyPrint=false",
        ]
        hs = r.calls[1]
        assert hget(hs["headers"], "X-Goog-Upload-Command") == "start"
        assert hget(hs["headers"], "X-Goog-Upload-Protocol") == "resumable"
        assert hget(hs["headers"], "X-Goog-Upload-Header-Content-Length") == str(len(JPEG))
        assert hget(hs["headers"], "X-Goog-AuthUser") == "0"
        assert "text/plain" in hget(hs["headers"], "Content-Type")
        assert hs["data"] == b""
        up = r.calls[2]
        assert hget(up["headers"], "X-Goog-Upload-Command") == "upload, finalize"
        assert hget(up["headers"], "X-Goog-Upload-Offset") == "0"
        assert hget(up["headers"], "Content-Type") == "image/jpeg"
        assert up["data"] == JPEG
        body = json.loads(r.calls[3]["data"].decode())
        assert body["playlistId"] == PLID
        act = body["actions"][0]
        assert act["action"] == "ACTION_SET_CUSTOM_THUMBNAIL"
        thumb = act["addedCustomThumbnail"]
        assert thumb["imageKey"]["name"] == "studio_square_thumbnail"
        assert thumb["imageKey"]["type"] == "PLAYLIST_IMAGE_TYPE_CUSTOM_THUMBNAIL"
        assert thumb["playlistScottyEncryptedBlobId"] == "blob123"

    def test_handshake_without_an_upload_url_is_a_skip(self):
        r = ok_router(handshake=Resp(200, b""))
        out = self.run_cover(r)
        assert not out["ok"]
        assert out["why"] == "upload"
        assert len(r.calls) == 2, r.urls()

    def test_a_403_on_the_handshake_is_never_an_exception(self):
        err = urllib.error.HTTPError(
            "https://music.youtube.com/playlist_image_upload/playlist_custom_thumbnail",
            403,
            "Forbidden",
            Headers(),
            None,
        )
        out = self.run_cover(ok_router(handshake=err))
        assert not out["ok"]
        assert out["why"] == "upload"

    def test_a_failing_edit_is_a_skip(self):
        r = ok_router(edit=RuntimeError("boom"))
        out = self.run_cover(r)
        assert not out["ok"]
        assert out["why"] == "attach"
        assert len(r.calls) == 4, r.urls()

    def test_malformed_upload_json_is_a_skip(self):
        r = ok_router(upload=Resp(200, b"{not json"))
        out = self.run_cover(r)
        assert not out["ok"]
        assert out["why"] == "upload"
        assert len(r.calls) == 3, r.urls()

    def test_an_edit_status_failed_is_a_skip(self):
        r = ok_router(edit=Resp(200, json.dumps({"status": "STATUS_FAILED"}).encode()))
        out = self.run_cover(r)
        assert not out["ok"]
        assert out["why"] == "attach"


if __name__ == "__main__":
    unittest.main(verbosity=2)
