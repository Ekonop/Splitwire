"""Draws every Splitwire icon from one mark: python3 brand/make_icons.py (needs Pillow; macOS
for the .icns).

The mark is a shield with a forked "split wire" cut out of it, on a 24-unit grid. It is the
same shape as Android's vector (android/app/src/main/res/values/strings.xml,
path_brand_shield) and the macOS menu bar icon (Sources/Brand.swift):

  shield  M12,2 L4,5 V11 C4,16.05 7.41,20.76 12,22 C16.59,20.76 20,16.05 20,11 V5 Z
  fork    a 2.4-wide stroke with round ends: (8.2,8.8) - (12,12.6) - (15.8,8.8), and
          (12,12.6) - (12,17.4)

App icon: the white mark on a near-black (#0A0A0A) rounded square, like the Android launcher
icon. Writes:
  brand/icon.png                     1024 px, for the README
  brand/AppIcon.icns                 macOS (build.sh copies it into the app)
  windows/app/icons/icon.ico, *.png  Windows app icon (Tauri)
  windows/app/icons/tray-*.png       Windows tray: the mark filled in the state colour
"""

import os
import shutil
import subprocess
import tempfile
from PIL import Image, ImageDraw, ImageFilter

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
WIN = os.path.join(ROOT, "windows", "app", "icons")
SS = 8  # supersampling

INK = (0x0A, 0x0A, 0x0A)
WHITE = (255, 255, 255)

FORK_W = 2.4
FORK = [[(8.2, 8.8), (12, 12.6), (15.8, 8.8)], [(12, 12.6), (12, 17.4)]]


def bez(p0, p1, p2, p3, n=32):
    pts = []
    for i in range(n + 1):
        t = i / n
        a, b, c, d = (1 - t) ** 3, 3 * (1 - t) ** 2 * t, 3 * (1 - t) * t ** 2, t ** 3
        pts.append((a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
                    a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]))
    return pts


SHIELD = ([(12, 2), (4, 5), (4, 11)]
          + bez((4, 11), (4, 16.05), (7.41, 20.76), (12, 22))[1:]
          + bez((12, 22), (16.59, 20.76), (20, 16.05), (20, 11))[1:]
          + [(20, 5)])


def mark_mask(px, box):
    """Alpha mask (px x px) of the mark scaled into box = (x, y, size) in pixels."""
    x0, y0, size = box
    k = size / 24

    def tr(p):
        return (x0 + p[0] * k, y0 + p[1] * k)

    m = Image.new("L", (px, px), 0)
    d = ImageDraw.Draw(m)
    d.polygon([tr(p) for p in SHIELD], fill=255)
    w = FORK_W * k
    for stroke in FORK:
        pts = [tr(p) for p in stroke]
        d.line(pts, fill=0, width=max(1, round(w)), joint="curve")
        for (x, y) in (pts[0], pts[-1]):
            d.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=0)
    return m


def rounded_tile(px, inset, radius, color):
    tile = Image.new("L", (px, px), 0)
    ImageDraw.Draw(tile).rounded_rectangle((inset, inset, px - inset, px - inset), radius, fill=255)
    img = Image.new("RGBA", (px, px), color + (0,))
    img.putalpha(tile)
    return img


def app_icon(size, inset_frac, radius_frac, mark_frac, shadow=False):
    """The mark on a near-black rounded square. Fractions are of the full canvas."""
    px = size * SS
    inset = inset_frac * px
    img = Image.new("RGBA", (px, px), (0, 0, 0, 0))
    if shadow:
        sh = Image.new("L", (px, px), 0)
        ImageDraw.Draw(sh).rounded_rectangle(
            (inset, inset + 0.012 * px, px - inset, px - inset + 0.012 * px), radius_frac * px, fill=110)
        sh = sh.filter(ImageFilter.GaussianBlur(0.018 * px))
        img.paste(Image.new("RGBA", (px, px), (0, 0, 0, 255)), (0, 0), sh)
    tile = rounded_tile(px, inset, radius_frac * px, INK)
    img.alpha_composite(tile)
    # Faint top highlight so the tile doesn't vanish on dark backgrounds.
    edge = Image.new("L", (px, px), 0)
    ImageDraw.Draw(edge).rounded_rectangle((inset, inset, px - inset, px - inset), radius_frac * px,
                                           outline=40, width=max(1, int(0.004 * px)))
    img.paste(Image.new("RGBA", (px, px), WHITE + (255,)), (0, 0), edge)
    s = mark_frac * px
    mask = mark_mask(px, ((px - s) / 2, (px - s) / 2, s))
    img.paste(Image.new("RGBA", (px, px), WHITE + (255,)), (0, 0), mask)
    return img.resize((size, size), Image.LANCZOS)


def mac_icon(size):
    # Apple's grid: 824 of 1024 for the tile, ~185 corner radius, room for the shadow.
    return app_icon(size, 100 / 1024, 185 / 1024, 0.50, shadow=True)


def win_icon(size):
    # Windows icons go nearly edge to edge; the mark fills more at tiny sizes.
    frac = 0.70 if size <= 24 else 0.62
    return app_icon(size, 0.02, 0.22, frac)


TRAY = {
    "off": (0xA1, 0xA1, 0xAA),      # light grey: nothing on
    "working": (0x71, 0x71, 0x7A),  # mid grey: connecting / checking
    "on": (0x22, 0xC5, 0x5E),       # green: connected, sites open
    "partial": (0xF5, 0x9E, 0x0B),  # amber: some sites blocked
    "error": (0xEF, 0x44, 0x44),    # red: failed
}


def tray_icon(size, color):
    px = size * SS
    img = Image.new("RGBA", (px, px), color + (0,))
    img.putalpha(mark_mask(px, (0, 0, px)))
    return img.resize((size, size), Image.LANCZOS)


def main():
    mac_icon(1024).save(os.path.join(HERE, "icon.png"))

    if shutil.which("iconutil"):
        with tempfile.TemporaryDirectory() as tmp:
            iconset = os.path.join(tmp, "AppIcon.iconset")
            os.mkdir(iconset)
            for pt in (16, 32, 128, 256, 512):
                mac_icon(pt).save(os.path.join(iconset, f"icon_{pt}x{pt}.png"))
                mac_icon(pt * 2).save(os.path.join(iconset, f"icon_{pt}x{pt}@2x.png"))
            subprocess.run(["iconutil", "-c", "icns", iconset, "-o", os.path.join(HERE, "AppIcon.icns")],
                           check=True)

    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    imgs = {n: win_icon(n) for n in sizes}
    imgs[256].save(os.path.join(WIN, "icon.ico"), sizes=[(n, n) for n in sizes],
                   append_images=[imgs[n] for n in sizes[:-1]])
    win_icon(512).save(os.path.join(WIN, "icon.png"))
    imgs[32].save(os.path.join(WIN, "32x32.png"))
    imgs[128].save(os.path.join(WIN, "128x128.png"))
    imgs[256].save(os.path.join(WIN, "128x128@2x.png"))
    for name, color in TRAY.items():
        # 32 px: Windows picks the small-icon size (16 at 100 %, 32 at 200 %) and scales.
        tray_icon(32, color).save(os.path.join(WIN, f"tray-{name}.png"))


if __name__ == "__main__":
    main()
