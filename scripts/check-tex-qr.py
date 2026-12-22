"""Render a Beamer fixture, then decode each PDF page. Requires Poppler, Pillow and zxing-cpp."""
import argparse
from collections import Counter
from pathlib import Path
import subprocess
import tempfile

from PIL import Image
import zxingcpp


SLIDES = r"""\documentclass[aspectratio=169]{beamer}
\usepackage{qrcode}
\begin{document}
\begin{frame}{One link}
\qrcode[height=2cm]{https://example.org/notes\_1?x=1\&y=2\#part}
\end{frame}
\begin{frame}{Two links}
\begin{tabular}{cc}
{\setlength{\fboxsep}{14pt}\colorbox{white}{\qrcode[height=2.2cm,nolink]{https://example.org/a}}}&
\qrcode[height=1.7cm]{https://example.org/b}\\[2pt]
Article&Slides
\end{tabular}
\end{frame}
\end{document}
"""
EXPECTED = [["https://example.org/notes_1?x=1&y=2#part"],
            ["https://example.org/a", "https://example.org/b"]]


def decode(pdf, number, work):
    name = work / "page"
    subprocess.run(["pdftoppm", "-singlefile", "-f", str(number), "-l", str(number),
                    "-scale-to", "2400", "-png", pdf, name], check=True, timeout=30)
    with Image.open(name.with_suffix(".png")) as image:
        return [result.text for result in zxingcpp.read_barcodes(image)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as scratch:
        work = Path(scratch)
        tex = work / "links.tex"
        tex.write_text(SLIDES, encoding="utf-8")
        subprocess.run([args.converter.resolve(), tex, "--out", work / "out", "--pdf"],
                       check=True, timeout=90)
        draft = (work / "out/main.yu").read_text(encoding="utf-8")
        for value in (r"\table[c,c]", r"\qrcode(mm=22, padding=14,", r"\row[Article & Slides]"):
            if value not in draft:
                raise ValueError(f"Lost QR table structure: {value}")
        for page, expected in enumerate(EXPECTED, 1):
            actual = decode(work / "out/main.pdf", page, work)
            if Counter(actual) != Counter(expected):
                raise ValueError(f"Page {page}: expected {expected}, read {actual}")
        print("All 3 QR payloads decoded from the expected PDF pages")


if __name__ == "__main__":
    main()
