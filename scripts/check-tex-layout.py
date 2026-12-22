"""Report geometric differences between matching PDF pages. Requires PyMuPDF."""
import argparse
import csv
from collections import Counter
from itertools import zip_longest
from pathlib import Path

import pymupdf


FIELDS = ("width", "height", "title_size", "title_x", "title_y", "body_size",
          "body_y", "rule_y", "rule_width", "rule_thickness", "long_rules",
          "title_baseline", "body_baseline")


def metrics(page):
    """Use Japanese character counts so short math scripts don't dominate the mode."""
    width, height = page.rect.width, page.rect.height
    slide = width > height
    top = height * (0.08 if slide else 0.055)
    bottom = height * (0.93 if slide else 0.9)
    spans = []
    sizes = Counter()
    for block in page.get_text("dict", flags=pymupdf.TEXTFLAGS_DICT & ~pymupdf.TEXT_PRESERVE_IMAGES)["blocks"]:
        for line in block.get("lines", []):
            for run in line["spans"]:
                x, y = run["bbox"][:2]
                if not top <= y <= bottom or not run["text"].strip():
                    continue
                size = round(run["size"], 2)
                count = sum("ぁ" <= c <= "ヿ" or "一" <= c <= "鿿" for c in run["text"])
                if not count:
                    continue
                # Font descriptors can give different bounding boxes for
                # identical placement. Keep the original CSV fields and
                # report the actual text origin of the same run separately.
                spans.append((size, x, y, run["origin"][1]))
                if y > height * (0.21 if slide else 0.09):
                    sizes[size] += count

    result = dict(width=width, height=height)
    if sizes:
        body = sizes.most_common(1)[0][0]
        result["body_size"] = body
        result["body_y"], result["body_baseline"] = min(
            (y, baseline) for size, _, y, baseline in spans if size == body)
        titles = [s for s in spans if s[2] < height * (0.2 if slide else 0.11) and s[0] > 1.15 * body]
        if titles:
            size, x, y, baseline = min(titles, key=lambda t: (-t[0], t[2], t[1]))
            result.update(title_size=size, title_x=x, title_y=y, title_baseline=baseline)

    # Stroke-only paths store the centre line. A filled rectangle has
    # finite height and no stroke. Compare both using the top edge.
    rules = []
    for path in page.get_drawings():
        rect = path["rect"]
        if rect.width < 0.60 * width or rect.height > 3:
            continue
        stroke = path.get("width") or 0
        thickness = rect.height if path.get("fill") is not None else stroke
        y = rect.y0 if path.get("fill") is not None else rect.y0 - stroke / 2
        if 0 < thickness <= 3:
            rules.append((y, rect.width, thickness))
    result["long_rules"] = len(rules)
    band = (0, 0.12) if slide else (0.08, 0.16)
    candidates = [rule for rule in rules if band[0] <= rule[0] / height <= band[1]]
    if candidates:
        y, length, thickness = min(candidates)
        result.update(rule_y=y, rule_width=length, rule_thickness=thickness)
    return {key: round(value, 2) for key, value in result.items()}


def compare(original, converted):
    with pymupdf.open(original) as src, pymupdf.open(converted) as dst:
        for number, pages in enumerate(zip_longest(src, dst), 1):
            row = {"entry": Path(original).stem, "page": number}
            for side, page in zip(("tex", "yu"), pages):
                if page is not None:
                    row.update({f"{side}_{k}": v for k, v in metrics(page).items()})
            yield row


def write_report(pairs, stream):
    fields = ["entry", "page", *(f"{s}_{k}" for k in FIELDS for s in ("tex", "yu"))]
    writer = csv.DictWriter(stream, fieldnames=fields)
    writer.writeheader()
    for original, converted in pairs:
        writer.writerows(compare(original, converted))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pair", nargs=2, action="append", required=True, metavar=("TEX_PDF", "YUMARK_PDF"))
    args = parser.parse_args()
    with args.output.open("x", encoding="utf-8", newline="") as stream:
        write_report(args.pair, stream)
