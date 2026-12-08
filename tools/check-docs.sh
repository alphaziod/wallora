#!/usr/bin/env bash
set -euo pipefail
# The repository's root, from this script's own place: `git rev-parse` cannot be
# trusted for it, since git refuses a checkout it does not own (a container running
# as another user than the one that checked out: "detected dubious ownership").
cd -- "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
python3 - <<'PY'
import os
from pathlib import Path
import re
import subprocess
import sys
from urllib.parse import unquote, urlsplit

word_file = Path("tools/docs-banned-words.txt")
banned = [
    re.compile(r"(?<!\w)(?:" + line + r")(?!\w)", re.I)
    for line in word_file.read_text().splitlines() if line and not line.startswith("#")
]
link = re.compile(r"\[[^\]]*\]\(\s*(?:<([^>\n]+)>|((?:[^()\s]|\([^()\n]*\))+))")
reference = re.compile(r"^\s{0,3}\[[^\]]+\]:\s*(?:<([^>]+)>|(\S+))")
html = re.compile(r"""<(?:a|img)\b[^>]*?\b(?:href|src)\s*=\s*["']([^"']+)["']""", re.I)
fence = re.compile(r"^\s{0,3}(\x60{3,}|~{3,})")
inline_code = re.compile(r"(\x60+)[^\n]*?\1")
# Bilingual shipped documents: the root README, docs/diagnostic-report, and
# the user guides once they land (none shipped yet) must exist in English and
# French. Developer and agent documents live in English only, so the sibling
# rule does not apply to them.
bilingual = {"README", "user-guide", "install", "troubleshooting", "diagnostic-report"}
root = Path.cwd()
paths = [
    Path(os.fsdecode(path)) for path in subprocess.check_output(["git", "ls-files", "-z", "--", "*.md"]).split(b"\0") if path
]
paths = [path for path in paths if path.is_file()]
known = set(paths)
errors = 0

def fail(message):
    global errors
    print(message)
    errors += 1

for path in paths:
    if path.parent == Path("docs") or (path.parent == Path(".") and path.name.startswith("README")):
        base = path.name.removesuffix(".md").removesuffix(".fr")
        if base in bilingual:
            sibling = path.with_name(base + (".md" if path.name.endswith(".fr.md") else ".fr.md"))
            if sibling not in known:
                fail(f"{path}: missing guide {sibling}")
    block = None
    for number, line in enumerate(path.read_text().splitlines(), 1):
        if any(regex.search(line) for regex in banned):
            fail(f"{path}:{number}: banned wording")
        marker = fence.match(line)
        if marker:
            tag = marker[1]
            if block is None:
                block = tag
            elif tag[0] == block[0] and len(tag) >= len(block):
                block = None
            continue
        if block:
            continue
        content = inline_code.sub("", line)
        targets = [a or b for a,b in link.findall(content)]
        targets.extend(a or b for a,b in reference.findall(content))
        targets.extend(html.findall(content))
        for target in targets:
            try:
                url = urlsplit(target)
            except ValueError:
                fail(f"{path}:{number}: invalid link")
                continue
            if url.scheme or url.netloc or not url.path or url.path.startswith("/"):
                continue
            dest = (path.parent / unquote(url.path)).resolve()
            if not dest.is_relative_to(root) or not dest.exists():
                fail(f"{path}:{number}: broken relative link")
sys.exit(bool(errors))
PY
