#!/bin/sh
# Runs inside a container of another distribution; only used in CI.
set -eu
# There is no FFmpeg here, and nothing may be downloaded: it is in the program.
if command -v ffmpeg; then exit 1; fi
cd /tmp
head -c 300000 /dev/urandom > in.bin
/file2video encode in.bin out.mp4 --no-password --preset ultrafast --log
/file2video decode out.mp4 back.bin
[ "$(sha256sum < in.bin)" = "$(sha256sum < back.bin)" ]
for kind in --cells "--stealth snow" "--stealth snow --h264"; do
    rm -f out.mp4 back.bin
    # shellcheck disable=SC2086 # These are several arguments.
    /file2video encode in.bin out.mp4 --no-password --no-download $kind
    /file2video decode out.mp4 back.bin --no-download
    [ "$(sha256sum < in.bin)" = "$(sha256sum < back.bin)" ]
done
grep -q "=== file2video" file2video-log.txt
/file2video drivers
