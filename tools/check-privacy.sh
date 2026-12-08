#!/usr/bin/env bash
set -euo pipefail
# The repository's root, from this script's own place: `git rev-parse` cannot be
# trusted for it, since git refuses a checkout it does not own (a container running
# as another user than the one that checked out: "detected dubious ownership").
cd -- "$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
python3 - <<'PY'
import hashlib
import ipaddress
import os
from pathlib import Path
import pwd
import re
import socket
import subprocess
import sys
from urllib.parse import unquote

def term(value, flags=0):
    return re.compile(r"(?<![\w-])" + re.escape(value) + r"(?![\w-])", flags) if value else None

rules = {
    "home-path": re.compile(r"/home/[A-Za-z0-9_][\w.-]*(?=/|[ .:'\"()\x60]|$)"),
    "username": term(pwd.getpwuid(os.getuid()).pw_name),
    "hostname": term(socket.gethostname(), re.I),
    "steam-id": re.compile(r"(?<!\d)7656119\d{10}(?!\d)"),
    "mac-address": re.compile(r"(?i)\b(?:(?:[0-9a-f]{2}:){5}[0-9a-f]{2}|(?:[0-9a-f]{2}-){5}[0-9a-f]{2}|(?:[0-9a-f]{4}\.){2}[0-9a-f]{4})\b"),
}
email = re.compile(r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b")
ipv4 = re.compile(r"(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])")

def public_ip(match):
    try:
        addr = ipaddress.IPv4Address(match.group())
    except ValueError:
        return False
    return addr.is_global and not addr.is_multicast and not addr.is_reserved

exceptions = set()
exception_path = Path("tools/privacy-allow.txt")
if exception_path.is_file():
    for line in exception_path.read_text().splitlines():
        if line.strip() and not line.startswith("#"):
            kind, path, digest, *_ = line.split("\t")
            exceptions.add((kind, unquote(path), digest))
findings = 0
for raw in subprocess.check_output(["git", "ls-files", "-z"]).split(b"\0"):
    if not raw:
        continue
    path = Path(os.fsdecode(raw))
    if path.is_symlink() or not path.is_file():
        continue
    data = path.read_bytes()
    if b"\0" in data:
        continue
    for number, line in enumerate(data.splitlines(), 1):
        content = line.decode("utf-8", "replace")
        kinds = [name for name, regex in rules.items() if regex is not None and regex.search(content)]
        if any(not match.group().casefold().startswith("noreply@") for match in email.finditer(content)):
            kinds.append("email")
        if any(public_ip(match) for match in ipv4.finditer(content)):
            kinds.append("public-ipv4")
        for kind in kinds:
            digest = hashlib.sha256(line).hexdigest()
            if (kind, path.as_posix(), digest) in exceptions:
                continue
            print(f"{path}:{number}: {kind}")
            findings += 1
sys.exit(bool(findings))
PY
