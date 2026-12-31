#!/usr/bin/env python3
"""Collects the licenses of everything that is built into Tapline in THIRD-PARTY.txt."""
import collections, json, pathlib, subprocess

root = pathlib.Path(__file__).resolve().parent.parent
meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--locked"], cwd=root))
texts = collections.defaultdict(list)
missing = []
for p in sorted(meta["packages"], key=lambda p: p["name"]):
    if p["name"] == "tapline":
        continue
    folder = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in sorted(folder.iterdir()) if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"))]
    label = f"{p['name']} {p['version']} ({p['license'] or 'see text'})"
    if not files:
        missing.append(f"{label}  {p['repository'] or ''}")
    for f in files:
        texts[f.read_text(encoding="utf-8", errors="replace").strip()].append(label)
for f, label in (("IBMPlex-OFL.txt", "IBM Plex Sans (OFL-1.1)"), ("JetBrainsMono-OFL.txt", "JetBrains Mono (OFL-1.1)")):
    texts[(root / "assets/fonts" / f).read_text(encoding="utf-8").strip()].append(label)
line = "\n" + "=" * 90 + "\n"
out = ["Tapline contains the following software and fonts.\n"]
for text, names in sorted(texts.items(), key=lambda x: x[1][0].lower()):
    out.append(line + "\n".join(dict.fromkeys(names)) + "\n\n" + text + "\n")
out.append(line + "Without a license file in the package:\n" + "\n".join(missing) + "\n\nThe helper for phones is linked with musl (MIT), https://musl.libc.org\n")
(root / "THIRD-PARTY.txt").write_text("".join(out), encoding="utf-8")
print(len(texts), "texts,", len(missing), "without file")
