"""Measure origins of corresponding Japanese glyphs in TeX and Yumark PDFs.

Compare the same numbered pages at physical size, without translation or
registration. Matching ignores coordinates. Header and footer order can
differ between PDF producers, so match them separately from flowing text.
"""
import argparse
import csv
import difflib
import math
import statistics
from collections import defaultdict
from dataclasses import dataclass
from itertools import zip_longest
from pathlib import Path

import pymupdf


@dataclass(frozen=True, slots=True)
class Origin:
    char: str
    x: float
    y: float
    size: float
    color: int


def japanese(ch):
    return ("ぁ" <= ch <= "ヿ" or "一" <= ch <= "鿿" or
            "㐀" <= ch <= "䶿" or ch in "々〇〆")


def origins(page):
    result = defaultdict(list)
    if page is None:
        return result
    height = page.rect.height
    slide = page.rect.width > height
    flags = pymupdf.TEXTFLAGS_RAWDICT & ~pymupdf.TEXT_PRESERVE_IMAGES
    for block in page.get_text("rawdict", flags=flags)["blocks"]:
        for line in block.get("lines", ()):
            for run in line["spans"]:
                for ch in run["chars"]:
                    c = ch["c"]
                    if not japanese(c):
                        continue
                    x, y = ch["origin"]
                    region = "slide" if slide else (
                        "head" if y < 0.055 * height else
                        "foot" if y > 0.95 * height else "body"
                    )
                    result[region].append(Origin(c, x, y, run["size"], run["color"]))
    return result


def correspond(a, b):
    """Use disjoint, ordered substrings. Exclude isolated chance matches."""
    matcher = difflib.SequenceMatcher(None, "".join(o.char for o in a),
                                     "".join(o.char for o in b), autojunk=False)
    for i, j, length in matcher.get_matching_blocks():
        if length < 4 and length != len(a):
            continue
        yield from zip(a[i:i+length], b[j:j+length])


def percentile(ordered, p):
    if not ordered:
        return None
    return ordered[math.ceil(len(ordered) * p) - 1]


def summary(pairs):
    result = {"matched": len(pairs)}
    for attr in ("x", "y", "size"):
        distances = sorted(abs(getattr(a, attr) - getattr(b, attr)) for a, b in pairs)
        for q in (50, 90, 99, 100):
            value = percentile(distances, q / 100)
            result[f"{attr}_p{q}"] = None if value is None else round(value, 4)
    for limit in (0.1, 1, 5):
        result[f"within_{limit}pt"] = sum(
            abs(a.x - b.x) <= limit and abs(a.y - b.y) <= limit for a, b in pairs)
    result["same_ink"] = sum(a.color == b.color for a, b in pairs)
    return result


def line_errors(pairs):
    """One row per source baseline, including lines split on the new page."""
    lines = defaultdict(list)
    for before, after in pairs:
        lines[round(before.y, 2)].append((before, after))
    for y, group in sorted(lines.items()):
        if len(group) < 2:
            continue
        start, target = min(group, key=lambda p: p[0].x)
        yield {
            "tex_baseline": y,
            "tex_x": round(start.x, 3),
            "matched": len(group),
            "yu_baselines": len({round(b.y, 2) for _, b in group}),
            "first_dx": round(target.x - start.x, 3),
            "median_dy": round(statistics.median(b.y - a.y for a, b in group), 3),
        }


def pages(original, converted):
    name = Path(original).stem
    with pymupdf.open(original) as old, pymupdf.open(converted) as new:
        for i, (a, b) in enumerate(zip_longest(old, new), 1):
            left, right = origins(a), origins(b)
            for region in sorted(left.keys() | right.keys()):
                source, output = left[region], right[region]
                matches = list(correspond(source, output))
                yield (dict(entry=name, page=i, region=region,
                            tex_glyphs=len(source), yu_glyphs=len(output)), matches)


def report(pairs, stream, details=None):
    fields = ["entry", "page", "region", "tex_glyphs", "yu_glyphs", *summary([])]
    writer = csv.DictWriter(stream, fieldnames=fields)
    writer.writeheader()
    if details:
        lines = csv.DictWriter(details, fieldnames=[
            "entry", "page", "region", "tex_baseline", "tex_x", "matched",
            "yu_baselines", "first_dx", "median_dy"])
        lines.writeheader()
    for old, new in pairs:
        for row, matches in pages(old, new):
            writer.writerow({**row, **summary(matches)})
            if details:
                for line in line_errors(matches):
                    lines.writerow({k: row[k] for k in ("entry", "page", "region")} | line)


if __name__ == "__main__":
    from contextlib import ExitStack

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--lines", type=Path)
    parser.add_argument("--pair", action="append", nargs=2, required=True,
                        metavar=("TEX_PDF", "YUMARK_PDF"))
    args = parser.parse_args()
    with ExitStack() as stack:
        output = stack.enter_context(args.output.open("x", newline="", encoding="utf8"))
        details = None
        if args.lines:
            details = stack.enter_context(args.lines.open("x", newline="", encoding="utf8"))
        report(args.pair, output, details)
