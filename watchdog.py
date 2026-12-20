#!/usr/bin/env python3
import http.client
import json
import os
import sys
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
BASE = os.environ.get("SP2YT", "http://127.0.0.1:8787")


def get(p: str, timeout: float = 10) -> str:
    """Fetch one watchdog endpoint path from BASE as decoded text."""
    return urllib.request.urlopen(BASE + p, timeout=timeout).read().decode()


def _evidence_advice() -> None:
    """Advise keeping the log/playlist and looking before any retry."""
    sys.stdout.write("     Check the run's status and the playlist before deciding whether to retry;\n")
    sys.stdout.write("     keep the log and created.json as they are, and do not Reset or delete the\n")
    sys.stdout.write("     playlist.\n")


def _unproven_advice(what: str) -> None:
    """Advise on a failure whose write may already have landed unproven."""
    sys.stdout.write(f"fix: {what}.\n")
    sys.stdout.write("     The log cannot say which request it was, and an add that failed this way may\n")
    sys.stdout.write("     have landed.\n")
    _evidence_advice()


def check_once() -> int:
    """Check the server once; return 0 clean, 1 unreachable, 2 failures seen."""
    try:
        h = json.loads(get("/health"))
        sys.stdout.write(("server: UP" if h.get("ok") else "server: BAD /health") + "\n")
    except (OSError, ValueError, http.client.HTTPException) as e:
        sys.stdout.write(f"server: DOWN ({e}) — restart: python3 {os.path.join(HERE, 'backend.py')}" + "\n")
        return 1
    try:
        st = json.loads(get("/api/status"))
    except (OSError, ValueError, http.client.HTTPException) as e:
        sys.stdout.write(f"status endpoint unreachable: {e}" + "\n")
        return 1
    recent = st.get("recent", [])
    sys.stdout.write(f"--- last {len(recent)} events ---\n")
    for line in recent[-20:]:
        sys.stdout.write("  " + line + "\n")
    fails = [ev for ev in recent if ev.split(" ", 1)[-1].startswith("fail") or "FAIL" in ev]
    if not fails:
        sys.stdout.write(
            "verdict: no failures in window. If your browser shows an error, copy the DIAGNOSIS line here."
            + "\n"
        )
        return 0
    sys.stdout.write(f"verdict: {len(fails)} failure(s). Latest:\n")
    last = fails[-1]
    sys.stdout.write("  " + last + "\n")
    m = last.lower()
    if "401" in m or "403" in m or "forbidden" in m or "unauthorized" in m or "sapisid" in m:
        sys.stdout.write("fix: an auth or permission answer — possibly an expired session, possibly a\n")
        sys.stdout.write("     cookie without permission for that action. This log cannot say which, and\n")
        sys.stdout.write("     copies an earlier run sent may still be unproven.\n")
        _evidence_advice()
    elif "429" in m or "rate" in m:
        _unproven_advice("throttled by YouTube Music (429)")
    elif "timed out" in m or "timeout" in m or "urlerror" in m:
        _unproven_advice("a request timed out or lost its connection")
    else:
        sys.stdout.write("fix: unknown — paste this log line to the agent for a code fix.\n")
    return 2


if __name__ == "__main__":
    if "--watch" in sys.argv:
        while True:
            sys.stdout.write(("=" * 50) + " " + time.strftime("%H:%M:%S") + "\n")
            check_once()
            time.sleep(15)
    else:
        sys.exit(check_once())
