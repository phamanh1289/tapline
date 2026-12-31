#!/bin/bash
# Installs a build on this Mac the way people do, starts it and takes a picture. For GitHub only:
# it replaces the installed copy. Usage: scripts/try-mac.sh folder-with-the-release
set -euo pipefail
[ -n "${CI:-}" ] || { echo "This is for GitHub's computers."; exit 1; }
SITE=$1
mkdir -p try
python3 -m http.server 8088 --bind 127.0.0.1 --directory "$SITE" >/dev/null 2>&1 &
SERVER=$!
trap 'kill $SERVER' EXIT
sleep 2
export TAPLINE_RELEASES=http://127.0.0.1:8088

run() { pgrep -f "Tapline.app/Contents/MacOS/tapline"; }
LOG="$HOME/Library/Application Support/dev.tapline.Tapline/logs/tapline.log"

echo "== install"
bash install.sh
sleep 15
run || { echo "Tapline is not running"; cat "$LOG" 2>/dev/null; ls "$HOME/Library/Logs/DiagnosticReports" 2>/dev/null; exit 1; }
screencapture -x try/started.png || true
grep -q "Tapline .* on macos" "$LOG"

echo "== install over it, after it was closed"
(sleep 3; pkill -TERM -f "Tapline.app/Contents/MacOS/tapline") &
bash install.sh
sleep 8
run
pkill -TERM -f "Tapline.app/Contents/MacOS/tapline"
sleep 4
if run; then echo "Tapline did not close"; exit 1; fi

echo "== a damaged download changes nothing"
cp "$SITE/Tapline-macos.zip.sha256" keep.sha256
echo "0000000000000000000000000000000000000000000000000000000000000000  Tapline-macos.zip" > "$SITE/Tapline-macos.zip.sha256"
if bash install.sh; then echo "A damaged download was installed"; exit 1; fi
mv keep.sha256 "$SITE/Tapline-macos.zip.sha256"
codesign --verify --deep --strict /Applications/Tapline.app
if ls -d /Applications/.tapline-* 2>/dev/null; then echo "Something was left behind"; exit 1; fi

cp "$LOG" try/
cat "$LOG"
echo "== all good"

# The check that Tapline makes before it uses adb from Google. Nothing depends on their server here.
if curl -fsSL https://dl.google.com/android/repository/platform-tools-latest-darwin.zip -o tools.zip; then
  ditto -x -k tools.zip tools
  codesign --verify --strict '-R=anchor apple generic and certificate leaf[subject.OU] = "EQHXZ8M8AV"' tools/platform-tools/adb
  if codesign --verify --strict '-R=anchor apple generic and certificate leaf[subject.OU] = "XXXXXXXXXX"' tools/platform-tools/adb; then echo "The check lets everyone through"; exit 1; fi
  echo "adb is signed by Google"
fi
