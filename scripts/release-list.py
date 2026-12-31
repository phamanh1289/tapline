#!/usr/bin/env python3
"""Writes dist/latest.json, which installed copies read to find updates. Usage: release-list.py [v1.2.3]"""
import hashlib, json, pathlib, re, sys

root = pathlib.Path(__file__).resolve().parent.parent
release = json.loads((root / "release.json").read_text(encoding="utf-8"))
cargo = re.search(r'^version = "(.+)"', (root / "Cargo.toml").read_text(encoding="utf-8"), re.M)[1]
tag = "".join(sys.argv[1:2]).removeprefix("v") or cargo
if not tag == cargo == release["version"]:
    sys.exit(f"The tag ({tag}), Cargo.toml ({cargo}) and release.json ({release['version']}) must have the same version")
name = "Tapline-macos.zip"
sha = hashlib.sha256((root / "dist" / name).read_bytes()).hexdigest()
release["files"] = {"macos": {"name": name, "sha256": sha}}
(root / "dist" / "latest.json").write_text(json.dumps(release, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
(root / "dist" / f"{name}.sha256").write_text(f"{sha}  {name}\n")
(root / "dist" / "notes.md").write_text(
    f"{release['notes']['en']}\n\n{release['notes']['vi']}\n\n"
    "**Mac:** run this in Terminal. It works for Apple and Intel processors, and also updates an older version.\n\n"
    "```sh\ncurl -fsSL https://raw.githubusercontent.com/phamanh1289/tapline/main/install.sh | bash\n```\n\n"
    "**Windows:** `Tapline-windows-preview.zip` has not been tested on a real computer yet.\n",
    encoding="utf-8",
)
