"""Lay the rendered backgrounds out on one sheet, each with its name.

    python3 tools/blender/contact_sheet.py [OUT]

Reads the scenes and their order from src/backgrounds.rs and the pictures
from assets/backgrounds/, and writes media/backgrounds.webp (the picture in
the README) unless told otherwise. Needs Pillow.
"""

import os
import re
import sys

from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.join(HERE, "..", "..")
COLUMNS, WIDTH, HEIGHT, GAP, LABEL = 4, 440, 275, 22, 40


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(REPO, "media", "backgrounds.webp")
    catalog = open(os.path.join(REPO, "src", "backgrounds.rs")).read()
    scenes = re.findall(r'scene!\("([^"]+)", "([^"]+)"\)', catalog)
    rows = (len(scenes) + COLUMNS - 1) // COLUMNS
    font = ImageFont.truetype(os.path.join(REPO, "assets", "fonts", "Inter.ttf"), 22)
    try:
        font.set_variation_by_axes([14, 500])   # optical size, weight
    except OSError:
        pass
    sheet = Image.new("RGBA", (COLUMNS * WIDTH + (COLUMNS - 1) * GAP, rows * (HEIGHT + LABEL) + (rows - 1) * 8), (0, 0, 0, 0))
    draw = ImageDraw.Draw(sheet)
    # Rounded corners, drawn large and scaled down so their edge is smooth.
    mask = Image.new("L", (WIDTH * 4, HEIGHT * 4), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, WIDTH * 4 - 1, HEIGHT * 4 - 1), 18 * 4, fill=255)
    mask = mask.resize((WIDTH, HEIGHT), Image.LANCZOS)
    for i, (name, file) in enumerate(scenes):
        x, y = (i % COLUMNS) * (WIDTH + GAP), (i // COLUMNS) * (HEIGHT + LABEL + 8)
        picture = Image.open(os.path.join(REPO, "assets", "backgrounds", file)).convert("RGB").resize((WIDTH, HEIGHT), Image.LANCZOS)
        sheet.paste(picture, (x, y), mask)
        # A grey that reads on a light page and on a dark one.
        draw.text((x + (WIDTH - draw.textlength(name, font=font)) / 2, y + HEIGHT + 8), name, font=font, fill=(128, 134, 148, 255))
    sheet.save(out, quality=88, method=6)
    print(f"wrote {out}: {len(scenes)} scenes, {sheet.size[0]}x{sheet.size[1]}")


main()
