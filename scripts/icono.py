"""Dibuja res/noobs.ico (el icono de NoOBS) sin dependencias: cuadrado redondeado morado
con el símbolo de emitir (punto y dos ondas a cada lado), en varios tamaños.

Uso: python scripts/icono.py
"""

import math
import struct
from pathlib import Path

SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]
TOP = (0x93, 0x79, 0xFF)  # morado claro arriba
BOTTOM = (0x5B, 0x3C, 0xE6)  # más oscuro abajo
SS = 4  # submuestras por eje (suavizado)


def inside_rounded(x, y, r):
    """¿(x, y) en [0,1]² está dentro del cuadrado redondeado de radio r?"""
    cx = min(max(x, r), 1 - r)
    cy = min(max(y, r), 1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def glyph(x, y):
    """Punto central y dos ondas a cada lado (como el icono de emitir)."""
    dx, dy = x - 0.5, y - 0.5
    d = math.hypot(dx, dy)
    if d <= 0.085:
        return True
    ang = abs(math.degrees(math.atan2(dy, abs(dx))))
    if ang > 42:
        return False
    for radius in (0.2, 0.33):
        if abs(d - radius) <= 0.042:
            return True
    return False


def render(size):
    px = []
    for j in range(size):
        row = []
        for i in range(size):
            bg = fg = 0
            for sj in range(SS):
                for si in range(SS):
                    x = (i + (si + 0.5) / SS) / size
                    y = (j + (sj + 0.5) / SS) / size
                    if inside_rounded(x, y, 0.22):
                        if glyph(x, y):
                            fg += 1
                        else:
                            bg += 1
            n = SS * SS
            a = (bg + fg) / n
            t = j / max(size - 1, 1)
            base = tuple(TOP[k] + (BOTTOM[k] - TOP[k]) * t for k in range(3))
            if bg + fg:
                w = fg / (bg + fg)
                rgb = tuple(round(base[k] * (1 - w) + 255 * w) for k in range(3))
            else:
                rgb = (0, 0, 0)
            row.append((*rgb, round(a * 255)))
        px.append(row)
    return px


def bmp_entry(size, px):
    """Imagen del .ico en formato BMP de 32 bits (de abajo arriba) con máscara AND."""
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    data = bytearray()
    for row in reversed(px):
        for r, g, b, a in row:
            data += bytes((b, g, r, a))
    mask_row = ((size + 31) // 32) * 4
    data += bytes(mask_row * size)
    return header + bytes(data)


def main():
    images = [bmp_entry(s, render(s)) for s in SIZES]
    out = bytearray(struct.pack("<HHH", 0, 1, len(images)))
    offset = 6 + 16 * len(images)
    for s, img in zip(SIZES, images):
        out += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(img), offset)
        offset += len(img)
    for img in images:
        out += img
    path = Path(__file__).resolve().parent.parent / "res" / "noobs.ico"
    path.parent.mkdir(exist_ok=True)
    path.write_bytes(out)
    print(f"{path} ({len(out) // 1024} KB)")


if __name__ == "__main__":
    main()
