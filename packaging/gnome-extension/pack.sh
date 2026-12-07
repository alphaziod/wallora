#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
out=$(realpath -m -- "${1:-$root/target/gnome-extension}")
extensions=("$root"/gnome-extension/*/metadata.json)
[ "${#extensions[@]}" -eq 1 ] && [ -f "${extensions[0]}" ]
extension=${extensions[0]%/metadata.json}
uuid=$(python3 - "$extension" <<'PY'
import json
from pathlib import Path
import sys
extension = Path(sys.argv[1])
metadata = json.loads((extension / "metadata.json").read_text())
assert metadata["uuid"] == extension.name
assert isinstance(metadata["shell-version"], list) and all(isinstance(v, str) for v in metadata["shell-version"])
print(metadata["uuid"])
PY
)
mkdir -p -- "$out"
if command -v gnome-extensions >/dev/null; then
    gnome-extensions pack --out-dir "$out" "$extension"
else
    python3 - "$extension" "$out/$uuid.shell-extension.zip" <<'PY'
from pathlib import Path
import sys
from zipfile import ZipFile, ZIP_DEFLATED
directory = Path(sys.argv[1])
with ZipFile(sys.argv[2], "x", ZIP_DEFLATED) as bundle:
    for source in sorted(directory.iterdir()):
        if source.is_file():
            bundle.write(source, source.name)
PY
fi
printf '%s\n' "$out/$uuid.shell-extension.zip"
