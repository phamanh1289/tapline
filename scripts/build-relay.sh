#!/bin/bash
# Rebuilds the small program that runs on the phone (relay/relay.c) for every Android CPU.
# Only needed after changing it. Needs Zig as cross compiler: pip install ziglang
set -euo pipefail
cd "$(dirname "$0")/.."
ZIG="${ZIG:-python3 -m ziglang}"
for t in arm64-v8a:aarch64-linux-musl armeabi-v7a:arm-linux-musleabi x86_64:x86_64-linux-musl x86:x86-linux-musl; do
  # 16 KB pages: required by newer phones.
  $ZIG cc -target "${t#*:}" -Os -static -s -Wall -Wextra -Wl,-z,max-page-size=16384 -o "assets/relay/${t%%:*}" relay/relay.c
done
ls -l assets/relay
