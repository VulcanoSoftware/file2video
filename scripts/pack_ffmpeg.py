"""Pack ffmpeg and ffprobe into the file that build.rs puts in the program; CI only.

The file has the SHA-256 of both programs together, their sizes, and then both
programs in one xz stream, because most of the code in them is the same.
"""
import hashlib
import lzma
from pathlib import Path
import struct
import sys


def pack(programs, x86):
    data = b"".join(programs)
    # Larger than one program, so that the second one can refer to the first.
    filters = [{"id": lzma.FILTER_LZMA2, "preset": 9 | lzma.PRESET_EXTREME, "dict_size": 1 << 26}]
    if x86:
        filters.insert(0, {"id": lzma.FILTER_X86})
    return (
        hashlib.sha256(data).digest()
        + struct.pack("<2Q", *map(len, programs))
        + lzma.compress(data, check=lzma.CHECK_CRC64, filters=filters)
    )


def main(platform, folder, output):
    end = ".exe" if platform.startswith("windows-") else ""
    programs = [(Path(folder) / f"{name}{end}").read_bytes() for name in ("ffmpeg", "ffprobe")]
    packed = pack(programs, platform.endswith("x86_64"))
    Path(output).write_bytes(packed)
    print(f"{sum(map(len, programs)) / 1e6:.1f} MB became {len(packed) / 1e6:.1f} MB")


if __name__ == "__main__":
    main(*sys.argv[1:])
