#!/usr/bin/env python3
"""Draw assets/map/world.png, the offline map behind a photo's location pin.

Source: Natural Earth 1:50m vectors, release v5.1.2 (public domain,
https://www.naturalearthdata.com/about/terms-of-use/). Download these from
https://github.com/nvkelso/natural-earth-vector/tree/v5.1.2/geojson into one folder:

    ne_50m_land.geojson
    ne_50m_lakes.geojson
    ne_50m_admin_0_boundary_lines_land.geojson

Then run: python3 assets/map/generate.py <folder>   (needs Pillow)

The result is an equirectangular grayscale image: 0 is water, 150 is land and
255 is a country border. The app uses it as coverage and picks the colors.
"""
import json
import sys
from pathlib import Path

from PIL import Image, ImageDraw

WIDTH, HEIGHT, SCALE = 2048, 1024, 4
LAND, BORDER = 150, 255


def shapes(folder, name):
    data = json.loads((folder / f"ne_50m_{name}.geojson").read_text(encoding="utf-8"))
    for feature in data["features"]:
        geometry = feature["geometry"]
        parts = geometry["coordinates"]
        yield from parts if geometry["type"].startswith("Multi") else [parts]


def place(line):
    x, y = WIDTH * SCALE / 360, HEIGHT * SCALE / 180
    return [((lon + 180) * x, (90 - lat) * y) for lon, lat, *_ in line]


def main():
    folder = Path(sys.argv[1])
    image = Image.new("L", (WIDTH * SCALE, HEIGHT * SCALE), 0)
    draw = ImageDraw.Draw(image)
    for name, fill in (("land", LAND), ("lakes", 0)):
        for outline, *holes in shapes(folder, name):
            draw.polygon(place(outline), fill=fill)
            for hole in holes:
                draw.polygon(place(hole), fill=LAND - fill)
    for line in shapes(folder, "admin_0_boundary_lines_land"):
        draw.line(place(line), fill=BORDER, width=SCALE)
    out = Path(__file__).with_name("world.png")
    image = image.resize((WIDTH, HEIGHT), Image.Resampling.BOX)
    image.quantize(16).convert("L").save(out, optimize=True)


if __name__ == "__main__":
    main()
