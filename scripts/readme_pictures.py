"""The README's pictures in docs/images. First, with a built Pilox:
    scripts\\readme_shots.ps1            the agent's story (agent.gif) and the Agents tab (agents.jpg)
    scripts\\store_shots.ps1             the island's cards, the widgets, the themes, Settings
    scripts\\phone.ps1 -Song             the phone's page (phone.jpg)
then this; it needs Pillow. The film shows real hook runs; added to it here are the caption under it and the
pointer, because the film's Allow comes from the demo and not from a hand."""
import os
from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FILM = os.path.join(ROOT, "target", "readme", "story")
OUT = os.path.join(ROOT, "docs", "images")
SIZE, FOOT = (960, 434), 60        # the picture (1040 x 470 of the screen), the caption's height
ASK, ALLOW = 11.7, 14.0            # s: readme_shots.ps1 sends the request, the demo allows it
DONE = 16.7                        # s: the agent's Stop
CAPTIONS = [
    (0, "Claude Code is working. You are in another app."),
    (ASK, "It needs your OK. You see the whole command."),
    (ALLOW, "One click, and it goes on."),
    (DONE, "Done. You never left your app."),
]
INK, DIM, LINE = (244, 241, 236), (112, 114, 128), (18, 18, 26)


def font(size):
    f = ImageFont.truetype("bahnschrift.ttf", size)
    f.set_variation_by_name("SemiBold")
    return f


def foot(n):
    im = Image.new("RGB", (SIZE[0], FOOT), LINE)
    d = ImageDraw.Draw(im)
    d.text((28, FOOT / 2), CAPTIONS[n][1], font=font(25), fill=INK, anchor="lm")
    for i in range(len(CAPTIONS)):
        x = SIZE[0] - 28 - (len(CAPTIONS) - 1 - i) * 22
        d.ellipse((x - 10, FOOT / 2 - 5, x, FOOT / 2 + 5), fill=INK if i == n else DIM)
    return im


def pointer(im, x, y, down):
    """An arrow with its tip at x, y; drawn four times as large, so that its edges are smooth."""
    k, s = 4, 0.86 if down else 1.0
    pts = [(0, 0), (0, 25), (6, 19.5), (10, 28.5), (14, 26.7), (10.2, 18), (18, 17.5)]
    big = Image.new("RGBA", (30 * k, 40 * k))
    d = ImageDraw.Draw(big)
    p = [((2 + a * s) * k, (2 + b * s) * k) for a, b in pts]
    d.polygon(p, fill=(255, 255, 255, 255))
    d.line(p + [p[0], p[1]], fill=(20, 20, 26, 255), width=int(1.8 * k), joint="curve")
    small = big.resize((30, 40), Image.LANCZOS)
    im.paste(small, (round(x) - 2, round(y) - 2), small)


def ease(t):
    t = min(max(t, 0.0), 1.0)
    return t * t * (3 - 2 * t)


