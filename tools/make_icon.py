"""Draws the app icon (a Claude-style starburst) into assets/screenrust.ico. No dependencies."""
import math, struct, zlib

ORANGE, CREAM = (217, 119, 87), (247, 240, 231)
# (angle in degrees, length) of each ray, deliberately uneven like a hand-drawn burst
RAYS = [(0, .40), (33, .34), (62, .39), (91, .36), (122, .41), (151, .33), (181, .40),
        (212, .36), (243, .41), (271, .34), (301, .39), (331, .35)]

def inside_tile(x, y, r=0.22):
    dx, dy = max(r - x, 0, x - (1 - r)), max(r - y, 0, y - (1 - r))
    return dx * dx + dy * dy <= r * r

def inside_burst(x, y):
    px, py = x - .5, y - .5
    for angle, length in RAYS:
        cx, cy = math.cos(math.radians(angle)), math.sin(math.radians(angle))
        along = px * cx + py * cy
        if 0 <= along <= length:
            half = .020 + .030 * (along / length)          # wider toward the tip
            if abs(-px * cy + py * cx) <= half:
                return True
        if (px - cx * length) ** 2 + (py - cy * length) ** 2 <= .050 ** 2:
            return True
    return px * px + py * py <= .09 ** 2

def png(size, n=4):
    rows = bytearray()
    for j in range(size):
        rows.append(0)
        for i in range(size):
            tile = burst = 0
            for a in range(n):
                for b in range(n):
                    x, y = (i + (a + .5) / n) / size, (j + (b + .5) / n) / size
                    if inside_tile(x, y):
                        tile += 1
                        burst += inside_burst(x, y)
            mix = burst / tile if tile else 0
            rows += bytes(round(c + (o - c) * mix) for c, o in zip(CREAM, ORANGE))
            rows.append(round(255 * tile / (n * n)))
    chunk = lambda kind, data: struct.pack('>I', len(data)) + kind + data + struct.pack('>I', zlib.crc32(kind + data))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', size, size, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(bytes(rows), 9)) + chunk(b'IEND', b''))

sizes = [16, 24, 32, 48, 64, 256]
images = [png(s) for s in sizes]
offset = 6 + 16 * len(sizes)
head = struct.pack('<HHH', 0, 1, len(sizes))
for s, data in zip(sizes, images):
    head += struct.pack('<BBBBHHII', s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
open('assets/screenrust.ico', 'wb').write(head + b''.join(images))
open('assets/preview.png', 'wb').write(images[-1])
