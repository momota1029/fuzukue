"""Render real manuscripts and pair pages for visual review. Requires pypdf and Poppler."""
import argparse
import csv
import json
import subprocess
import unicodedata
from collections import Counter, defaultdict
from pathlib import Path

from pypdf import PdfReader, PdfWriter, Transformation


def sample(entry, original, output, converter, pages, images=False):
    flags = ["--images"] if images else []
    subprocess.run([converter, entry, "--out", output, "--pdf", "--no-reference", *flags], check=True)
    return pair_existing(entry, original, output, pages)


def page_text_report(original, result, path):
    """Find pagination shifts, not mathematical or visual equivalence."""
    def fingerprints(pdf):
        text = subprocess.check_output(["pdftotext", "-layout", pdf, "-"]).decode()
        for page in text.removesuffix("\f").split("\f"):
            letters = "".join(c for c in unicodedata.normalize("NFKC", page) if c.isalpha())
            yield {letters[i:i + 4] for i in range(len(letters) - 3)}

    candidates = defaultdict(list)
    sizes = {}
    for n, chunks in enumerate(fingerprints(result), 1):
        sizes[n] = len(chunks)
        for chunk in chunks:
            candidates[chunk].append(n)

    with path.open("w", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream)
        writer.writerow(["tex_page", "tex_4grams", "yu_same_page_dice", "yu_best_page",
                         "best_dice", "tied"])
        for n, chunks in enumerate(fingerprints(original), 1):
            overlap = Counter(i for chunk in chunks for i in candidates.get(chunk, ()))
            scores = {i: 2 * hits / (len(chunks) + sizes[i]) for i, hits in overlap.items()}
            best = max(scores.values(), default=0)
            winners = [i for i, score in scores.items() if score == best]
            same = round(scores.get(n, 0), 4) if chunks and n in sizes else ""
            writer.writerow([n, len(chunks), same, winners[0] if len(winners) == 1 else "",
                             round(best, 4) if winners else "", int(len(winners) > 1)])


def pair_existing(entry, original, output, pages):
    """Pair an already verified conversion with the reference PDF."""
    result = output / "main.pdf"
    mapping = json.loads((output / "main.yu.map.json").read_bytes())
    formulas = mapping.get("math", {}).get("formulas", [])
    before, after = PdfReader(original), PdfReader(result)
    writer = PdfWriter()
    writer.add_metadata({"/Title": entry.stem + " (TeX / Yumark)"})
    for n in pages:
        if not 1 <= n <= min(len(before.pages), len(after.pages)):
            continue
        a, b = before.pages[n - 1], after.pages[n - 1]
        left = float(a.mediabox.width)
        height = max(float(a.mediabox.height), float(b.mediabox.height))
        pair = writer.add_blank_page(left + 12 + float(b.mediabox.width), height)
        for page, offset in [(a, 0), (b, left + 12)]:
            move = Transformation().translate(offset, height - float(page.mediabox.height))
            pair.merge_transformed_page(page, move)
        writer.add_outline_item(str(n), len(writer.pages) - 1)
    if writer.pages:
        writer.write(output / "comparison.pdf")
    page_text_report(original, result, output / "page-text.csv")

    def info(doc, path):
        page = doc.pages[0].mediabox
        text = subprocess.check_output(["pdftotext", path, "-"]).decode()
        return [len(doc.pages), round(float(page.width), 2), round(float(page.height), 2),
                sum(not c.isspace() for c in text)]

    source = mapping["draft"]["source"]
    return [entry.name, *info(before, original), *info(after, result),
            len(formulas), sum(bool(f.get("reason")) for f in formulas),
            source.count(r"\literal(") + source.count(r"\tex_literal("),
            len(mapping.get("project", {}).get("pending", []))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--pair", nargs=2, action="append", required=True, metavar=("TEX", "PDF"))
    parser.add_argument("--images", action="store_true",
                        help="Include slide attachments via the native yulang CLI")
    parser.add_argument("--pages", type=int, nargs="+", default=[1, 2, 3])
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    failed = False
    with (args.output / "samples.csv").open("x", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream)
        writer.writerow(["entry", "tex_pages", "tex_width_pt", "tex_height_pt", "tex_chars",
                         "yu_pages", "yu_width_pt", "yu_height_pt", "yu_chars",
                         "formulas", "literal_math", "literal_calls", "pending"])
        for tex, pdf in args.pair:
            entry = Path(tex)
            try:
                row = sample(entry, Path(pdf), args.output / entry.stem, args.converter,
                             args.pages, args.images)
                writer.writerow(row)
                stream.flush()
                print(*row, flush=True)
            except (OSError, subprocess.CalledProcessError) as e:
                print(entry, e, flush=True)
                failed = True
    if failed:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
