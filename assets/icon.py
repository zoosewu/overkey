"""產生 overkey.ico：WASD 四顆鍵，W 是主題色。用法：python icon.py"""

import struct
import zlib
from pathlib import Path

ACCENT = (0xFF, 0x81, 0x63)
GRAY = (0x7B, 0x84, 0x95)
# 每個尺寸各自對齊像素，小圖示才不會糊：(邊長, 鍵寬, 鍵高, 間隔, 圓角)
SIZES = [
    (16, 4, 5, 2, 1),
    (20, 6, 6, 1, 1.5),
    (24, 7, 8, 1, 2),
    (32, 9, 10, 2, 2.5),
    (40, 12, 12, 2, 3),
    (48, 14, 15, 2, 3.5),
    (64, 18, 19, 3, 4.5),
    (256, 72, 76, 12, 19),
]
SAMPLES = 8


def image(size, w, h, gap, radius):
    left, top = (size - 3 * w - 2 * gap) // 2, (size - 2 * h - gap) // 2
    keys = [(left + w + gap, top, ACCENT)] + [(left + i * (w + gap), top + h + gap, GRAY) for i in range(3)]
    rows = bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            key = next((k for k in keys if k[0] <= x < k[0] + w and k[1] <= y < k[1] + h), None)
            if not key:
                rows += bytes(4)
                continue
            inside = 0
            for i in range(SAMPLES * SAMPLES):
                px = x - key[0] + (i % SAMPLES + 0.5) / SAMPLES
                py = y - key[1] + (i // SAMPLES + 0.5) / SAMPLES
                dx, dy = max(radius - px, px - w + radius, 0), max(radius - py, py - h + radius, 0)
                inside += dx * dx + dy * dy <= radius * radius
            rows += bytes((*key[2], inside * 255 // SAMPLES**2))
    chunk = lambda kind, data: struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b"")


images = [image(*s) for s in SIZES]
offset = 6 + 16 * len(images)
entries = b""
for (size, *_), data in zip(SIZES, images):
    entries += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
Path(__file__).with_name("overkey.ico").write_bytes(struct.pack("<HHH", 0, 1, len(images)) + entries + b"".join(images))
