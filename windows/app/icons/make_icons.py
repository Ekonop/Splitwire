"""Draws Splitwire's icons with Pillow: python3 make_icons.py (writes next to this file).

App icon: a blue shield with a white "split wire" glyph, as icon.ico (16-256) and PNGs.
Tray icons: a filled shield whose colour carries the state, with a white glyph, so they
read on both the light and the dark Windows 11 taskbar (tray icons are not template
images there):
  tray-off      grey, slash          tray-working  blue, three dots
  tray-on       green, check         tray-partial  orange, exclamation mark
  tray-error    red, cross
"""

import os
from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
SS = 8  # supersampling factor


def bez(p0, p1, p2, p3, n=24):
    out = []
    for i in range(n + 1):
        t = i / n
        a = (1 - t) ** 3
        b = 3 * (1 - t) ** 2 * t
        c = 3 * (1 - t) * t ** 2
        d = t ** 3
        out.append((a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
                    a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1]))
    return out


def shield(inset=0.0):
    """Shield outline in unit coordinates (x right, y down)."""
    l, r = 0.12 + inset, 0.88 - inset
    top, shoulder = 0.05 + inset, 0.17 + inset * 0.6
    side_end = 0.50
    bottom = 0.96 - inset * 1.3
    left = bez((0.5, top), (0.36, 0.13 + inset * 0.5), (0.22, shoulder), (l, shoulder))
    left += bez((l, shoulder), (l, 0.30), (l, 0.40), (l, side_end))
    left += bez((l, side_end), (l, 0.74), (0.32, 0.88), (0.5, bottom))
    right = [(1 - x, y) for (x, y) in reversed(left)]
    return left + right


def canvas(size):
    s = size * SS
    return Image.new("RGBA", (s, s), (0, 0, 0, 0)), s


def scaled(pts, s, pad=0.0):
    return [(pad * s + x * s * (1 - 2 * pad), pad * s + y * s * (1 - 2 * pad)) for (x, y) in pts]


def finish(img, size):
    return img.resize((size, size), Image.LANCZOS)


def line(d, s, pts, w, fill=(255, 255, 255, 255)):
    p = [(x * s, y * s) for (x, y) in pts]
    d.line(p, fill=fill, width=int(w * s), joint="curve")
    r = w * s / 2
    for (x, y) in (p[0], p[-1]):
        d.ellipse((x - r, y - r, x + r, y + r), fill=fill)


def app_icon(size):
    img, s = canvas(size)
    pad = 0.02
    # Vertical gradient fill through a mask.
    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).polygon(scaled(shield(), s, pad), fill=255)
    grad = Image.new("RGBA", (s, s))
    gd = ImageDraw.Draw(grad)
    top, bot = (0x3A, 0x96, 0xF0), (0x00, 0x52, 0xB0)
    for y in range(s):
        t = y / (s - 1)
        gd.line([(0, y), (s, y)], fill=tuple(int(top[i] + (bot[i] - top[i]) * t) for i in range(3)) + (255,))
    img.paste(grad, (0, 0), mask)
    d = ImageDraw.Draw(img)
    w = 0.085 if size >= 32 else 0.12
    # Split wire: one strand up from the bottom that forks in two.
    line(d, s, [(0.5, 0.80), (0.5, 0.52)], w)
    line(d, s, bez((0.5, 0.55), (0.5, 0.42), (0.33, 0.40), (0.33, 0.27), 16), w)
    line(d, s, bez((0.5, 0.55), (0.5, 0.42), (0.67, 0.40), (0.67, 0.27), 16), w)
    return finish(img, size)


STATES = {
    "off": ((0x8A, 0x8A, 0x8A), "slash"),
    "working": ((0x1E, 0x7F, 0xD8), "dots"),
    "on": ((0x16, 0xA3, 0x4A), "check"),
    "partial": ((0xF0, 0x8C, 0x00), "bang"),
    "error": ((0xE0, 0x3A, 0x3A), "cross"),
}


def tray_icon(size, color, glyph):
    img, s = canvas(size)
    d = ImageDraw.Draw(img)
    d.polygon(scaled(shield(), s, 0.0), fill=color + (255,))
    w = 0.13 if size <= 20 else 0.11
    if glyph == "check":
        line(d, s, [(0.31, 0.50), (0.45, 0.64), (0.70, 0.36)], w)
    elif glyph == "cross":
        line(d, s, [(0.34, 0.33), (0.66, 0.65)], w)
        line(d, s, [(0.66, 0.33), (0.34, 0.65)], w)
    elif glyph == "bang":
        line(d, s, [(0.5, 0.27), (0.5, 0.52)], w)
        r = w * s * 0.62
        d.ellipse((0.5 * s - r, 0.70 * s - r, 0.5 * s + r, 0.70 * s + r), fill=(255, 255, 255, 255))
    elif glyph == "slash":
        line(d, s, [(0.30, 0.30), (0.70, 0.70)], w)
    elif glyph == "dots":
        r = w * s * 0.62
        for x in (0.30, 0.5, 0.70):
            d.ellipse((x * s - r, 0.47 * s - r, x * s + r, 0.47 * s + r), fill=(255, 255, 255, 255))
    return finish(img, size)


def main():
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    imgs = {n: app_icon(n) for n in sizes}
    imgs[256].save(os.path.join(HERE, "icon.ico"), sizes=[(n, n) for n in sizes],
                   append_images=[imgs[n] for n in sizes[:-1]])
    app_icon(512).save(os.path.join(HERE, "icon.png"))
    imgs[32].save(os.path.join(HERE, "32x32.png"))
    imgs[128].save(os.path.join(HERE, "128x128.png"))
    imgs[256].save(os.path.join(HERE, "128x128@2x.png"))
    for name, (color, glyph) in STATES.items():
        # 32 px: Windows picks the small-icon size (16 at 100 %, 32 at 200 %) and scales.
        tray_icon(32, color, glyph).save(os.path.join(HERE, f"tray-{name}.png"))


if __name__ == "__main__":
    main()
