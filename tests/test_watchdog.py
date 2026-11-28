#!/usr/bin/env python3

import contextlib
import io
import json
import os
import re
import sys
from pathlib import Path

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, ROOT)

import watchdog  # noqa: E402


def run(events, health=True):

    def fake_get(path, timeout=10):
        if path == "/health":
            if not health:
                raise OSError("connection refused")
        elif path == "/api/status":
            return json.dumps({"recent": list(events)})
        else:
            raise AssertionError(path)
        return json.dumps({"ok": True})

    watchdog.get = fake_get
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        rc = watchdog.check_once()
    return rc, buf.getvalue()


def advice(text):
    i = text.find("fix:")
    return "" if i < 0 else " ".join(text[i:].split())


def close(ad):
    i = ad.find("Check the run's status")
    return ad[i:] if i >= 0 else ""


def fail_line(msg):
    return "12:00:09 fail run=r1 " + msg


fails = []
n = [0]


def ok(name, cond, detail=""):
    n[0] += 1
    sys.stdout.write(
        str(("pass " if cond else "FAIL ") + name + ("" if cond else "  <- " + detail)) + "\n"
    )
    if not cond:
        fails.append(name)


BRANCHES = {
    "429": (fail_line("HTTPError: HTTP Error 429: Too Many Requests"), ("429", "throttl")),
    "timeout": (fail_line("URLError: <urlopen error timed out>"), ("timed out", "connection")),
    "401": (fail_line("HTTPError: HTTP Error 401: Unauthorized"), ("auth", "permission")),
    "403": (fail_line("HTTPError: HTTP Error 403: Forbidden"), ("auth", "permission")),
}

got = {}
for name, (line, _tokens) in BRANCHES.items():
    got[name] = run([line])

for name, (_line, tokens) in BRANCHES.items():
    rc, text = got[name]
    ad = advice(text)
    ok(f"{name}: a fail line is a failure verdict", rc == 2, f"check_once returned {rc!r}")
    ok(
        f"{name}: advice names its own subject",
        bool(ad) and any(t in ad.lower() for t in tokens),
        ad[:90],
    )
    ok(f"{name}: opens on a fix", ad.startswith("fix:"), ad[:60])

FORBIDDEN = [
    (r"\b\d+\s*workers?\b", "worker count no code path sets"),
    (r"already retried", "claim that a retry ran"),
    (r"auto-retr", "claim of an automatic retry"),
    (r"re-?asks", "claim that the search re-asked"),
    (r"retried (once|at|with)", "claim of a retry count or shape"),
    (r"never re-sent", "verdict on a write path the log cannot identify"),
    (r"only what is absent", "promise about what a retry adds"),
    (r"re-?run", "instruction to re-run instead of looking first"),
    (r"whether a retry is allowed", "claim that the status settles retryability"),
    (r"cookie expired", "claim that the cookie expired"),
    (r"wrong site", "claim about which cookie fault it is"),
    (r"re-?upload", "instruction to replace the cookie before anything was checked"),
    (
        r"fresh cookie|fixes the first|not the problem",
        "claim that a fresh cookie settles which fault it was",
    ),
]
for name in BRANCHES:
    ad = advice(got[name][1])
    for pattern, what in FORBIDDEN:
        ok(f"{name}: no {what}", not re.search(pattern, ad.lower()), ad)

for name in BRANCHES:
    low = advice(got[name][1]).lower()
    ok(f"{name}: check the run's status", "run's status" in low, low[:90])
    ok(f"{name}: check the playlist", "playlist" in low, low[:90])
    ok(
        f"{name}: decide after looking, not before",
        "before deciding whether to retry" in low,
        low[:90],
    )
    ok(f"{name}: keep the log", "keep the log" in low, low[:90])
    ok(f"{name}: keep created.json", "created.json" in low, low[:90])
    ok(f"{name}: refuses Reset", "do not reset" in low, low[:90])
    ok(f"{name}: refuses deleting the playlist", "delete the playlist" in low, low[:90])

closes = {name: close(advice(got[name][1])) for name in BRANCHES}
first = closes["429"]
ok("the closing advice is non-empty", bool(first), repr(first))
for name, tail in closes.items():
    ok(
        f"{name}: closing advice is the shared one",
        tail == first,
        f"{tail[:70]!r} vs {first[:70]!r}",
    )

auth = advice(got["401"][1]).lower()
ok("auth: names an expired session", "expired" in auth, auth[:90])
ok("auth: names a permission answer", "permission" in auth, auth[:90])
ok("auth: says it cannot tell them apart", "cannot say" in auth, auth[:90])
ok("auth: keeps prior copies in view", "unproven" in auth, auth[:90])
ok(
    "auth: prescribes no cookie change",
    not re.search(r"re-?upload|replace|re-?export|upload (a )?new", auth),
    auth[:90],
)
ok(
    "auth: 403 gets the same advice as 401",
    advice(got["403"][1]) == advice(got["401"][1]),
    "{!r} vs {!r}".format(advice(got["403"][1])[:60], advice(got["401"][1])[:60]),
)

for name in ("429", "timeout"):
    ad = advice(got[name][1]).lower()
    ok(f"{name}: says the log cannot name the request", "cannot say which request" in ad, ad[:90])
    ok(f"{name}: an add may have landed anyway", "may have landed" in ad, ad[:90])

ok(
    "search batch still defaults to 8 workers",
    "workers: int = 8" in Path(os.path.join(ROOT, "backend.py")).read_text(encoding="utf-8"),
    "yt_search_batch's default changed; re-check what the advice should say",
)

unknown_rc, unknown_text = run([fail_line("WeirdError: something new")])
ok(
    "an unknown failure still says to paste the line",
    unknown_rc == 2 and "paste" in advice(unknown_text).lower(),
    advice(unknown_text)[:80],
)

clean_rc, clean_text = run(["12:00:01 create run=r1 ok playlist=PL1"])
ok("a clean window prints no fix", clean_rc == 0 and "fix:" not in clean_text, clean_text[-80:])

sys.stdout.write("\n")
if fails:
    sys.exit(
        "WATCHDOG RED - {:d} of {:d} checks failed: {}".format(len(fails), n[0], ", ".join(fails))
    )
sys.stdout.write(
    f"watchdog: {n[0]:d} checks green - advice names no request the log cannot identify" + "\n"
)
