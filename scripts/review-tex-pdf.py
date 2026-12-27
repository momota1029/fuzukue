"""Compare selected PDF pages at the same physical scale in one offline HTML file.

Requires PyMuPDF. No TeX engine, source files or network connection are needed.
"""
import argparse
import base64
import json
from pathlib import Path
import re

import pymupdf


def selection(specs, nleft, nright):
    def interval(value, count):
        match = re.fullmatch(r"([1-9][0-9]*)(?:-([1-9][0-9]*))?", value)
        if not match:
            raise ValueError(f"expected a page or a range, got {value!r}")
        first, last = int(match[1]), int(match[2] or match[1])
        if not first <= last <= count:
            raise ValueError(f"range {value!r} is outside 1-{count} or reversed")
        return range(first, last + 1)

    pairs = {}
    for spec in specs:
        left, sep, right = spec.partition(":")
        a = interval(left, nleft)
        b = interval(right if sep else left, nright)
        if len(a) != len(b):
            raise ValueError(f"ranges must have the same length in {spec!r}")
        for pair in zip(a, b):
            pairs[pair] = None
    if not pairs:
        raise ValueError("select at least one page")
    return list(pairs)


def review(original, result, output, specs):
    if output.suffix.lower() != ".html":
        raise ValueError("use an .html destination")
    template = Path(__file__).with_name("tex-review.html").read_text(encoding="utf-8")
    before, after = template.split("<!-- selected pages -->")
    with pymupdf.open(original) as left, pymupdf.open(result) as right:
        if any(not doc.is_pdf or doc.needs_pass for doc in (left, right)):
            raise ValueError("both inputs must be readable PDF files")
        pairs = selection(specs, len(left), len(right))
        # Only numeric dimensions, page numbers and re-rendered pixels
        # enter the viewer. No paths, document metadata or PDF actions.
        with output.open("x", encoding="utf-8", newline="\n") as stream:
            try:
                stream.write(before)
                index = []
                images = {}
                for a, b in pairs:
                    pages = left[a - 1], right[b - 1]
                    # Use one raster scale for both pages, including different
                    # crop boxes, rotation and landscape/portrait comparisons.
                    extent = max(max(p.rect.width, p.rect.height) for p in pages)
                    scale = min(2.0, 3072 / extent)
                    pair = []
                    for side, page in enumerate(pages):
                        key = side, page.number, scale
                        if key not in images:
                            ident = len(images)
                            bitmap = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale),
                                                     annots=False, alpha=False)
                            data = base64.b64encode(bitmap.tobytes("png")).decode("ascii")
                            stream.write(f'<script type="image/png" id="img{ident}">{data}</script>\n')
                            images[key] = dict(id=ident, page=page.number + 1,
                                               w=page.rect.width, h=page.rect.height)
                        pair.append(images[key])
                    index.append(pair)
                stream.write('<script type="application/json" id="pairs">')
                json.dump(index, stream, allow_nan=False, separators=(",", ":"))
                stream.write("</script>\n" + after)
                stream.flush()
            except BaseException:
                stream.close()
                output.unlink(missing_ok=True)
                raise
    return len(pairs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("original", type=Path)
    parser.add_argument("result", type=Path)
    parser.add_argument("output", type=Path, help="new .html file")
    parser.add_argument("--pages", nargs="+", default=["1"], metavar="N[-M][:N[-M]]",
                        help="one-based page pairs, e.g. 1 3-5 9:10 17-18:18-19")
    args = parser.parse_args()
    try:
        count = review(args.original, args.result, args.output, args.pages)
    except (OSError, RuntimeError, ValueError, pymupdf.FileDataError) as exc:
        parser.error(str(exc))
    print(f"{args.output} ({count} page pairs)")


if __name__ == "__main__":
    main()
