"""Makes every picture of Pilox's logo from assets/logo: assets/pilox.ico (build.rs puts it into pilox.exe),
the phone page's icons, the Store package's pictures and the listing's icon. The logo is drawn anew for every
small size, since a scaled-down one would be a smear in the tray. Needs Pillow and Chrome; run once after a
change of the drawings, the pictures are committed.
"""
import io
import re
import struct
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).parent.parent
LOGO = ROOT / "assets" / "logo"
CHROME = "C:/Program Files/Google/Chrome/Application/chrome.exe"
SIZES = (16, 20, 24, 32, 40, 48, 64, 128, 256)
GLASS_FROM = 64
MASTER = 2048


def render(svg: str, px: int = MASTER) -> Image.Image:
    """The drawing in Chrome, on nothing."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        page, shot = Path(d) / "logo.html", Path(d) / "logo.png"
        svg = svg.replace("<svg ", f'<svg width="{px}" height="{px}" style="display:block" ', 1)
        page.write_text(f'<!doctype html><meta charset="utf-8"><body style="margin:0">{svg}', "utf-8")
        subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-first-run",
                        "--default-background-color=00000000", "--force-device-scale-factor=1", f"--user-data-dir={d}/chrome",
                        f"--window-size={px},{px}", f"--screenshot={shot}", page.as_uri()], check=True, capture_output=True)
        return Image.open(shot).convert("RGBA").copy()


def small(px: int) -> Image.Image:
    """The plain cat with what this size has pixels for."""
    svg = (LOGO / "pilox-small.svg").read_text("utf-8")
    for name, least in (("mid", 24), ("fine", 40)):
        if px < least:
            svg = re.sub(rf'<g class="{name}".*?</g>|<path class="{name}".*?/>', "", svg, flags=re.S)
    return render(svg, px * 16).resize((px, px), Image.LANCZOS)


def main() -> None:
    svg = (LOGO / "pilox.svg").read_text("utf-8")
    glass = render(svg)
    # The phone cuts the corners itself, so its icon fills the square.
    full = render(re.sub(r'<rect id="edge".*?/>', "", svg).replace('height="512" rx="118"', 'height="512"'))
    draw = lambda px: glass.resize((px, px), Image.LANCZOS) if px >= GLASS_FROM else small(px)

    pngs = []
    for px in SIZES:
        b = io.BytesIO()
        draw(px).save(b, "PNG", optimize=True)
        pngs.append(b.getvalue())
    at = 6 + 16 * len(SIZES)
    head = struct.pack("<HHH", 0, 1, len(SIZES))
    for px, png in zip(SIZES, pngs):
        head += struct.pack("<BBBBHHII", px % 256, px % 256, 0, 0, 1, 32, len(png), at)
        at += len(png)
    (ROOT / "assets" / "pilox.ico").write_bytes(head + b"".join(pngs))

    for px in (192, 512):
        full.resize((px, px), Image.LANCZOS).convert("RGB").save(ROOT / "assets" / "remote" / f"icon-{px}.png", optimize=True)

    # The Store package's pictures, four times their nominal size: one of each, since the package has no
    # resource index. A tile needs air around the icon, the small ones none; the 44 px one is the taskbar's.
    store = ROOT / "packaging" / "store"
    plain = render((LOGO / "pilox-small.svg").read_text("utf-8"))
    for name, px, icon in (("StoreLogo", 200, draw(200)), ("Square44x44Logo", 176, plain.resize((176, 176), Image.LANCZOS)),
                           ("Square150x150Logo", 600, draw(360))):
        tile = Image.new("RGBA", (px, px))
        tile.paste(icon, ((px - icon.width) // 2,) * 2, icon)
        tile.save(store / "Assets" / f"{name}.png", optimize=True)
    wide, icon = Image.new("RGBA", (1240, 600)), draw(320)
    wide.paste(icon, ((1240 - 320) // 2, (600 - 320) // 2), icon)
    wide.save(store / "Assets" / "Wide310x150Logo.png", optimize=True)
    draw(1080).save(store / "listing-icon-1080.png", optimize=True)


if __name__ == "__main__":
    main()
