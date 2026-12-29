"""The README's pictures in docs/images: python scripts/readme_pictures.py [names]
Pilox's own screens, photographed large by scripts/readme_shots.ps1 with their real glass over the owner's picture.
Nothing is drawn onto them. Needs a built Pilox ($PILOX_EXE, else target/release), Pillow and ffmpeg; about 12 s a
picture over the whole main screen, so leave the mouse alone. phone.jpg needs scripts/phone.ps1 -Song first."""
import json
import os
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WORK, OUT = os.path.join(ROOT, "target", "readme"), os.path.join(ROOT, "docs", "images")
W, H = 1920, 1080  # the screen


def steps(done, count):
    return [{"status": "completed" if i < done else "in_progress" if i == done else "pending"} for i in range(count)]


def said(event, tool=None, given=None):
    return {"hook_event_name": event, **({"tool_name": tool, "tool_input": given} if tool else {})}


EDIT = {"file_path": "C:\\code\\shop\\cart.ts"}
WORKS = [
    [8, "claude", "shop", said("UserPromptSubmit")],
    [8.4, "claude", "shop", said("PostToolUse", "TodoWrite", {"todos": steps(3, 5)})],
    [8.8, "claude", "shop", said("PreToolUse", "Edit", EDIT)],
]
ASKS = WORKS + [[11.4, "claude", "shop", said("PermissionRequest", "Bash", {"command": "npm test && npm run deploy"})]]
THREE = [
    [21, "claude", "blog", said("UserPromptSubmit")],
    [21.3, "claude", "blog", said("PostToolUse", "TodoWrite", {"todos": steps(5, 5)})],
    [21.6, "claude", "blog", said("Stop")],
    [22, "codex", "travel-app", said("UserPromptSubmit")],
    [22.3, "codex", "travel-app", said("PostToolUse", "update_plan", {"plan": steps(1, 4)})],
    [22.7, "claude", "shop", said("UserPromptSubmit")],
    [23, "claude", "shop", said("PostToolUse", "TodoWrite", {"todos": steps(3, 5)})],
    [23.3, "claude", "shop", said("PreToolUse", "Edit", EDIT)],
]
# The permission demo leaves a request alone until 14 s; the agents demo opens its tab at 26 s.
ASK, TAB = "--demo 24 --scenario permission", "--demo 34 --scenario agents"


def widgets(cards):
    """'kind column row look' on Pilox's own grid, as anchors for a screen drawn at `dpi`."""
    size = {"calendar": (328, 243), "visualizer": (328, 73), "stats": (328, 158)}

    def at(dpi):
        w, h, out = W * 96 / dpi, (H - 72) * 96 / dpi, []
        for c in cards:
            kind, col, row, look = c.split()
            cw, ch = size.get(kind, (158, 158))
            spot = {"x": (32 + 170 * float(col) + cw / 2) / w, "y": (24 + 170 * float(row) + ch / 2) / h}
            out.append({"kind": kind, "bento": True, "look": {"enabled": True, "plate": look, "plate_opacity": 1.0, "anchor": spot}})
        return {"clocks_on_top": True, "widgets": out}

    return at


# What is kept of a picture that stands beside another one: the card and a little around it.
CLOSE = (140, 88, 1780, 1112)
# Each a full block, two squares wide and three rows tall. The part of the screen that shows one.
BLOCK = (0, 0, 716, 1002)
GLASS = widgets(["clock 0 0 clear", "nowplaying 1 0 clear", "calendar 0 1 clear", "visualizer 0 2.5 clear"])
MORE = widgets(["nowplaying 0 0 clear", "reminders 1 0 clear", "stats 0 1 clear", "timer 0 2 clear", "world 1 2 clear"])
BLACK = widgets(["nowplaying 0 0 dark", "battery 1 0 dark", "calendar 0 1 dark", "visualizer 0 2.5 dark"])
LIGHT = widgets(["clock 0 0 white", "nowplaying 1 0 blush", "calendar 0 1 white", "visualizer 0 2.5 blush"])
# name: art = the part of the owner's picture behind it (x, y, width; of 2000), dpi, and what Pilox does. card = the
# floating card's height: it then stands in the middle of a picture `tall` high, because the art goes on above the
# screen's edge.
SHOTS = {
    "desktop": dict(art=(0, 0, 2000), dpi=176, args=ASK, hooks=WORKS, at=11, song=True, more=GLASS),
    "asks": dict(art=(20, 300, 1000), dpi=384, args=ASK, hooks=ASKS, at=13, card=73, tall=860),
    "agents": dict(art=(60, 60, 1300), dpi=300, args=TAB, hooks=THREE, at=28.4, card=300, tall=1160),
    "works": dict(art=(90, 0, 900), dpi=640, args=ASK, hooks=WORKS, at=11, card=36, tall=860),
    "music": dict(art=(420, 400, 1000), dpi=336, args="--view music", at=6.5, card=150, song=True, box=CLOSE),
    "controls": dict(art=(0, 0, 1000), dpi=336, args="--view controls", at=5, card=230, box=CLOSE),
    "focus": dict(art=(430, 40, 1000), dpi=336, args="--view focus", at=5, card=182, box=CLOSE),
    "today": dict(art=(0, 420, 1050), dpi=336, args="--view widgets", at=6, card=230, box=CLOSE),
    "widgets-glass": dict(art=(0, 0, 2000), dpi=176, args="--view compact", at=12, song=True, more=MORE, box=BLOCK),
    "widgets-black": dict(art=(0, 0, 2000), dpi=176, args="--view compact", at=7, song=True, more=BLACK, box=BLOCK),
    "widgets-light": dict(art=(0, 0, 2000), dpi=176, args="--view compact", at=7, song=True, more=LIGHT, box=BLOCK),
}


