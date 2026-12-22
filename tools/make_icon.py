"""Draws the app icon (a viewfinder around a record dot) into assets/screenrust.ico. No dependencies."""
import struct, zlib

TILE, FRAME, DOT = (28, 28, 30), (243, 243, 243), (240, 86, 91)

def inside_tile(x, y, r=0.2):
    dx, dy = max(r - x, 0, x - (1 - r)), max(r - y, 0, y - (1 - r))
    return dx * dx + dy * dy <= r * r

def color_at(x, y):
    px, py = abs(x - .5), abs(y - .5)                      # all four corners are the same
    if px * px + py * py <= .15 ** 2:
        return DOT
    if .10 <= min(px, py) and max(px, py) <= .32 and max(px, py) >= .23 and min(px, py) >= .13:
        return FRAME
    return TILE

def png(size, n=4):
    rows = bytearray()
    for j in range(size):
        rows.append(0)
        for i in range(size):
            seen = []
            for a in range(n):
                for b in range(n):
                    x, y = (i + (a + .5) / n) / size, (j + (b + .5) / n) / size
                    if inside_tile(x, y):
                        seen.append(color_at(x, y))
            rows += bytes(round(sum(c[k] for c in seen) / max(len(seen), 1)) for k in range(3))
            rows.append(round(255 * len(seen) / (n * n)))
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
