#!/usr/bin/env python3
"""Compare generated, editable Beamer imports to trusted pdfLaTeX fixtures.

No manuscript or reference PDF is passed to a TeX command. These fixed
fixtures exercise the stock, class and frame options, optical sizes, label
positions, math, columns and pause. The converter sees only the source.
"""
import argparse
import csv
from dataclasses import dataclass
from pathlib import Path
import subprocess
import tempfile
import unicodedata

import pymupdf


@dataclass(frozen=True)
class Case:
    name: str
    options: str = ""
    header: str = ""
    frame: str = ""
    columns: str = "T"
    overlay: bool = False


TABLES = r"""\documentclass[aspectratio=169]{beamer}
\usefonttheme[onlymath]{serif}
\usepackage{booktabs,tabularx}
\setbeamertemplate{navigation symbols}{}
\begin{document}
\begin{frame}{Comparison}
Text before.

\small
\begin{tabularx}{\linewidth}{@{}>{\bfseries}p{3.2cm}X@{}}
\toprule
Entry & Value\\
\midrule
Cloud & $a+b$\\
Rain & Delta\\
\bottomrule
\end{tabularx}

Done.
\end{frame}

\begin{frame}{Constants}
\footnotesize
\begin{tabular}{p{.22\textwidth}p{.68\textwidth}}
Name & Value \\[.25cm]
Sky & Delta \\
Sun & $x=y$ \\
\end{tabular}
\end{frame}

\begin{frame}{Alignment}
\begin{center}
\scriptsize
\begin{tabular}{lcr}
\hline
A & Beta & Gamma \\
Delta & E & Z \\
\hline
\end{tabular}
\end{center}
\end{frame}
\begin{frame}{Levels}
\small
\begin{tabularx}{\linewidth}{@{}>{\bfseries}p{2cm}X>{\raggedleft\arraybackslash}p{3cm}@{}}
One & \shortstack[l]{Day\\Night} & \shortstack[r]{North\\South}\\
\addlinespace[2mm]
\multicolumn{2}{@{}l}{Second row} & Down\\
\addlinespace[2mm]
Two & \shortstack[l]{Tea\\Coffee} & Earth\\
\multicolumn{3}{@{}r@{}}{Last sentence}
\end{tabularx}
\end{frame}
\begin{frame}{Figures}
\footnotesize
\begin{tabular}{|p{.3\linewidth}|p{.55\linewidth}|}
\hline
Title & Text\\
\hline
A & Up\newline Down \\
\hline
B & Test\\
\hline
\end{tabular}
\end{frame}
\end{document}
"""


def table_rules(page):
    """Match TeX strokes to native filled rectangles by their centre lines."""
    for shape in page.get_drawings():
        box = shape["rect"]
        if box.height > 6 and box.width <= 1.2:
            yield box.y0, box.y1, (box.x0 + box.x1) / 2, box.width or shape["width"]
        if box.width > 60 and box.height <= 1.2:
            yield box.x0, box.x1, (box.y0 + box.y1) / 2, box.height or shape["width"]


def check_tables(original, output):
    with pymupdf.open(original) as tex, pymupdf.open(output) as native:
        counts = (3, 0, 2, 0, 13)
        if len(tex) != len(counts) or len(native) != len(counts):
            raise ValueError("expected five table frames")
        for page, expected, count in zip(tex, native, counts, strict=True):
            # In a grid TeX emits rules by row. The renderer associates
            # each stroke with its cell, which can change drawing order.
            a, b = [sorted(table_rules(p), key=lambda rule: tuple(round(n, 1) for n in rule))
                    for p in (page, expected)]
            if len(a) != count or len(b) != count:
                raise ValueError(f"expected {count} table rules: {a}, {b}")
            for left, right in zip(a, b, strict=True):
                if max(abs(x-y) for x,y in zip(left, right, strict=True)) > 0.02:
                    raise ValueError(f"table rule moved: {left} -> {right}")


def cases():
    yield Case("tables")
    yield Case("default")
    for size in (8, 9, 10, 12):
        yield Case(f"size-{size}", f"{size}pt")
    yield Case("top", "11pt,t")
    for aspect in (169, 1610, 2013, 149, 141, 32, 54, 43, 74):
        yield Case(f"aspect-{aspect}", f"aspectratio={aspect}")
    yield Case("geometry", "aspectratio=169",
               r"\geometry{paperwidth=15.2cm,paperheight=9.5cm}")
    yield Case("top-columns", "aspectratio=169", frame="[t]", columns="t,onlytextwidth")
    yield Case("bottom-columns", "aspectratio=169", frame="[b]", columns="b")
    yield Case("center-columns", "aspectratio=169", frame="[c]", columns="c")
    yield Case("margins", header=r"\setbeamersize{text margin left=0.9cm,text margin right=0.7cm}")
    yield Case("overlay", "10pt", overlay=True)