def ff(*args):
    subprocess.run(["ffmpeg", "-y", "-hide_banner", "-loglevel", "error", *args], check=True)


def song():
    if not os.path.exists(os.path.join(WORK, "song.wav")):
        ff("-i", os.path.join(ROOT, "packaging", "store", "backdrop.jpg"), "-vf", "crop=560:560:1400:0,scale=512:512", os.path.join(WORK, "song.png"))
        ff("-f", "lavfi", "-i", "aevalsrc='0.4*sin(2*PI*(110+55*floor(mod(t*2,4)))*t)*exp(-6*mod(t,0.5))+0.2*sin(2*PI*1760*t)*exp(-18*mod(t+0.25,0.5))':s=16000:d=214", os.path.join(WORK, "song.wav"))


def keep(name, im):
    if im.width > 1600:
        im = im.resize((1600, round(im.height * 1600 / im.width)), Image.LANCZOS)
    path = os.path.join(OUT, name + ".jpg")
    im.save(path, "JPEG", quality=88, optimize=True, progressive=True)
    print(name, im.size, os.path.getsize(path) // 1024, "KB", flush=True)


def phones():
    """Three tabs of the phone's page side by side, over the same picture."""
    w, h, wide = 1600, 880, 372
    im = Image.open(os.path.join(ROOT, "packaging", "store", "backdrop.jpg")).convert("RGB")
    im = im.crop((0, 330, 1200, 990)).resize((w, h), Image.LANCZOS)
    for k, tab in enumerate(("home", "control", "transfer")):
        page = Image.open(os.path.join(ROOT, "target", "phone", f"dark_{tab}.png")).convert("RGB")
        page = page.resize((wide, round(page.height * wide / page.width)), Image.LANCZOS)
        body = Image.new("RGB", (wide + 26, h), (126, 131, 152))
        ImageDraw.Draw(body).rounded_rectangle((3, 3, wide + 22, h + 80), 50, fill=(14, 15, 19))
        glass = Image.new("L", page.size)
        ImageDraw.Draw(glass).rounded_rectangle((0, 0, page.width, page.height + 60), 40, fill=255)
        body.paste(page, (13, 13), glass)
        mask = Image.new("L", (body.width * 3, h * 3))
        ImageDraw.Draw(mask).rounded_rectangle((0, 0, mask.width, mask.height + 300), 156, fill=255)
        mask = mask.resize(body.size, Image.LANCZOS)
        x, y = w // 2 + (k - 1) * (wide + 92) - body.width // 2, 78
        shade = Image.new("L", (w, h))
        shade.paste(mask, (x, y + 26))
        im = Image.composite(Image.new("RGB", (w, h), (2, 3, 10)), im, shade.filter(ImageFilter.GaussianBlur(34)).point(lambda v: v * 0.75))
        im.paste(body, (x, y), mask)
    keep("phone", im)


def shoot(name, art, dpi, args, at, hooks=None, card=0, tall=1200, song=False, more=None, box=None):
    """The art goes on above and below the screen; the photograph is laid back over it exactly where it was."""
    picture = Image.open(os.path.join(ROOT, "packaging", "store", "backdrop.jpg")).convert("RGB")
    up = max(0, round(tall / 2 - (8 + card / 2) * dpi / 96)) if card else 0
    x, y, wide = art
    canvas = picture.crop((x, y, x + wide, y + round(wide * (H + up) / W))).resize((W, H + up), Image.LANCZOS)
    back, shot = os.path.join(WORK, name + "_back.png"), os.path.join(WORK, name + "_shot.png")
    canvas.crop((0, up, W, H + up)).save(back)
    settings = {"theme": "liquid-glass", "mode": "floating" if card else "notch", **(more(dpi) if more else {})}
    call = ["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]
    line = f"& '{os.path.join(ROOT, 'scripts', 'readme_shots.ps1')}' -Back '{back}' -Out '{shot}' -Dpi {dpi} -PArgs '{args}' -At {at} -Settings '{json.dumps(settings)[1:-1]},'"
    if hooks:
        path = os.path.join(WORK, name + "_hooks.json")
        json.dump(hooks, open(path, "w"))
        line += f" -Hooks '{path}'"
    subprocess.run(call + [line + (" -Song" if song else "")], check=True)
    canvas.paste(Image.open(shot).convert("RGB"), (0, up))
    keep(name, canvas.crop(box or (0, 0, W, tall if card else H)))


os.makedirs(WORK, exist_ok=True)
song()
for n in sys.argv[1:] or [*SHOTS, "phone"]:
    shoot(n, **SHOTS[n]) if n in SHOTS else phones()
