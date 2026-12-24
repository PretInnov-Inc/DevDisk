"""Draws DevDisk's app icon: a drive as a glass container, with the layer
that can go in yellow. Then: npx tauri icon design/icon.png"""
from pathlib import Path
from PIL import Image, ImageDraw

K = 4  # drawn larger, then scaled down for smooth edges
N = 1024 * K
img = Image.new("RGBA", (N, N), (0, 0, 0, 0))
s = lambda *v: [x * K for x in v]

def shape(size, draw_it):
    m = Image.new("L", (N, N), 0)
    draw_it(ImageDraw.Draw(m))
    return m

tile = shape(N, lambda d: d.rounded_rectangle(s(100, 100, 924, 924), 186 * K, fill=255))
back = Image.new("RGBA", (N, N))
d = ImageDraw.Draw(back)
top, bottom = (33, 78, 90), (13, 33, 42)
for y in range(100 * K, 924 * K):
    t = (y / K - 100) / 824
    d.line([(0, y), (N, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)) + (255,))
img.paste(back, (0, 0), tile)

def vessel(d, l, t, r, b, small, big, fill):
    d.rounded_rectangle(s(l, t, r, t + 2 * big), small * K, fill=fill)
    d.rounded_rectangle(s(l, t + small, r, b), big * K, fill=fill)

glass = shape(N, lambda d: vessel(d, 296, 214, 728, 810, 56, 150, 255))
img.paste(Image.new("RGBA", (N, N), (222, 238, 240, 255)), (0, 0), glass)
inside = shape(N, lambda d: vessel(d, 332, 250, 692, 774, 30, 118, 255))
fill = Image.new("RGBA", (N, N), (17, 44, 54, 255))
d = ImageDraw.Draw(fill)
for t, b, c in [(388, 512, (255, 200, 58)), (526, 574, (242, 101, 155)), (588, 650, (58, 167, 245)), (664, 800, (35, 196, 155))]:
    d.rectangle(s(300, t, 724, b), fill=c + (255,))
for x in range(200, 900, 62):  # the hatching that means "can go"
    d.polygon([p for q in [(x, 512), (x + 26, 512), (x + 150, 388), (x + 124, 388)] for p in [tuple(s(*q))]], fill=(222, 160, 20, 255))
img.paste(fill, (0, 0), inside)
img.resize((1024, 1024), Image.LANCZOS).save(Path(__file__).with_name("icon.png"))
