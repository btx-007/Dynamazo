"""Writes Dynamazo's icon files to packaging/icons (PNG 128/256/512 and a Windows .ico with 16-256 px).

The picture is the one the app draws at run time (`dynamazo-app/src/main.rs`, `icon_rgba`): a round picture
going from deep shadow to bright light, with a sun. Standard library only (no imaging package).
Run: python scripts/make-icons.py
"""
import math
import os
import struct
import zlib


def icon_rgba(size):
    px = bytearray()
    c = (size - 1.0) / 2.0
    for y in range(size):
        for x in range(size):
            dx, dy = (x - c) / c, (y - c) / c
            alpha = min(max((1.0 - math.hypot(dx, dy)) * c, 0.0), 1.0)
            t = min(max((dx - dy) * 0.5 + 0.5, 0.0), 1.0)
            sun = min(max(1.0 - (math.hypot(dx - 0.32, dy + 0.32) - 0.22) * 12.0, 0.0), 1.0)
            rgb = [a + (b - a) * t for a, b in ((30.0, 250.0), (40.0, 170.0), (90.0, 60.0))]
            px += bytes([int(v + (255.0 - v) * sun) for v in rgb] + [int(alpha * 255.0)])
    return bytes(px)


def png(size):
    raw = icon_rgba(size)
    rows = b"".join(b"\0" + raw[y * size * 4:(y + 1) * size * 4] for y in range(size))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def ico(sizes):
    images = [png(s) for s in sizes]
    out = struct.pack("<HHH", 0, 1, len(sizes))
    offset = 6 + 16 * len(sizes)
    for s, data in zip(sizes, images):
        out += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return out + b"".join(images)


here = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "packaging", "icons")
os.makedirs(here, exist_ok=True)
for s in (128, 256, 512):
    with open(os.path.join(here, f"dynamazo-{s}.png"), "wb") as f:
        f.write(png(s))
with open(os.path.join(here, "dynamazo.ico"), "wb") as f:
    f.write(ico([16, 24, 32, 48, 64, 128, 256]))
print("icons written to", os.path.normpath(here))
