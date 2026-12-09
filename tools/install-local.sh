#!/usr/bin/env bash
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "$1" != "--uninstall" ]; }; then
    printf '%s\n' 'Usage: PREFIX=<path> DRY=0 tools/install-local.sh' >&2
    exit 2
fi
python3 - "$root" "${1:-}" <<'PY'
import json
import os
from pathlib import Path
import shutil
import stat
import sys

source = Path(sys.argv[1])
uninstall = sys.argv[2] == "--uninstall"
dry = os.environ.get("DRY", "1")
if dry not in {"0", "1"}:
    sys.exit("DRY must be 0 or 1.")
prefix = Path(os.environ.get("PREFIX", str(Path.home() / ".local"))).expanduser().resolve()
if prefix == Path("/") or not prefix.is_absolute():
    sys.exit("Choose a user installation prefix.")
target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
release = source / target / "release"
app = "io.github.wallora.Wallora"
manifest = Path("share/wallora/installed-files.json")
inventory = {
    Path("bin") / name: (release / name, 0o755)
    for name in ("wallora-app", "wallora-view", "wallora-wayland", "wallora-inspect", "wallora-snapshot", "wallora-play", "wallora-report")
}
inventory[Path("bin/wallora")] = (source / "packaging/wallora", 0o755)
inventory[Path("share/applications") / f"{app}.desktop"] = (source / "data" / f"{app}.desktop", 0o644)
inventory[Path("share/metainfo") / f"{app}.metainfo.xml"] = (source / "data" / f"{app}.metainfo.xml", 0o644)
for icon in (source / "data/icons").glob(f"hicolor/*/apps/{app}.png"):
    inventory[Path("share") / icon.relative_to(source / "data")] = (icon, 0o644)
for extension in (source / "gnome-extension").iterdir():
    if extension.is_dir():
        # Every file of the extension: extension.js imports the others (accent.js…).
        for part in sorted(extension.iterdir()):
            if part.is_file() and (part.suffix == ".js" or part.name == "metadata.json"):
                inventory[Path("share/gnome-shell/extensions") / extension.name / part.name] = (part, 0o644)
allowed = set(inventory) | {manifest}
valid_parents = {parent for rel in allowed for parent in rel.parents if parent != Path(".")}

def destination(rel):
    out = prefix / rel
    if not out.parent.resolve().is_relative_to(prefix):
        raise ValueError(f"Destination escapes the prefix: {rel}")
    if any((prefix / parent).is_symlink() for parent in rel.parents):
        raise ValueError(f"Symlink directory in installation path: {rel}")
    return out

def remove_parents(dirs):
    for rel in sorted(dirs, key=lambda p: len(p.parts), reverse=True):
        folder = destination(rel)
        if folder.is_symlink():
            raise ValueError(f"Symlink in installation directory list: {rel}")
        try:
            folder.rmdir()
        except OSError:
            # Leave directories that contain anything other than this installation.
            pass

try:
    record = destination(manifest)
    if uninstall:
        if record.is_symlink() or not record.is_file():
            raise ValueError("No Wallora installation manifest at this prefix.")
        content = json.loads(record.read_text())
        paths = [Path(p) for p in content["files"]]
        dirs = [Path(p) for p in content["directories"]]
        if len(paths) != len(set(paths)) or not set(paths) <= allowed or paths[-1:] != [manifest] or not set(dirs) <= valid_parents:
            raise ValueError("Installation manifest contains unexpected paths.")
        for path in paths:
            item = destination(path)
            if item.exists() and not (stat.S_ISREG(item.lstat().st_mode) or item.is_symlink()):
                raise ValueError(f"Expected an installed file at {path}.")
        for path in paths:
            print(f"Remove {path}")
            if dry == "0":
                destination(path).unlink(missing_ok=True)
        if dry == "0":
            remove_parents(dirs)
    else:
        for path in sorted(allowed):
            print(f"Install {path}")
        if dry == "1":
            sys.exit(0)
        for rel in allowed:
            out = destination(rel)
            if out.exists() or out.is_symlink():
                raise ValueError(f"Destination already exists: {rel}")
        for original, _ in inventory.values():
            if not original.is_file():
                raise ValueError(f"Missing build input: {original.name}")
        prefix.mkdir(parents=True, exist_ok=True)
        placed = []
        dirs = []
        try:
            for path in sorted(valid_parents, key=lambda p: len(p.parts)):
                folder = destination(path)
                if not folder.exists():
                    folder.mkdir()
                    dirs.append(path)
            for path, (original, mode) in inventory.items():
                with original.open("rb") as src, destination(path).open("xb") as dst:
                    placed.append(path)
                    shutil.copyfileobj(src, dst)
                    os.fchmod(dst.fileno(), mode)
            with record.open("x") as output:
                placed.append(manifest)
                json.dump({"files": list(map(str, placed)), "directories": list(map(str, dirs))}, output, indent=2)
                output.write("\n")
        except Exception:
            for path in reversed(placed):
                destination(path).unlink(missing_ok=True)
            remove_parents(dirs)
            raise
except (OSError, ValueError, KeyError, TypeError) as error:
    sys.exit(f"Wallora local installer: {error}")
PY
