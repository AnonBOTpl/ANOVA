"""Generate NSIS installer artwork (sidebar + header BMPs) from app/icon.png.

Style: warm graphite, amber galaxy core, cyan/violet accents (ANOVA identity).
Run from repo root:  python app/scripts/make-nsis-art.py
Outputs: app/src-tauri/nsis/sidebar.bmp (164x314), header.bmp (150x57)
"""
import random
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parents[2]
ICON = ROOT / "app" / "icon.png"
OUT = ROOT / "app" / "src-tauri" / "nsis"
OUT.mkdir(parents=True, exist_ok=True)

GRAPHITE_TOP = (23, 20, 15)
GRAPHITE_BOTTOM = (10, 12, 20)
AMBER = (245, 166, 35)
SILVER = (232, 230, 225)
MUTED = (168, 162, 150)


def font(size, bold=False):
    names = ["arialbd.ttf"] if bold else ["arial.ttf"]  # Segoe renders tofu boxes via PIL on this Windows
    for name in names:
        p = Path("C:/Windows/Fonts") / name
        if p.exists():
            return ImageFont.truetype(str(p), size)
    return ImageFont.load_default()


def gradient(w, h, top, bottom):
    img = Image.new("RGB", (w, h))
    d = ImageDraw.Draw(img)
    for y in range(h):
        t = y / max(h - 1, 1)
        d.line([(0, y), (w, y)], fill=tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3)))
    return img


def stars(img, count, seed=7):
    rnd = random.Random(seed)
    d = ImageDraw.Draw(img)
    w, h = img.size
    for _ in range(count):
        x, y = rnd.randrange(w), rnd.randrange(h)
        r = rnd.choice([0, 0, 0, 1])
        c = rnd.choice([(255, 240, 210), (190, 220, 255), (220, 200, 255), (255, 255, 255)])
        b = rnd.uniform(0.25, 0.95)
        col = tuple(int(v * b) for v in c)
        d.ellipse([x - r, y - r, x + r, y + r], fill=col)
    return img


def nebula(img):
    """Soft cyan (bottom-left) and violet (top-right) glows."""
    w, h = img.size
    glow = Image.new("RGB", (w, h), (0, 0, 0))
    d = ImageDraw.Draw(glow)
    d.ellipse([-w * 0.7, h * 0.55, w * 0.45, h * 1.25], fill=(0, 60, 80))
    d.ellipse([w * 0.45, -h * 0.35, w * 1.6, h * 0.4], fill=(45, 20, 80))
    glow = glow.filter(ImageFilter.GaussianBlur(radius=max(w, h) // 6))
    return Image.blend(img, Image.blend(img, glow, 0.55), 0.5)


def galaxy(size):
    icon = Image.open(ICON).convert("RGBA")
    # trim transparent border so the galaxy fills the frame
    bbox = icon.getchannel("A").getbbox()
    if bbox:
        icon = icon.crop(bbox)
    return icon.resize((size, size), Image.LANCZOS)


def spaced_text(draw, cx, y, text, fnt, fill, spacing=4):
    widths = [draw.textlength(ch, font=fnt) for ch in text]
    total = sum(widths) + spacing * (len(text) - 1)
    x = cx - total / 2
    for ch, wd in zip(text, widths):
        draw.text((x, y), ch, font=fnt, fill=fill)
        x += wd + spacing
    return total


def sidebar():
    w, h = 164, 314
    img = nebula(gradient(w, h, GRAPHITE_TOP, GRAPHITE_BOTTOM))
    img = stars(img, 140)
    g = galaxy(150)
    img.paste(g, ((w - 150) // 2, 26), g)
    d = ImageDraw.Draw(img)
    spaced_text(d, w / 2, 196, "ANOVA", font(25, bold=True), SILVER, spacing=6)
    d.line([(w / 2 - 34, 234), (w / 2 + 34, 234)], fill=AMBER, width=2)
    spaced_text(d, w / 2, 244, "FAST", font(9), MUTED, spacing=3)
    spaced_text(d, w / 2, 258, "STABLE", font(9), MUTED, spacing=3)
    spaced_text(d, w / 2, 272, "MODERN", font(9), MUTED, spacing=3)
    img.save(OUT / "sidebar.bmp")
    print("sidebar.bmp", img.size)


def header():
    w, h = 150, 57
    img = nebula(gradient(w, h, GRAPHITE_TOP, GRAPHITE_BOTTOM))
    img = stars(img, 45, seed=11)
    g = galaxy(54)
    img.paste(g, (w - 58, 1), g)
    d = ImageDraw.Draw(img)
    spaced_text(d, 42, 18, "ANOVA", font(15, bold=True), SILVER, spacing=3)
    d.line([(14, 42), (70, 42)], fill=AMBER, width=2)
    img.save(OUT / "header.bmp")
    print("header.bmp", img.size)


if __name__ == "__main__":
    sidebar()
    header()