def source(case):
    if case.name == "tables":
        return TABLES
    options = "[" + case.options + "]" if case.options else ""
    step = r"\pause" if case.overlay else ""
    return rf"""\documentclass{options}{{beamer}}
\usefonttheme[onlymath]{{serif}}
\setbeamertemplate{{navigation symbols}}{{}}
{case.header}
\begin{{document}}
\begin{{frame}}{case.frame}{{A title}}
First line.

{step}
Another line.
\end{{frame}}
\begin{{frame}}{case.frame}{{Columns}}
\begin{{columns}}[{case.columns}]
\begin{{column}}{{.45\textwidth}}
Left column
\end{{column}}
\begin{{column}}{{.45\textwidth}}
Right column
\end{{column}}
\end{{columns}}
\end{{frame}}
\begin{{frame}}{case.frame}
\frametitle{{Test}}
\begin{{itemize}}
\item A point with $a+b=c$.
\item A second point.
\end{{itemize}}
\end{{frame}}
\end{{document}}
"""


def glyphs(page):
    for run in page.get_texttrace():
        if run["type"] == 3 or run["opacity"] == 0:
            continue
        for codepoint, _, (x, y), bounds in run["chars"]:
            # Beamer's invisible overlay text is translated 2000 pt off the sheet.
            if not page.rect.intersects(bounds):
                continue
            c = unicodedata.normalize("NFKC", chr(codepoint))
            if not c.isspace():
                # pdfTeX writes decimal RGB (e.g. .7), the native output
                # eight-bit channels. Allow only that quantisation step.
                color = run["color"]
                yield c, x, y, run["size"], color * 3 if len(color) == 1 else color


def compare(original, output, *, min_pages=3):
    result = dict(pages=0, glyphs=0, media=0, dx=0, dy=0, size=0)
    with pymupdf.open(original) as tex, pymupdf.open(output) as native:
        if len(tex) != len(native) or len(tex) < min_pages:
            raise ValueError(f"pages {len(tex)} → {len(native)}")
        result["pages"] = len(tex)
        for number, (p, q) in enumerate(zip(tex, native), 1):
            result["media"] = max(result["media"], *(abs(a-b) for a, b in zip(p.rect, q.rect)))
            left, right = (list(glyphs(page)) for page in (p, q))
            if not left or [a[0] for a in left] != [a[0] for a in right]:
                raise ValueError(f"page {number} text differs ({len(left)} → {len(right)})")
            result["glyphs"] += len(left)
            for a, b in zip(left, right):
                for key, v, w in zip(("dx", "dy", "size"), a[1:4], b[1:4]):
                    result[key] = max(result[key], abs(v-w))
                if any(abs(u-v) * 255 > 0.501 for u, v in zip(a[4], b[4], strict=True)):
                    raise ValueError(f"page {number} colour {a[0]} {a[4]} → {b[4]}")
    if (result["media"] > 0.002 or result["size"] > 0.002
            or max(result["dx"], result["dy"]) > 0.06):
        raise ValueError(" ".join(f"{k}={v:.4f}" for k, v in result.items()))
    return result


def run(cmd, cwd):
    p = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=90)
    if p.returncode:
        raise RuntimeError(p.stdout[-480:].decode("utf-8", errors="replace"))


def test(case, converter, base):
    path = base / case.name
    path.mkdir()
    main = path / "main.tex"
    original = source(case)
    main.write_text(original, encoding="utf-8")
    run(["pdflatex", "-no-shell-escape", "-halt-on-error", "-interaction=batchmode", main.name], path)
    run([converter, main, "--out", path / "out", "--pdf", "--no-reference"], path)
    if main.read_text(encoding="utf-8") != original:
        raise ValueError("modified TeX source")
    if case.name == "tables":
        draft = (path / "out/main.yu").read_text(encoding="utf-8")
        if any(missing not in draft for missing in (
            r"\table[22%,68%]", r"\row(gap=2.5)[Name & Value]", r"[32mm,X]",
            r'\row(above="top")[\strong[Entry] & Value]', r"\table(size=8)[l,c,r]",
            r'\multicolumn(2, "left")', r'\multicolumn(3, "right")',
            r'\shortstack("right")', r'[20mm,X,r:30mm]', r'\cell()', r'\cells(space_after=2)',
        )) or "│" in draft or r"\literal(" in draft:
            raise ValueError("table cells, widths or row styles were lost")
        check_tables(path / "main.pdf", path / "out/main.pdf")
    return compare(path / "main.pdf", path / "out/main.pdf")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("--out", type=Path, help="new directory for the fixtures and positions.csv")
    parser.add_argument("--only", nargs="+", help="run case names starting with these prefixes")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="beamer-") as tmp:
        folder = (args.out or Path(tmp) / "test").absolute()
        folder.mkdir(parents=True)
        failures = 0
        results = []
        for case in cases():
            if args.only and not case.name.startswith(tuple(args.only)):
                continue
            try:
                results.append(dict(name=case.name, **test(case, args.converter.resolve(), folder)))
            except (ValueError, OSError, RuntimeError, subprocess.TimeoutExpired) as err:
                failures += 1
                print(case.name, err, flush=True)
        with (folder / "positions.csv").open("x", encoding="utf-8", newline="") as handle:
            writer = csv.DictWriter(handle, ["name", "pages", "glyphs", "media", "dx", "dy", "size"])
            writer.writeheader()
            writer.writerows(results)
    print(f"{len(results)} passed, {failures} failed")
    raise SystemExit(int(failures > 0 or not results))


if __name__ == "__main__":
    main()
