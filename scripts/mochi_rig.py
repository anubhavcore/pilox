"""Cuts assets/mochi/source/mochi_sheet.png into the layers of Mochi's rig (src/render/mochi.rs) and draws
the props the sheet does not have. Writes assets/mochi/rig/*.png (straight alpha) and layers.rs,
the table of where each layer sits. Needs Python 3 with Pillow and numpy; run it again only when
the sheet or a prop changes. Nothing here runs with the app.

  python scripts/mochi_rig.py [--preview target/shots/rig.png]
"""
import math
import os
import sys

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
SHEET = os.path.join(ROOT, "assets", "mochi", "source", "mochi_sheet.png")
OUT = os.path.join(ROOT, "assets", "mochi", "rig")

# The sheet: 3 x 2 poses, one every PX by PY pixels. Coordinates below are those of the first.
PX, PY = 821, 807
MID = 442.5
# The layer canvas: 54 DIP square, the body 44 DIP tall in it with the feet near the bottom.
SPRITE = 54.0
UNIT = 604.5 / 44.0  # sheet px per DIP
SIDE = SPRITE * UNIT
X0, Y0 = MID - SIDE / 2, 763.5 - SIDE * (1 - 0.7 / 128)
N = int(round(SIDE))
# Pixels per DIP in the files: sharp up to 300 % scaling.
DENSITY = 3.0
IDLE, BLINK, HAPPY, FOCUSED, EXCITED, SLEEPY = range(6)

sheet = np.asarray(Image.open(SHEET).convert("RGB")).astype(np.float64)
YY, XX = np.mgrid[0:N, 0:N].astype(np.float64)
XX += X0
YY += Y0


