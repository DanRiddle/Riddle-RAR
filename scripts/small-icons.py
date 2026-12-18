"""Makes the small app icon sizes (16-48 px) readable.

At desktop and taskbar sizes the circuit maze in the Riddle Coding badge
shrinks to noise and the "R" disappears. For those sizes this draws a bigger
badge: a gold ring with the "R" from the logo, enlarged. Bigger sizes keep the
full maze from assets/icon.svg.

Run after `npx tauri icon assets/icon.svg`:

    python scripts/small-icons.py
"""

from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
ICONS = ROOT / "src-tauri" / "icons"
LOGO = ROOT / "assets" / "riddle-logo.png"

SMALL = [16, 24, 32, 48]
LARGE = [64, 256]
S = 1024  # work size


def small_master() -> Image.Image:
    base = Image.open(ICONS / "icon.png").convert("RGBA").resize((S, S), Image.LANCZOS)
    # Badge: a dark disc with a thick gold ring, bottom right, over the boxes.
    cx, cy, r = 676, 676, 300
    badge = Image.new("RGBA", (S, S))
    d = ImageDraw.Draw(badge)
    d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=(22, 24, 29, 255))
    ring = 46
    d.ellipse((cx - r + 14, cy - r + 14, cx + r - 14, cy + r - 14), outline=(212, 167, 60, 255), width=ring)
    base.alpha_composite(badge)
    # The "R" in the middle of the logo, cut out and enlarged.
    logo = Image.open(LOGO).convert("RGBA")
    glyph = logo.crop((200, 192, 312, 304))
    size = int(r * 1.2)
    glyph = glyph.resize((size, size), Image.LANCZOS)
    base.alpha_composite(glyph, (cx - size // 2, cy - size // 2 + 4))
    return base


def main() -> None:
    master = small_master()
    big = Image.open(ICONS / "icon.png").convert("RGBA")
    frames = {s: master.resize((s, s), Image.LANCZOS) for s in SMALL}
    frames.update({s: big.resize((s, s), Image.LANCZOS) for s in LARGE})
    frames[32].save(ICONS / "32x32.png")
    master.resize((30, 30), Image.LANCZOS).save(ICONS / "Square30x30Logo.png")
    master.resize((44, 44), Image.LANCZOS).save(ICONS / "Square44x44Logo.png")
    order = sorted(frames)
    frames[256].save(
        ICONS / "icon.ico",
        format="ICO",
        sizes=[(s, s) for s in order],
        append_images=[frames[s] for s in order if s != 256],
    )
    print("small icons written:", ", ".join(f"{s}px" for s in order))


if __name__ == "__main__":
    main()
