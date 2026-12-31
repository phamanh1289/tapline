#!/bin/bash
# Keeps /Applications/Tapline.app up to date with this folder.
# Leave it running in a Terminal tab: when the source changes it builds,
# installs and reopens Tapline. Press Ctrl+C to stop. Nothing is left behind.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"

APPS="${TAPLINE_APPS:-/Applications}"
APP="$APPS/Tapline.app"
DONE="target/.installed"
POLL="${TAPLINE_POLL:-3}"

say() { printf '%s  %s\n' "$(date +%H:%M:%S)" "$*"; }
notify() { osascript -e "display notification \"$1\" with title \"Tapline\"" >/dev/null 2>&1; }
pids() { pgrep -f "^$APP/Contents/MacOS/tapline"; }

fingerprint() {
  find src assets Cargo.toml Cargo.lock scripts/bundle-macos.sh -type f ! -name '.*' 2>/dev/null |
    LC_ALL=C sort | tr '\n' '\0' | xargs -0 shasum | shasum | cut -d' ' -f1
}

# Restart now, or wait until Tapline is closed.
ask() {
  osascript -e 'display dialog "A new version of Tapline is ready.\n\nRestarting clears the captured requests and turns inspection off. Later installs it when you close Tapline." with title "Tapline" buttons {"Later", "Restart now"} default button "Restart now"' 2>/dev/null |
    grep -q "Restart now"
}

close_app() {
  local running="" n=0
  running=$(pids) || return 0
  if ask; then
    say "Closing Tapline"
    # SIGTERM lets Tapline put the device and system proxy back first.
    kill -TERM $running 2>/dev/null
    while pids >/dev/null && [ $n -lt 20 ]; do sleep 0.5; n=$((n + 1)); done
  fi
  if pids >/dev/null; then
    say "Waiting for you to close Tapline"
    while pids >/dev/null; do sleep "$POLL"; done
  fi
}

install_app() {
  rm -rf "$APP.new"
  cp -R dist/Tapline.app "$APP.new" && rm -rf "$APP" && mv "$APP.new" "$APP"
}

mkdir -p target
say "Watching $(pwd)"
failed=""
while true; do
  now=$(fingerprint)
  if [ "$now" != "$(cat "$DONE" 2>/dev/null)" ] && [ "$now" != "$failed" ]; then
    # Files arrive one by one: wait until they stop changing.
    sleep "$POLL"
    [ "$now" = "$(fingerprint)" ] || continue
    say "Building"
    if ! bash scripts/bundle-macos.sh; then
      failed=$now
      say "Build failed. The installed version was not changed."
      notify "Build failed. The installed version was not changed."
      continue
    fi
    # The source changed again during the build: build that instead.
    [ "$now" = "$(fingerprint)" ] || continue
    close_app
    if install_app; then
      echo "$now" >"$DONE"
      say "Updated"
      open "$APP"
    else
      failed=$now
      say "Could not write to $APPS"
    fi
  fi
  sleep "$POLL"
done