def film():
    times = [int(t) / 1000 for t in open(os.path.join(FILM, "times.txt")).read().split()]
    # The middle of the Allow button and where the hand comes from, in the finished picture.
    allow, rest = (640, 33), (700, 236)
    shots, holds, last = [], [], None
    for i, t in enumerate(times):
        im = Image.open(os.path.join(FILM, f"{i:03}.png")).convert("RGB")
        im = im.crop((120, 0, 1160, 470)).resize(SIZE, Image.LANCZOS)
        go = ease((t - (ALLOW - 1.15)) / 0.8)
        back = ease((t - (ALLOW + 0.35)) / 0.9)
        x = rest[0] + (allow[0] - rest[0]) * (go - back)
        y = rest[1] + (allow[1] - rest[1]) * (go - back)
        pointer(im, x, y, ALLOW - 0.2 < t < ALLOW + 0.05)
        n = max(k for k, (at, _) in enumerate(CAPTIONS) if t >= at)
        full = Image.new("RGB", (SIZE[0], SIZE[1] + FOOT))
        full.paste(im, (0, 0))
        full.paste(foot(n), (0, SIZE[1]))
        ms = round((times[i + 1] - t) * 1000) if i + 1 < len(times) else 2200
        # Time to read: the first look, and the request before the hand moves.
        if i == 0:
            ms += 900
        if t < ALLOW - 1.2 <= t + 0.08:
            ms += 1100
        if last is not None and not ImageChops.difference(full, last).getbbox():
            holds[-1] += ms
            continue
        shots.append(full)
        holds.append(ms)
        last = full
    # One palette for all, made of moments that differ, so that nothing flickers.
    picks = [shots[k * (len(shots) - 1) // 5] for k in range(6)]
    sheet = Image.new("RGB", (SIZE[0], picks[0].height * 6))
    for k, p in enumerate(picks):
        sheet.paste(p, (0, k * p.height))
    pal = sheet.quantize(240, method=Image.Quantize.MEDIANCUT)
    # Small or plain areas whose exact colour matters: the paper, white, the waiting dot, the ticks, the caption.
    keep = [(252, 251, 249), (255, 255, 255), (255, 176, 32), (240, 150, 40), (109, 95, 232), (36, 38, 45), INK, DIM, LINE]
    pal.putpalette(pal.getpalette()[:720] + [v for colour in keep for v in colour])
    gif = [s.quantize(palette=pal, dither=Image.Dither.NONE) for s in shots]
    path = os.path.join(OUT, "agent.gif")
    gif[0].save(path, save_all=True, append_images=gif[1:], duration=[max(20, round(h, -1)) for h in holds], loop=0, optimize=False, disposal=1)
    print(f"agent.gif: {len(gif)} frames, {sum(holds) / 1000:.1f} s, {os.path.getsize(path) // 1024} KB")


def save(name, im, quality=88):
    im.save(os.path.join(OUT, name), "JPEG", quality=quality, optimize=True, progressive=True, subsampling=0)


def target(*path):
    return Image.open(os.path.join(ROOT, "target", *path)).convert("RGB")


def stills():
    save("agents.jpg", target("readme", "tab.png").crop((160, 0, 1120, 480)), 90)
    shot = lambda name: target("store", "shots", name + ".png")
    save("glass.jpg", shot("5_glass"))
    for name, of in ("widgets-dark", "3_widgets"), ("widgets-light", "6_light"), ("settings", "4_settings"):
        save(name + ".jpg", shot(of).resize((1280, 720), Image.LANCZOS))
    cards = [("music", "1_music"), ("controls", "2_controls"), ("focus", "7_focus")]
    cards += [("theme-" + t, "8_" + t) for t in ("black", "tide", "dusk")]
    for name, of in cards:
        save(name + ".jpg", shot(of).crop((600, 0, 1320, 405)), 90)


def phones():
    """Three tabs of the phone's page side by side, over the backdrop out of focus."""
    w, h, wide = 1280, 596, 292
    back = Image.open(os.path.join(ROOT, "packaging", "store", "backdrop.jpg")).convert("RGB")
    im = back.resize((w, 720), Image.LANCZOS).crop((0, 40, w, 40 + h)).filter(ImageFilter.GaussianBlur(26))
    for k, tab in enumerate(("home", "control", "transfer")):
        page = target("phone", f"dark_{tab}.png")
        page = page.resize((wide, round(page.height * wide / page.width)), Image.LANCZOS)
        x, y, tall = w // 2 + (k - 1) * (wide + 52) - wide // 2, 44, h
        body = Image.new("RGB", (wide + 20, tall), (112, 116, 134))
        ImageDraw.Draw(body).rounded_rectangle((2, 2, wide + 17, tall + 60), 36, fill=(24, 25, 31))
        body.paste(page, (10, 12))
        mask = Image.new("L", (body.width * 3, body.height * 3))
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, mask.width, mask.height + 200), 114, fill=255)
        im.paste(body, (x - 10, y), mask.resize(body.size, Image.LANCZOS))
    save("phone.jpg", im, 90)


film()
stills()
phones()
