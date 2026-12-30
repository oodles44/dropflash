"""Draws dropflash's icon (Dracula colours: a drop with a lightning bolt, no
background tile, filling the whole square so it reads at small sizes).

Usage: python make_icon.py <out_dir>
Writes icon.png (256 px, the window icon) and icon.ico (16-256 px, embedded in
the exe by build.rs), plus preview PNGs and sheet.png for checking small sizes.
Copy icon.png and icon.ico into assets/. Needs Pillow.
"""
import math, sys
from PIL import Image, ImageDraw

out = sys.argv[1]
S = 1024                      # draw big, then downscale (antialiasing)
BG = (0x28, 0x2a, 0x36)
PURPLE, PINK, YELLOW = (0xbd, 0x93, 0xf9), (0xff, 0x79, 0xc6), (0xf1, 0xfa, 0x8c)

def render(size):
    k = 4                     # supersample factor for this size
    n = size * k
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    u = n / 100.0             # design units: 0..100
    # Teardrop: tip up, as tall as the icon allows (the old tile's drop was
    # 34 x 44 units; same proportions, scaled by sc).
    # Classic curve x = sin t * sin^m(t/2), y = cos t.
    sc = 48 / 44
    cx, cy, rx, ry = 50 * u, 50 * u, 34 * sc * u, 44 * sc * u
    def drop(grow):
        out = []
        for i in range(400):
            t = 2 * math.pi * i / 400
            x = math.sin(t) * math.sin(t / 2) ** 1.0
            y = -math.cos(t)
            out.append((cx + (rx + grow) * x, cy + (ry + grow) * y))
        return out
    pts = drop(-1.4 * u)
    # A thin dark rim (a slightly bigger drop behind) keeps the edge clear on
    # light taskbars.
    d.polygon(drop(0), fill=BG)
    # Vertical gradient purple -> pink, masked by the drop shape.
    grad = Image.new("RGBA", (n, n))
    gd = ImageDraw.Draw(grad)
    top, bot = cy - ry, cy + ry
    for yy in range(n):
        f = min(1, max(0, (yy - top) / (bot - top)))
        c = tuple(round(PURPLE[j] + (PINK[j] - PURPLE[j]) * f) for j in range(3))
        gd.line([(0, yy), (n, yy)], fill=c + (255,))
    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).polygon(pts, fill=255)
    img.paste(grad, (0, 0), mask)
    # Lightning bolt in the round part of the drop.
    bolt = [(56, 34), (38, 62), (49, 62), (44, 82), (64, 52), (53, 52), (58, 34)]
    bolt = [(cx + (x - 50) * u * 1.25 * sc, cy + ((y - 58) * 1.25 + 2) * u * sc) for x, y in bolt]
    d.polygon(bolt, fill=YELLOW, outline=BG, width=max(1, round(2.2 * u)))
    return img.resize((size, size), Image.LANCZOS)

big = render(256)
big.save(out + "/icon.png")
for s in (256, 64, 32, 16):
    render(s).save(out + f"/preview_{s}.png")
sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
imgs = [render(s) for s in sizes]
imgs[-1].save(out + "/icon.ico", sizes=[(s, s) for s in sizes], append_images=imgs[:-1])
# Contact sheet on light and dark backgrounds to judge small sizes.
sheet = Image.new("RGBA", (2 * (256 + 64 + 32 + 16 + 50), 280), (255, 255, 255, 255))
x = 10
for bgc in ((240, 240, 240, 255), (30, 30, 30, 255)):
    tile = Image.new("RGBA", (256 + 64 + 32 + 16 + 40, 270), bgc)
    xx = 5
    for s in (256, 64, 32, 16):
        im = render(s)
        tile.alpha_composite(im, (xx, 135 - s // 2))
        xx += s + 10
    sheet.paste(tile, (x, 5))
    x += tile.width + 10
sheet.save(out + "/sheet.png")
print("ok")
