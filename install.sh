#!/bin/bash
# Installs the newest Tapline on a Mac, or updates it:
#   curl -fsSL https://raw.githubusercontent.com/phamanh1289/tapline/main/install.sh | bash
# It only writes Tapline.app. To remove it: About Tapline > Remove Tapline from this computer.
set -euo pipefail

# Everything is in a function, so that a download that stops halfway runs nothing.
main() {
  local from="${TAPLINE_RELEASES:-https://github.com/phamanh1289/tapline/releases/latest/download}"
  [ "$(uname -s)" = Darwin ] || { echo "This installer is for Macs."; exit 1; }
  local major
  major=$(sw_vers -productVersion | cut -d. -f1)
  [ "$major" -ge 12 ] || { echo "Tapline needs macOS 12 or newer."; exit 1; }

  local apps=/Applications
  if [ ! -w "$apps" ]; then
    apps="$HOME/Applications"
    mkdir -p "$apps"
  fi

  # On the same disk as its final place, so that the last step is only a rename.
  WORK=$(mktemp -d "$apps/.tapline-install.XXXXXX")
  APP="$apps/Tapline.app"
  # The version from before comes back if this stops halfway.
  trap 'if [ -e "$WORK/old.app" ] && [ ! -e "$APP" ]; then mv "$WORK/old.app" "$APP"; fi; rm -rf "$WORK"' EXIT

  echo "Downloading Tapline"
  curl -fL --progress-bar "$from/Tapline-macos.zip" -o "$WORK/Tapline-macos.zip"
  curl -fsSL "$from/Tapline-macos.zip.sha256" -o "$WORK/Tapline-macos.zip.sha256"
  (cd "$WORK" && shasum -a 256 -c Tapline-macos.zip.sha256 >/dev/null) || { echo "The download is damaged. Run this again."; exit 1; }
  ditto -x -k "$WORK/Tapline-macos.zip" "$WORK"
  codesign --verify --deep --strict "$WORK/Tapline.app"

  if pgrep -f "Tapline.app/Contents/MacOS/tapline" >/dev/null; then
    echo "Tapline is open. Close it to go on."
    while pgrep -f "Tapline.app/Contents/MacOS/tapline" >/dev/null; do sleep 1; done
  fi
  if [ -e "$APP" ]; then mv "$APP" "$WORK/old.app"; fi
  mv "$WORK/Tapline.app" "$APP"
  echo "Installed $APP"
  open "$APP"
}

main "$@"
