"""Hace res/streamingo.ico (el icono de Streamingo) a partir del logo: solo la cabeza del
flamenco en su mancha azul, sin el texto, con fondo transparente y en todos los tamaños.

Uso: python scripts/icono.py        (necesita Pillow: pip install pillow)
"""

from collections import deque
from pathlib import Path

from PIL import Image, ImageFilter

RAIZ = Path(__file__).resolve().parent.parent
LOGO = RAIZ / "res" / "marca" / "logo-original.webp"
SIZES = [16, 20, 24, 32, 40, 48, 64, 128, 256]


def fondo_transparente(im, tolerancia=40):
    """Quita el fondo claro que toca los bordes (relleno desde las esquinas), sin tocar lo
    blanco de dentro del logo (los cascos)."""
    im = im.convert("RGBA")
    w, h = im.size
    px = im.load()
    claro = lambda p: min(p[:3]) >= 255 - tolerancia
    vistos = bytearray(w * h)
    cola = deque((x, y) for x in (0, w - 1) for y in (0, h - 1))
    while cola:
        x, y = cola.popleft()
        if not (0 <= x < w and 0 <= y < h) or vistos[y * w + x] or not claro(px[x, y]):
            continue
        vistos[y * w + x] = 1
        px[x, y] = (255, 255, 255, 0)
        cola.extend(((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)))
    # Borde suave: se come el halo claro del borde y se difumina para que no quede dentado.
    alfa = im.getchannel("A").filter(ImageFilter.MinFilter(7)).filter(ImageFilter.GaussianBlur(1.2))
    im.putalpha(alfa)
    return im


def main():
    logo = Image.open(LOGO)
    w, h = logo.size
    # Solo la mancha con el flamenco: el texto empieza hacia el 78 % de la altura.
    cabeza = fondo_transparente(logo.crop((0, 0, w, int(h * 0.78))))
    caja = cabeza.getchannel("A").point(lambda a: 255 if a > 40 else 0).getbbox()
    cabeza = cabeza.crop(caja)
    lado = int(max(cabeza.size) * 1.04)
    cuadro = Image.new("RGBA", (lado, lado), (0, 0, 0, 0))
    cuadro.paste(cabeza, ((lado - cabeza.width) // 2, (lado - cabeza.height) // 2), cabeza)
    grande = cuadro.resize((256, 256), Image.LANCZOS)
    grande.save(RAIZ / "res" / "marca" / "icono-256.png")
    destino = RAIZ / "res" / "streamingo.ico"
    grande.save(destino, sizes=[(s, s) for s in SIZES])
    print(f"{destino} ({', '.join(map(str, SIZES))} px)")


if __name__ == "__main__":
    main()
