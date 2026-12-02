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
TEAL = (19, 152, 166, 255)


def raster(svg, size):
    scale = 8 if size <= 96 else 2
    data = cairosvg.svg2png(bytestring=svg.encode(), output_width=size * scale,
                           output_height=size * scale)
    return Image.open(BytesIO(data)).convert("RGBA").resize((size, size), Image.Resampling.BOX)


def chosen(size, logical=None):
    # Logical @2x resources retain their own optical design.
    files = {(16, 16): "dots-16.png", (16, 32): "dots-16@2x.png",
             (32, 32): "medium-32.png", (32, 64): "medium-32@2x.png",
             (48, 48): "vector-48.png", (48, 96): "vector-48@2x.png"}
    logical = size if logical is None else logical
    name = files.get((logical, size))
    return Image.open(SRC / name).convert("RGBA") if name else raster(SVG, size)


def save(image, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    image.save(path, format="PNG", optimize=False)


def png_bytes(image):
    out = BytesIO()
    image.save(out, format="PNG", optimize=False)
    return out.getvalue()


def ico():
    sizes = (16, 32, 48, 64, 128, 256)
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
            image = chosen(side * scale, side)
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
    ns = "{http://www.w3.org/2000/svg}"
    root = ET.fromstring(SVG)
    for node in list(root):
        if node.get("id") == "body":
            root.remove(node)
    if mono:
        for parent in root.iter():
            for node in list(parent):
                if node.get("id") == "halo":
                    parent.remove(node)
                elif node.get("id") in ("pink-desk", "lime"):
                    node.set("stroke", "#ffffff")
    return ET.tostring(root, encoding="unicode")


def android():
    # Center the motif in the 66dp diameter guaranteed safe circle of a 108dp layer.
    # A 62% viewport leaves room for stroke antialiasing; verify the actual pixels.
    for density, legacy, layer in (("mdpi", 48, 108), ("hdpi", 72, 162),
                                    ("xhdpi", 96, 216), ("xxhdpi", 144, 324),
                                    ("xxxhdpi", 192, 432)):
        dest = RES / f"mipmap-{density}"
        save(chosen(legacy), dest / "ic_launcher.png")
        for mono, name in ((False, "foreground"), (True, "monochrome")):
            inner = round(layer * 0.62)
            glyph = raster(foreground_svg(mono), inner)
            canvas = Image.new("RGBA", (layer, layer))
            offset = (layer - inner) // 2
            canvas.alpha_composite(glyph, (offset, offset))
            radius = layer * 33 / 108
            assert all(math.hypot(x + .5 - layer / 2, y + .5 - layer / 2) <= radius
                       for y in range(layer) for x in range(layer)
                       if canvas.getpixel((x, y))[3] > 16), "adaptive motif exceeds safe circle"
            save(canvas, dest / f"ic_launcher_{name}.png")


def main():
    ico()
    save(chosen(128), HERE / "linux/window-icon.png")
    iconset()
    android()


if __name__ == "__main__":
    main()