def cell(i):
    x, y = int(round(X0)) + (i % 3) * PX, int(round(Y0)) + (i // 3) * PY
    return sheet[y : y + N, x : x + N].copy()


def smooth(a, b, v):
    t = np.clip((v - a) / (b - a), 0, 1)
    return t * t * (3 - 2 * t)


def ell(cx, cy, rx, ry, soft=1.5):
    """1 inside an ellipse, 0 outside, `soft` px of edge."""
    d = (np.hypot((XX - cx) / rx, (YY - cy) / ry) - 1) * min(rx, ry)
    return 1 - smooth(-soft, soft, d)


def box(x0, y0, x1, y1):
    return ((XX >= x0) & (XX <= x1) & (YY >= y0) & (YY <= y1)).astype(float)


def fill(rgb, known):
    """Push-pull: the unknown pixels take a smooth blend of what surrounds them."""
    if min(known.shape) <= 2:
        w = max(known.sum(), 1e-9)
        return np.broadcast_to((rgb * known[..., None]).sum((0, 1)) / w, rgb.shape).copy()
    h, w = known.shape
    ph, pw = h % 2, w % 2
    r = np.pad(rgb * known[..., None], ((0, ph), (0, pw), (0, 0)), mode="edge")
    k = np.pad(known, ((0, ph), (0, pw)), mode="edge")
    ks = k[0::2, 0::2] + k[1::2, 0::2] + k[0::2, 1::2] + k[1::2, 1::2]
    rs = r[0::2, 0::2] + r[1::2, 0::2] + r[0::2, 1::2] + r[1::2, 1::2]
    low = fill(rs / np.maximum(ks, 1e-9)[..., None], np.minimum(ks, 1.0))
    im = np.stack(
        [
            np.asarray(Image.fromarray(low[..., c].astype(np.float32)).resize((w, h), Image.BILINEAR))
            for c in range(3)
        ],
        -1,
    )
    return rgb * known[..., None] + im * (1 - known[..., None])


def key(c):
    """Alpha of the art against the slate, and its colours without the slate's share."""
    ref = [c[:20, :20], c[:20, -20:], c[-20:, :20], c[-20:, -20:]]
    q = [p.reshape(-1, 3).mean(0) for p in ref]
    u, v = np.linspace(0, 1, N)[None, :, None], np.linspace(0, 1, N)[:, None, None]
    bg = (1 - u) * (1 - v) * q[0] + u * (1 - v) * q[1] + (1 - u) * v * q[2] + u * v * q[3]
    a = smooth(14, 80, np.sqrt(((c - bg) ** 2).sum(-1)))
    rgb = (c - bg * (1 - a[..., None])) / np.maximum(a, 0.05)[..., None]
    return a, np.clip(rgb, 0, 255)


def layer(rgb, a):
    return np.dstack([np.clip(rgb, 0, 255), np.clip(a, 0, 1) * 255])


def matte(c, clean, where, lo=22, hi=85):
    """What differs from the clean body inside `where`."""
    a = smooth(lo, hi, np.sqrt(((c - clean) ** 2).sum(-1))) * where
    rgb = (c - clean * (1 - a[..., None])) / np.maximum(a, 0.08)[..., None]
    return layer(rgb, a)


layers = {}
idle, blink, happy = cell(IDLE), cell(BLINK), cell(HAPPY)
focused, excited, sleepy = cell(FOCUSED), cell(EXCITED), cell(SLEEPY)
flip = lambda x: 2 * MID - x

# ---- body: the happy pose (its sides are free of arms), without its face and arms -------------
alpha, body = key(happy)
silhouette = np.maximum(ell(MID, 498, 272, 312), box(170, 480, 715, 780))
alpha = alpha * silhouette
# Grey highlights inside the art look like the slate: the inside of the body is all body.
inside = ell(MID, 498, 262, 303, 1) * (1 - smooth(560, 600, YY))
alpha = np.maximum(alpha, inside)
face = np.zeros((N, N))
for r in [
    ell(332, 415, 66, 62), ell(flip(332), 415, 66, 62),   # eyes
    ell(MID, 470, 74, 66),                                 # nose and mouth
    ell(293, 490, 74, 58), ell(flip(293), 490, 74, 58),    # cheeks
    ell(262, 540, 74, 78), ell(flip(262), 540, 74, 78),    # arms
]:
    face = np.maximum(face, r)
trust = (inside > 0.99) | ((YY >= 560) & (alpha > 0.98))
known = ((face < 0.02) & trust).astype(float)
clean = fill(body, known)
rim = (YY < 340) & (inside < 0.99)
body = np.where(((face >= 0.02) | rim)[..., None], clean, body)
clean_all = clean
# The head's curve, as wide as the body really is where the ears end.
row = np.where(alpha[int(332 - Y0)] > 0.5)[0]
wide = (row.max() - row.min()) / 2 / math.sqrt(1 - ((498 - 332) / 308.5) ** 2)
head = ell(MID, 498, wide, 308.5, 1.5)
above = YY < 330
ears_a, ears = key(idle)
out = np.where(above, 1 - head, 0.0)
layers["body"] = layer(body, np.where(above, np.minimum(alpha, head), alpha))

# ---- ears: what stands out of the head's curve, carried on a little below it ------------------
under = (1 - ell(MID, 498, 236, 276)) * above
for side, name in ((-1, "ear_l"), (1, "ear_r")):
    half = (XX < MID - 60) if side < 0 else (XX > MID + 60)
    vis = ears_a * out * half
    full = fill(ears, (vis > 0.95).astype(float))
    span = (XX > 214) & (XX < 372) if side < 0 else (XX < flip(214)) & (XX > flip(372))
    # Its own soft edge where it meets the head would show as a line: the head covers it.
    a = np.maximum(vis, under * head * span)
    a = np.where((head > 0.02) & span & above, np.maximum(a, (ell(MID, 498, 272, 313) * under * span)), a)
    layers[name] = layer(np.where((vis > 0.95)[..., None], ears, full), a)

# ---- eyes ------------------------------------------------------------------------------------
for name, cx, ix, sx in (("l", 332.5, 340, 341), ("r", 552.5, 545, 546)):
    white = ell(cx, 411, 52.5, 53, 1.8)
    hole = ell(ix, 411, 46.5, 47.5, 1)
    sclera = fill(idle, white * (1 - hole) * (ell(cx, 411, 50, 50) > 0.9))
    sclera = np.where((hole * white > 0.01)[..., None], np.maximum(sclera, 236), idle)
    layers["white_" + name] = layer(sclera, white)
    layers["iris_" + name] = layer(idle, ell(ix, 411, 42.5, 43.5, 1.5))
    star = np.roll(excited, 3, axis=0)
    layers["star_" + name] = layer(star, ell(sx, 411, 44, 45, 1.5))
    x0, x1 = cx - 60, cx + 60
    layers["arc_" + name] = matte(blink, clean_all, box(x0, 385, x1, 446))
    s = 1 if name == "l" else -1
    # The sleepy lid: skin down to the slanted lash bar.
    edge = 428 - s * 0.1 * (XX - cx)
    lid = ell(cx, 411, 55, 56, 1.8) * (1 - smooth(-1, 1, YY - edge))
    bar = matte(sleepy, clean_all, box(x0, 396, x1, 440) * (1 - smooth(-1, 1, YY - edge)))
    a = np.maximum(lid, bar[..., 3] / 255)
    layers["lid_" + name] = layer(sleepy, a)
    top = 361 + (s * (XX - cx) + 41) * 0.20
    bottom = 385 + (s * (XX - cx) + 41) * 0.21
    band = smooth(-1, 1, YY - top) * (1 - smooth(-1, 1, YY - bottom)) * box(x0, 350, x1, 410)
    layers["brow_" + name] = matte(focused, clean_all, band, 60, 130)

# ---- nose, mouths, cheeks --------------------------------------------------------------------
layers["nose"] = matte(idle, clean_all, box(418, 424, 467, 458))
layers["mouth_cat"] = matte(idle, clean_all, box(386, 456, 500, 492))
layers["mouth_open"] = matte(happy, clean_all, box(388, 456, 497, 524))
layers["mouth_small"] = matte(focused, clean_all, box(404, 468, 482, 496))
layers["mouth_o"] = matte(sleepy, clean_all, box(416, 466, 469, 518))
g = np.zeros((N, N))
for cx in (293, flip(293)):
    g = np.maximum(g, np.exp(-(((XX - cx) / 33) ** 2 + ((YY - 490) / 24) ** 2) ** 1.4))
layers["cheeks"] = layer(np.broadcast_to(np.array([255.0, 146, 122]), (N, N, 3)), g * 0.72)


# ---- arms and props, drawn --------------------------------------------------------------------
def egg(cx, cy, w, h, narrow):
    """Distance-like value of an egg, narrower at the top; below 0 inside."""
    k = 1 - narrow * np.clip((cy - YY) / (h / 2), -1, 1)
    return np.hypot((XX - cx) / (w / 2 * k), (YY - cy) / (h / 2)) - 1


for name, cx in (("arm_l", 228.0), ("arm_r", flip(228.0))):
    s = 1 if name == "arm_l" else -1
    d = egg(cx, 566, 84, 116, 0.16)
    a = 1 - smooth(-0.03, 0.03, d)
    lit = np.exp(-(((XX - cx + 10) / 30) ** 2 + ((YY - 560) / 44) ** 2))
    rim = smooth(-0.55, 0.0, d)[..., None]
    col = np.array([255.0, 244, 233]) * (1 - rim) + np.array([246.0, 212, 188]) * rim
    col = col + (np.array([255.0, 253, 250]) - col) * (lit * 0.85)[..., None]
    shade = np.exp(-np.clip(egg(cx + s * 6, 570, 84, 116, 0.16), 0, None) * 5.0) * 0.30
    ga = a + shade * (1 - a)
    rgb = (col * a[..., None] + np.array([205.0, 132, 100]) * (shade * (1 - a))[..., None])
    layers[name] = layer(rgb / np.maximum(ga, 1e-3)[..., None], ga)

S = 3


def draw(fn, blur=0.0):
    im = Image.new("RGBA", (N * S, N * S), (0, 0, 0, 0))
    fn(ImageDraw.Draw(im), lambda x, y: ((x - X0) * S, (y - Y0) * S))
    if blur:
        im = im.filter(ImageFilter.GaussianBlur(blur * S))
    p = np.asarray(im).astype(float)
    a = p[..., 3:] / 255
    q = np.concatenate([p[..., :3] * a, a], -1)
    q = q.reshape(N, S, N, S, 4).mean((1, 3))
    return np.dstack([q[..., :3] / np.maximum(q[..., 3:], 1e-4), q[..., 3:] * 255])


def over(*ls):
    rgb, a = ls[0][..., :3], ls[0][..., 3:] / 255
    for l in ls[1:]:
        la = l[..., 3:] / 255
        na = la + a * (1 - la)
        rgb = (l[..., :3] * la + rgb * a * (1 - la)) / np.maximum(na, 1e-4)
        a = na
    return np.dstack([rgb, a * 255])


def phones(d, p):
    R = 262
    d.arc([*p(MID - R, 452 - R), *p(MID + R, 452 + R)], 187, 353, fill=(44, 46, 62, 255), width=26 * S)
    R = 256
    d.arc([*p(MID - R, 446 - R), *p(MID + R, 446 + R)], 205, 300, fill=(112, 118, 150, 255), width=6 * S)
    for x in (184, flip(184)):
        d.rounded_rectangle([*p(x - 34, 366), *p(x + 34, 478)], 30 * S, fill=(44, 46, 62, 255))
        d.rounded_rectangle([*p(x - 24, 378), *p(x + 24, 466)], 22 * S, fill=(255, 122, 110, 255))
        d.ellipse([*p(x - 14, 388), *p(x + 2, 410)], fill=(255, 190, 180, 255))


layers["phones"] = draw(phones)


def laptop(d, p):
    d.rounded_rectangle([*p(MID - 112, 566), *p(MID + 112, 706)], 16 * S, fill=(150, 158, 178, 255))
    d.rounded_rectangle([*p(MID - 106, 571), *p(MID + 106, 702)], 13 * S, fill=(206, 212, 226, 255))
    d.rounded_rectangle([*p(MID - 126, 698), *p(MID + 126, 720)], 10 * S, fill=(122, 130, 152, 255))
    d.ellipse([*p(MID - 17, 620), *p(MID + 17, 654)], fill=(255, 255, 255, 255))


layers["laptop"] = draw(laptop)

# Props sit in the middle of the canvas; the rig moves them where they belong.
CX, CY = MID, Y0 + SIDE / 2


def star4(d, p, cx, cy, r, fill, waist=0.30):
    pts = []
    for i in range(64):
        t = 2 * math.pi * i / 64
        k = (abs(math.cos(t)) ** 0.62 + abs(math.sin(t)) ** 0.62) ** (-1 / 0.62)
        pts.append(p(cx + r * k * math.cos(t), cy + r * k * math.sin(t)))
    d.polygon(pts, fill=fill)


layers["spark"] = over(
    draw(lambda d, p: star4(d, p, CX, CY, 88, (255, 196, 64, 150)), 7),
    draw(lambda d, p: star4(d, p, CX, CY, 78, (255, 208, 74, 255))),
    draw(lambda d, p: star4(d, p, CX - 3, CY - 4, 44, (255, 246, 190, 255))),
)


def glyph(shape, colour, dark):
    """A chunky rounded sign: dark edge, colour, a light top."""
    grow = lambda w, c, dy=0: draw(lambda d, p: shape(d, lambda x, y: p(CX + x, CY + y + dy), w, c))
    return over(grow(30, dark), grow(20, colour), grow(7, (255, 255, 255, 110), -4))


def question(d, p, w, c):
    d.arc([*p(-34, -66), *p(34, 2)], 175, 60, fill=c, width=int(w * S))
    for q in ((-34 + w / 2, -35), (15.5, -6)):
        x, y = p(*q)
        d.ellipse([x - w * S / 2, y - w * S / 2, x + w * S / 2, y + w * S / 2], fill=c)
    d.line([p(15, -9), p(0, 8), p(0, 24)], fill=c, width=int(w * S), joint="curve")
    x, y = p(0, 24)
    d.ellipse([x - w * S / 2, y - w * S / 2, x + w * S / 2, y + w * S / 2], fill=c)
    x, y = p(0, 60)
    r = w * 0.62 * S
    d.ellipse([x - r, y - r, x + r, y + r], fill=c)


def bang(d, p, w, c):
    x, y = p(0, 0)
    d.rounded_rectangle([x - w * 0.62 * S, y - 66 * S, x + w * 0.62 * S, y + 22 * S], w * 0.6 * S, fill=c)
    x, y = p(0, 58)
    r = w * 0.68 * S
    d.ellipse([x - r, y - r, x + r, y + r], fill=c)


def zed(d, p, w, c):
    pts = [(-34, -40), (34, -40), (-34, 40), (34, 40)]
    d.line([p(*q) for q in pts], fill=c, width=int(w * S), joint="curve")
    for q in pts:
        x, y = p(*q)
        d.ellipse([x - w * S / 2, y - w * S / 2, x + w * S / 2, y + w * S / 2], fill=c)


def note(d, p, w, c):
    k = (w - 7) / 2
    d.ellipse([*p(-46 - k, 22 - k), *p(-2 + k, 58 + k)], fill=c)
    d.line([p(-7, 40), p(-7, -56)], fill=c, width=int((w * 0.55 + 4) * S))
    d.line([p(-7, -56), p(20, -40), p(38, -14)], fill=c, width=int((w * 0.75 + 4) * S), joint="curve")
    for q in ((-7, -56), (38, -14)):
        x, y = p(*q)
        r = (w * 0.375 + 2) * S
        d.ellipse([x - r, y - r, x + r, y + r], fill=c)


def bolt(d, p, w, c):
    pts = [(14, -72), (-38, 10), (-4, 10), (-14, 72), (38, -12), (4, -12)]
    d.polygon([p(*q) for q in pts], fill=c)
    d.line([p(*q) for q in pts + pts[:2]], fill=c, width=int(w * 0.8 * S), joint="curve")


def heart(d, p, w, c):
    pts = []
    for i in range(72):
        t = 2 * math.pi * i / 72
        x = 16 * math.sin(t) ** 3
        y = 13 * math.cos(t) - 5 * math.cos(2 * t) - 2 * math.cos(3 * t) - math.cos(4 * t)
        k = 3.1 + (w - 20) * 0.05
        pts.append(p(x * k, -y * k))
    d.polygon(pts, fill=c)


layers["ask"] = glyph(question, (122, 190, 255, 255), (38, 92, 168, 255))
layers["bang"] = glyph(bang, (255, 186, 74, 255), (176, 96, 16, 255))
layers["zed"] = glyph(zed, (170, 214, 255, 255), (62, 108, 176, 255))
layers["note"] = glyph(note, (255, 140, 168, 255), (170, 50, 92, 255))
layers["bolt"] = glyph(bolt, (120, 236, 140, 255), (24, 130, 62, 255))
layers["heart"] = over(
    draw(lambda d, p: heart(d, lambda x, y: p(CX + x, CY + y), 22, (226, 74, 104, 255))),
    draw(lambda d, p: heart(d, lambda x, y: p(CX + x * 0.86, CY + y * 0.86 - 2), 20, (255, 122, 146, 255))),
    draw(lambda d, p: d.ellipse([*p(CX - 34, CY - 32), *p(CX - 12, CY - 14)], fill=(255, 214, 222, 230))),
)


def drop(d, p, r, c):
    x, y = p(CX, CY + 16)
    d.ellipse([x - r * S, y - r * S, x + r * S, y + r * S], fill=c)
    d.polygon([p(CX, CY - 16 - r * 1.1), p(CX - r * 0.93, CY + 16 - r * 0.38), p(CX + r * 0.93, CY + 16 - r * 0.38)], fill=c)


layers["tear"] = over(
    draw(lambda d, p: drop(d, p, 36, (74, 150, 232, 255))),
    draw(lambda d, p: drop(d, p, 30, (150, 212, 255, 255))),
    draw(lambda d, p: d.ellipse([*p(CX - 16, CY + 6), *p(CX - 4, CY + 22)], fill=(255, 255, 255, 235))),
)

# ---- save: a square around what each layer draws ----------------------------------------------
ORDER = [
    "ear_l", "ear_r", "body", "cheeks", "white_l", "white_r", "iris_l", "iris_r", "star_l", "star_r",
    "lid_l", "lid_r", "arc_l", "arc_r", "brow_l", "brow_r", "nose", "mouth_cat", "mouth_open",
    "mouth_small", "mouth_o", "phones", "laptop", "arm_l", "arm_r", "spark", "ask", "bang", "zed",
    "note", "bolt", "heart", "tear",
]
assert set(ORDER) == set(layers), set(ORDER) ^ set(layers)
os.makedirs(OUT, exist_ok=True)
rows, total = [], 0
for name in ORDER:
    l = layers[name]
    ys, xs = np.where(l[..., 3] > 2)
    x0, x1, y0, y1 = xs.min() - 2, xs.max() + 3, ys.min() - 2, ys.max() + 3
    e = max(x1 - x0, y1 - y0)
    x0, y0 = int((x0 + x1 - e) // 2), int((y0 + y1 - e) // 2)
    prem = np.zeros((e, e, 4))
    sx0, sy0, sx1, sy1 = max(x0, 0), max(y0, 0), min(x0 + e, N), min(y0 + e, N)
    part = l[sy0:sy1, sx0:sx1].copy()
    part[..., :3] *= part[..., 3:] / 255
    prem[sy0 - y0 : sy1 - y0, sx0 - x0 : sx1 - x0] = part
    px = max(8, int(round(e / UNIT * DENSITY)))
    im = np.stack(
        [np.asarray(Image.fromarray(prem[..., c].astype(np.float32)).resize((px, px), Image.LANCZOS)) for c in range(4)],
        -1,
    )
    a = np.clip(im[..., 3:], 0, 255)
    rgb = np.where(a > 0.5, im[..., :3] * 255 / np.maximum(a, 0.5), 0)
    path = os.path.join(OUT, name + ".png")
    Image.fromarray(np.dstack([np.clip(rgb, 0, 255), a]).round().astype(np.uint8), "RGBA").save(path, optimize=True)
    total += os.path.getsize(path)
    rows.append((name, x0 / UNIT, y0 / UNIT, e / UNIT))

with open(os.path.join(OUT, "layers.rs"), "w", newline="\n") as f:
    f.write("// Written by scripts/mochi_rig.py: name, left, top and edge (DIP in the sprite), picture.\n[\n")
    for n, x, y, e in rows:
        f.write(f'    ("{n}", {x:.2f}, {y:.2f}, {e:.2f}, include_bytes!("{n}.png")),\n')
    f.write("]\n")
print(len(rows), "layers,", total // 1024, "KB")

if "--preview" in sys.argv:
    def comp(names):
        im = Image.new("RGBA", (N, N), (70, 82, 104, 255))
        for n in names:
            im.alpha_composite(Image.fromarray(np.clip(layers[n], 0, 255).round().astype(np.uint8), "RGBA"))
        return im
    base = ["ear_l", "ear_r", "body", "cheeks", "nose"]
    eyes = ["white_l", "white_r", "iris_l", "iris_r"]
    arms = ["arm_l", "arm_r"]
    sets = [
        ["ear_l", "ear_r"], ["body"], base + eyes + ["mouth_cat"] + arms, base + ["arc_l", "arc_r", "mouth_open"] + arms,
        base + ["white_l", "white_r", "star_l", "star_r", "mouth_open"] + arms, base + eyes + ["lid_l", "lid_r", "mouth_o"] + arms,
        base + eyes + ["brow_l", "brow_r", "mouth_small"] + arms, base + ["arc_l", "arc_r", "mouth_cat", "phones"] + arms,
        base + eyes + ["mouth_cat", "laptop"] + arms, ["ask"], ["bang"], ["zed"], ["note"], ["bolt"], ["heart"], ["tear"], ["spark"],
    ]
    o = Image.new("RGB", (6 * 330, 3 * 330))
    for i, s in enumerate(sets):
        o.paste(comp(s).convert("RGB").resize((326, 326), Image.LANCZOS), ((i % 6) * 330, (i // 6) * 330))
    o.save(sys.argv[sys.argv.index("--preview") + 1])
