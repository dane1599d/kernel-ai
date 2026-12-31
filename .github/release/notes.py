"""Prints the release's RELEASE-NOTES.md for release.yml: the notes written for this
version, docs/release/notes-<version>.md, then the exact model file to get.

A dry run's version has no such file, and gets a heading alone. With `--tag` the
version is a real release's: a missing file, or a version that is not Cargo.toml's
(a forgotten bump), is an error.

    python3 -I .github/release/notes.py v0.2.0 [--tag]
"""

import json
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def main() -> None:
    version, *rest = sys.argv[1:]
    if rest not in ([], ["--tag"]):
        sys.exit("usage: notes.py VERSION [--tag]")
    notes = ROOT / "docs/release" / f"notes-{version}.md"
    if rest:
        cargo = tomllib.loads((ROOT / "Cargo.toml").read_text())
        built = cargo["workspace"]["package"]["version"]
        if version != f"v{built}":
            sys.exit(f"the tag is {version}, but Cargo.toml's version is {built}")
        if not notes.is_file():
            sys.exit(f"{notes.relative_to(ROOT)} is missing: write this release's notes")
    print(notes.read_text().strip() if notes.is_file() else f"# Kernel AI {version}")
    catalog = json.loads((ROOT / "xtask/models.json").read_text())
    model = next(m for m in catalog["models"] if m["id"] == catalog["default"])
    print("\n## The model\n")
    print("The image holds no AI model. This is the one to get:\n")
    print(f"- `{model['repo']}`, file `{model['file']}`, revision `{model['revision']}`")
    print(f"- SHA-256 `{model['sha256']}`, {model['size']} bytes, licence {model['license']}")
    print("- Base model: Qwen/Qwen3-4B-Instruct-2507")


main()
