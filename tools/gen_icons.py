"""Generate UniKey's icons (no third-party packages needed).

    python tools/gen_icons.py app/src-tauri/icons

Writes icon.ico (app icon, "V" on red), icon.png, tray-v.png and tray-e.png.
Letters are drawn as anti-aliased strokes on a rounded square.
"""
import math
import os
import struct
import sys
import zlib

RED = (200, 30, 45)
BLUE = (30, 90, 190)
WHITE = (255, 255, 255)

# Letter strokes in a unit box (x right, y down).
LETTERS = {
    "V": [((0.22, 0.20), (0.50, 0.80)), ((0.78, 0.20), (0.50, 0.80))],
    "E": [((0.30, 0.20), (0.30, 0.80)), ((0.30, 0.20), (0.72, 0.20)),
          ((0.30, 0.50), (0.66, 0.50)), ((0.30, 0.80), (0.72, 0.80))],
}


def seg_dist(px, py, a, b):
    (ax, ay), (bx, by) = a, b
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)


def render(size, letter, bg):
    ss = 4  # supersampling per axis
    radius = 0.18
    width = 0.13 if size > 24 else 0.16
    rows = []
    for y in range(size):
        row = bytearray()
        for x in range(size):
            cov_bg = cov_fg = 0
            for sy in range(ss):
                for sx in range(ss):
                    u = (x + (sx + 0.5) / ss) / size
                    v = (y + (sy + 0.5) / ss) / size
                    # rounded square
                    qx = max(abs(u - 0.5) - (0.5 - radius), 0)
                    qy = max(abs(v - 0.5) - (0.5 - radius), 0)
                    if math.hypot(qx, qy) <= radius:
                        cov_bg += 1
                        if min(seg_dist(u, v, a, b) for a, b in LETTERS[letter]) <= width / 2:
                            cov_fg += 1
            n = ss * ss
            alpha = cov_bg / n
            f = cov_fg / max(cov_bg, 1)
            r, g, b = (round(bg[i] * (1 - f) + WHITE[i] * f) for i in range(3))
            row += bytes((r, g, b, round(alpha * 255)))
        rows.append(bytes(row))
    return rows


def png(size, rows):
    raw = b"".join(b"\x00" + r for r in rows)

    def chunk(kind, data):
        c = kind + data
        return struct.pack(">I", len(data)) + c + struct.pack(">I", zlib.crc32(c) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def ico(images):
    head = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for size, data in images:
        s = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", s, s, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
        blobs += data
    return head + entries + blobs


def main(out):
    os.makedirs(out, exist_ok=True)
    sizes = [16, 24, 32, 48, 64, 256]
    images = [(s, png(s, render(s, "V", RED))) for s in sizes]
    with open(os.path.join(out, "icon.ico"), "wb") as f:
        f.write(ico(images))
    with open(os.path.join(out, "icon.png"), "wb") as f:
        f.write(dict(images)[256])
    for letter, bg, name in (("V", RED, "tray-v.png"), ("E", BLUE, "tray-e.png")):
        with open(os.path.join(out, name), "wb") as f:
            f.write(png(32, render(32, letter, bg)))


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "app/src-tauri/icons")
