"""Cut the icon's smaller sizes from the 1024 px renders.

    python3 tools/blender/icon_sizes.py

Reads assets/icon/heartkelp.png (written by icon.py) and writes
assets/icon/hicolor/<size>x<size>/apps/heartkelp.png for the sizes a
desktop asks for. The render keeps a margin around the object; the small
sizes are cut closer to it, where every pixel counts. Needs Pillow.
"""

import os

from PIL import Image

SIZES = (16, 24, 32, 48, 64, 128, 256, 512)
HERE = os.path.dirname(os.path.abspath(__file__))
ICONS = os.path.join(HERE, "..", "..", "assets", "icon")


def framed(image, margin):
    """The object centred in a square, with `margin` (a fraction of the
    side) of clear space around it."""
    box = image.getbbox()
    content = image.crop(box)
    side = round(max(content.size) / (1.0 - 2.0 * margin))
    square = Image.new("RGBA", (side, side), (0, 0, 0, 0))
    square.alpha_composite(content, ((side - content.width) // 2, (side - content.height) // 2))
    return square


def main():
    source = Image.open(os.path.join(ICONS, "heartkelp.png")).convert("RGBA")
    for size in SIZES:
        # Less air around it when there are few pixels to spend.
        margin = 0.02 if size <= 48 else 0.05
        out = os.path.join(ICONS, "hicolor", f"{size}x{size}", "apps")
        os.makedirs(out, exist_ok=True)
        framed(source, margin).resize((size, size), Image.LANCZOS).save(os.path.join(out, "heartkelp.png"), optimize=True)
        print(f"wrote {size}x{size}")


main()
