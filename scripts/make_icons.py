"""Rasterise the glint crab (assets/logo.svg) into assets/logo-256.png and assets/glint.ico.

No SVG rasteriser is available locally, so this redraws the same geometry as logo.svg with
Pillow at 4x and downsamples. Keep the numbers in sync with logo.svg.

Usage: python scripts/make_icons.py
"""
import math
from pathlib import Path

from PIL import Image, ImageDraw

INK = (0x1B, 0x1B, 0x2F, 255)
SHELL = (0xFF, 0x6B, 0x4A, 255)
SUNNY = (0xFF, 0xC9, 0x3C, 255)
WHITE = (255, 255, 255, 255)
CHEEK = (0xFF, 0x9E, 0xBB, 255)
S = 4  # supersampling factor

LEGS = [((70, 186), (40, 210)), ((84, 198), (60, 230)), ((100, 208), (88, 240))]
LEGS += [((256 - a[0], a[1]), (256 - b[0], b[1])) for a, b in LEGS]
ARMS = [((70, 158), (46, 106)), ((186, 158), (210, 106))]
STAR = [(222, 6), (230, 34), (252, 42), (230, 50), (222, 74), (214, 50), (192, 42), (214, 34)]


def sc(p):
    return (p[0] * S, p[1] * S)


def line(d, a, b, width, color):
    d.line([sc(a), sc(b)], fill=color, width=width * S)
    for p in (a, b):  # round caps
        circle(d, p, width / 2, color)


def circle(d, c, r, fill, outline=None, width=0):
    box = [(c[0] - r) * S, (c[1] - r) * S, (c[0] + r) * S, (c[1] + r) * S]
    d.ellipse(box, fill=fill, outline=outline, width=width * S)


def ellipse(d, c, rx, ry, fill, outline=None, width=0):
    box = [(c[0] - rx) * S, (c[1] - ry) * S, (c[0] + rx) * S, (c[1] + ry) * S]
    d.ellipse(box, fill=fill, outline=outline, width=width * S)


def crab():
    img = Image.new("RGBA", (256 * S, 256 * S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    for a, b in LEGS:
        line(d, a, b, 18, INK)
    for a, b in LEGS:
        line(d, a, b, 8, SHELL)
    for a, b in ARMS:
        line(d, a, b, 20, INK)
    for a, b in ARMS:
        line(d, a, b, 10, SHELL)
    ellipse(d, (136, 176), 78, 50, INK)
    # Pillow draws outlines inside the box; grow it by half the stroke to match SVG.
    ellipse(d, (128, 168), 82, 54, INK)
    ellipse(d, (128, 168), 74, 46, SHELL)
    line(d, (110, 124), (102, 88), 9, INK)
    line(d, (146, 124), (154, 88), 9, INK)
    for x in (102, 154):
        circle(d, (x, 78), 21.5, INK)
        circle(d, (x, 78), 14.5, WHITE)
        circle(d, (x + 5, 75), 8, INK)
        circle(d, (x + 2, 72), 3, WHITE)
    circle(d, (94, 178), 9, CHEEK)
    circle(d, (162, 178), 9, CHEEK)
    pts = [(128 + 20 * math.cos(math.radians(a)), 168 + 20 * math.sin(math.radians(a))) for a in range(20, 161, 10)]
    for a, b in zip(pts, pts[1:]):
        line(d, a, b, 7, INK)
    for x in (44, 212):
        circle(d, (x, 90), 29, INK)
        circle(d, (x, 90), 21, SHELL)
    line(d, (44, 90), (26, 70), 7, INK)
    line(d, (212, 90), (230, 70), 7, INK)
    d.polygon([sc(p) for p in STAR], fill=SUNNY)
    for a, b in zip(STAR, STAR[1:] + STAR[:1]):
        line(d, a, b, 7, INK)
    return img.resize((256, 256), Image.LANCZOS)


def main():
    assets = Path(__file__).resolve().parent.parent / "assets"
    img = crab()
    img.save(assets / "logo-256.png")
    img.save(assets / "glint.ico", sizes=[(16, 16), (32, 32), (48, 48), (256, 256)])
    print("wrote", assets / "logo-256.png", assets / "glint.ico")


if __name__ == "__main__":
    main()
