#!/usr/bin/env python3
"""Build hand-drawn small icons and a comparison with icon17.

Requires Python 3 and ImageMagick's convert for the comparison sheet.
The icon PNGs themselves use only the Python standard library.
"""
from pathlib import Path
import struct
import subprocess
import zlib

HERE = Path(__file__).resolve().parent
REFERENCE = HERE.parent / "icon17"
PALETTE = {
    ".": (0, 0, 0, 0),
    "T": (0x13, 0x98, 0xa6, 255),
    "P": (0xff, 0xd4, 0xe0, 255),
    "L": (0xc0, 0xff, 0x00, 255),
}

# Each character is one pixel: transparent, teal, pink, or lime.
GRID_16 = """
.TTTTTTTTTTTTTT.
TTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTT
TTTLLLLLLLLLLTTT
TTTTLTTTTTTLTTTT
TTTPTLTPPTLTPTTT
TTTTPTLTTLTPTTTT
TTTTTPTLLTPTTTTT
TTTTTTLTTLTTTTTT
TTTTTLTTTTLTTTTT
TTTTLTPTTPTLTTTT
TTTLTPPTTPPTLTTT
TTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTT
.TTTTTTTTTTTTTT.
"""

GRID_32 = """
..TTTTTTTTTTTTTTTTTTTTTTTTTTTT..
.TTTTTTTTTTTTTTTTTTTTTTTTTTTTTT.
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTLLLLLLLLLLLLLLLLLLLLLLTTTTT
TTTTTLLLLLLLLLLLLLLLLLLLLLLTTTTT
TTTTTLLLLLLLLLLLLLLLLLLLLLLTTTTT
TTTTTTTLLTTTTTTTTTTTTTTLLTTTTTTT
TTTTTPPTLLLTPPPPPPPPTLLLTPPTTTTT
TTTTTPPPTLLLTPPPPPPTLLLTPPPTTTTT
TTTTTTPPTTTLLTTTTTTLLTTTPPTTTTTT
TTTTTTTPPTTTLLTTTTLLTTTPPTTTTTTT
TTTTTTTTPPTTTLLTTLLTTTTPTTTTTTTT
TTTTTTTTTPTTTTLLLLTTTTPPTTTTTTTT
TTTTTTTTTPPTTTLLLLTTTPPTTTTTTTTT
TTTTTTTTTTPPTLLLLLLTPPTTTTTTTTTT
TTTTTTTTTTTTLLTTTTLLTTTTTTTTTTTT
TTTTTTTTTTTLLTTTTTTLLTTTTTTTTTTT
TTTTTTTTTTLLTPTTTTTTLLTTTTTTTTTT
TTTTTTTTLLLTTPTTTTPPTLLLTTTTTTTT
TTTTTTTLLLTTTPPTTTPTTTLLLTTTTTTT
TTTTTTLLTTTTTTPTTPPTTTTTLLTTTTTT
TTTTTLLTTPPPPPPTTPPPPPPTTLLTTTTT
TTTTTLTTTPPPPPPTTPPPPPPTTTLTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
TTTTTTTTTTTTTTTTTTTTTTTTTTTTTTTT
.TTTTTTTTTTTTTTTTTTTTTTTTTTTTTT.
..TTTTTTTTTTTTTTTTTTTTTTTTTTTT..
"""


def chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def save_grid(grid, size, scale, destination):
    rows = grid.strip().splitlines()
    assert len(rows) == size and all(len(row) == size for row in rows)
    raw = bytearray()
    for row in rows:
        pixels = b"".join(bytes(PALETTE[pixel]) * scale for pixel in row)
        for _ in range(scale):
            raw.extend(b"\0" + pixels)
    width = size * scale
    header = struct.pack(">IIBBBBB", width, width, 8, 6, 0, 0, 0)
    destination.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def comparison():
    # Four rows: each size on light and dark, each with native and 8x views.
    args = ["convert", "-size", "820x1300", "xc:#eef1f2",
            "-font", "DejaVu-Sans", "-pointsize", "16"]
    for row, (size, dark) in enumerate(((16, False), (16, True), (32, False), (32, True))):
        y = row * 325
        bg, fg = ("#17222b", "#ffffff") if dark else ("#ffffff", "#17222b")
        args += ["-fill", bg, "-draw", f"rectangle 0,{y} 819,{y + 324}",
                 "-fill", fg, "-draw", f"text 16,{y + 24} '{size}px / {'dark' if dark else 'light'}'",
                 "-pointsize", "13"]
        for x, label in ((20, "dots 1x"), (110, "icon17 1x"), (220, "dots 8x"), (520, "icon17 8x")):
            args += ["-draw", f"text {x},{y + 48} '{label}'"]
        for x, source, scale in ((20, HERE / f"icon-{size}.png", 1),
                                  (110, REFERENCE / f"icon-{size}.png", 1),
                                  (220, HERE / f"icon-{size}.png", 8),
                                  (520, REFERENCE / f"icon-{size}.png", 8)):
            args += ["(", str(source), "-filter", "point", "-resize", f"{size * scale}x{size * scale}!", ")",
                     "-geometry", f"+{x}+{y + 58}", "-composite"]
        args += ["-pointsize", "16"]
    args.append(str(HERE / "compare.png"))
    subprocess.run(args, check=True)


def main():
    for size, grid in ((16, GRID_16), (32, GRID_32)):
        save_grid(grid, size, 1, HERE / f"icon-{size}.png")
        save_grid(grid, size, 2, HERE / f"icon-{size}@2x.png")
    comparison()


if __name__ == "__main__":
    main()
