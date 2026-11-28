#!/usr/bin/env python3
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
html = Path(os.path.join(ROOT, "index.html")).read_text(encoding="utf-8")
m = re.search(r"<script>(.*?)</script>", html, re.S)
if not m:
    sys.exit("PAGE SCRIPT RED - no inline script in index.html")
path = os.path.join(tempfile.gettempdir(), "sp2yt-page.js")
with open(path, "w", encoding="utf-8") as f:
    f.write(m.group(1))
if subprocess.call(["node", "--check", path]) != 0:
    sys.exit("PAGE SCRIPT RED - index.html inline script does not parse")
sys.stdout.write("page script: parses" + "\n")
