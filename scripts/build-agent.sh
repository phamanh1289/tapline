#!/bin/bash
# Rebuilds the library that lets a debuggable app trust Tapline (agent/trust.c) for every
# Android CPU. Only needed after changing it. Needs Zig: pip install ziglang
set -euo pipefail
cd "$(dirname "$0")/.."
ZIG="${ZIG:-python3 -m ziglang}"
mkdir -p assets/agent
for t in arm64-v8a:aarch64-linux-musl armeabi-v7a:arm-linux-musleabi x86_64:x86_64-linux-musl x86:x86-linux-musl; do
  $ZIG cc -target "${t#*:}" -Os -shared -nostdlib -ffreestanding -fno-stack-protector -fno-unwind-tables -fno-asynchronous-unwind-tables -fno-sanitize=all -fvisibility=hidden -s \
    -Wall -Wextra -Wl,-z,max-page-size=16384 -Wl,-soname,libtapline.so -Wl,--hash-style=both \
    -o "assets/agent/${t%%:*}" agent/trust.c
done
ls -l assets/agent
