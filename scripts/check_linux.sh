#!/bin/sh
# Runs inside a container of another distribution; only used in CI.
set -eu
if command -v apk >/dev/null; then
    apk add --no-cache ffmpeg # The FFmpeg download needs glibc.
elif command -v dnf >/dev/null; then
    dnf install -y -q xz tar
fi
cd /tmp
head -c 300000 /dev/urandom > in.bin
/file2video encode in.bin out.mp4 --no-password --preset ultrafast --log
/file2video decode out.mp4 back.bin
[ "$(sha256sum < in.bin)" = "$(sha256sum < back.bin)" ]
grep -q "=== file2video" file2video-log.txt
/file2video drivers
