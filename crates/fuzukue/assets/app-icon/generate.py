#!/usr/bin/env python3
"""Regenerate the app icons. Requires Pillow and CairoSVG."""
from io import BytesIO
from pathlib import Path
import math
import struct
import xml.etree.ElementTree as ET

import cairosvg
from PIL import Image

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
SRC = HERE / "src"
RES = ROOT / "android/app/src/main/res"
SVG = (SRC / "icon.svg").read_text(encoding="utf-8")
SMALL_SIZES = (16, 20, 24, 32, 40, 48)


def raster(svg, size, *, background=None):
    scale = 8 if size <= 96 else 2
    data = cairosvg.svg2png(bytestring=svg.encode(), output_width=size * scale,
                           output_height=size * scale, background_color=background)
    return Image.open(BytesIO(data)).convert("RGBA").resize((size, size), Image.Resampling.BOX)


def chosen(size):
    # Use the optically tuned artwork at its native physical pixel size.
    if size in SMALL_SIZES:
        return Image.open(SRC / f"small-{size}.png").convert("RGBA")
    return raster(SVG, size)


def save(image, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    image.save(path, format="PNG", optimize=False)


def png_bytes(image):
    out = BytesIO()
    image.save(out, format="PNG", optimize=False)
    return out.getvalue()


def ico():
    sizes = (*SMALL_SIZES, 64, 128, 256)
    data = [png_bytes(chosen(n)) for n in sizes]
    offset = 6 + 16 * len(sizes)
    entries = []
    for n, payload in zip(sizes, data):
        entries.append(struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(payload), offset))
        offset += len(payload)
    (HERE / "windows/fuzukue.ico").write_bytes(
        struct.pack("<HHH", 0, 1, len(sizes)) + b"".join(entries) + b"".join(data))


def iconset():
    chunks = []
    types = {(16, 1): b"icp4", (16, 2): b"ic11", (32, 1): b"icp5",
             (32, 2): b"ic12", (128, 1): b"ic07", (128, 2): b"ic13",
             (256, 1): b"ic08", (256, 2): b"ic14",
             (512, 1): b"ic09", (512, 2): b"ic10"}
    for side in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            image = chosen(side * scale)
            if side >= 128:
                pixels = side * scale
                inner = round(pixels * (1 - 2 * 81 / 1024))
                image = image.resize((inner, inner), Image.Resampling.LANCZOS)
                canvas = Image.new("RGBA", (pixels, pixels))
                canvas.alpha_composite(image, ((pixels - inner) // 2, (pixels - inner) // 2))
                image = canvas
            suffix = "@2x" if scale == 2 else ""
            path = HERE / f"macos/fuzukue.iconset/icon_{side}x{side}{suffix}.png"
            save(image, path)
            data = png_bytes(image)
            chunks.append(types[(side, scale)] + struct.pack(">I", len(data) + 8) + data)
    body = b"".join(chunks)
    (HERE / "macos/fuzukue.icns").write_bytes(b"icns" + struct.pack(">I", len(body) + 8) + body)


def foreground_svg(mono=False):
    root = ET.fromstring(SVG)
    for parent in root.iter():
        for node in list(parent):
            if node.get("id") == "body":
                parent.remove(node)
            elif mono and node.get("id") == "halo":
                node.set("stroke", "#000000")
            elif mono:
                for attr in ("fill", "stroke"):
                    if node.get(attr) in ("#ffd4e0", "#c0ff00"):
                        node.set(attr, "#ffffff")
    return ET.tostring(root, encoding="unicode")


def android():
    # The halo reaches farther above center than the feet do below it. Shift
    # both layers down together so they fit the same 66 dp safe circle.
    for density, legacy, layer in (("mdpi", 48, 108), ("hdpi", 72, 162),
                                    ("xhdpi", 96, 216), ("xxhdpi", 144, 324),
                                    ("xxxhdpi", 192, 432)):
        dest = RES / f"mipmap-{density}"
        save(chosen(legacy), dest / "ic_launcher.png")
        inner = 2 * round(layer * 0.55 / 2)
        offset = (layer - inner) // 2
        position = (offset, offset + round(layer * 0.03))
        radius = layer * 33 / 108
        for mono, name in ((False, "foreground"), (True, "monochrome")):
            if mono:
                # Black marks the transparent areas, including the halo that
                # occludes the pink paths beneath the lime stroke.
                mask = raster(foreground_svg(mono), inner, background="#000000").getchannel("R")
                glyph = Image.new("RGBA", mask.size, "white")
                glyph.putalpha(mask)
            else:
                glyph = raster(foreground_svg(), inner)
            canvas = Image.new("RGBA", (layer, layer))
            canvas.alpha_composite(glyph, position)
            alpha = canvas.getchannel("A")
            assert all(
                math.hypot(x + 0.5 - layer / 2, y + 0.5 - layer / 2) <= radius
                for y in range(layer) for x in range(layer) if alpha.getpixel((x, y))
            ), f"Android {density} {name} exceeds the adaptive safe circle"
            save(canvas, dest / f"ic_launcher_{name}.png")


def main():
    ico()
    save(chosen(128), HERE / "linux/window-icon.png")
    iconset()
    android()


if __name__ == "__main__":
    main()
