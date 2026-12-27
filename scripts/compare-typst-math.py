"""Compare a fixed set of authored equations via TeX, tex2typst + Typst, and Yumark.

Only the built-in formulas are compiled. No downloaded input is executed.
Requires tex2typst 0.1.7, pypdf, pdflatex, pdftotext and typst.
"""
import argparse
import csv
import re
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path

import tex2typst
from pypdf import PdfReader, PdfWriter, Transformation


EXPRESSIONS = r"""
\mathcal{F} * x_i
\mathbb{R}^n \times \mathbb{C}
\frac{1}{2}_3
\sum_{i=1}^n x_i
\int_0^1 f(x)\,dx
\left|x\right|_2
\begin{pmatrix}1&2\\3&4\end{pmatrix}
\begin{cases}x&x>0\\0&x\leq0\end{cases}
\begin{aligned}a&=b+c\\&=d\end{aligned}
\sqrt[n]{x_i}
\binom{n}{k}
\alpha \to \infty
\mathbf{X}^\top \mathbf{X}
\langle x,y\rangle
\widehat{X}_n \Rightarrow X
\operatorname{Var}(X)
\overline{a+b}
\mathcal{L}(X) = \mu
\frac{a+b}{c+d}
\partial_t u = \Delta u
\neq \quad \notin
\boldsymbol{\alpha}
\mathbf{\Delta}+\mathbf{\delta}
\varGamma \times \varDelta
\mathcal{P}(\mathbb{R})
\check{X}+\acute{Y}
\dddot{Q}+\ddddot{R}
\underset{n}{\max}\,x_n
\genfrac{(}{)}{0pt}{}{n}{r}
\overleftrightarrow{AB}
\sideset{}{'}\sum_{k=1}^n x_k
\begin{bmatrix}1&-1\\0&2\end{bmatrix}
\vert x\vert^p
\frac{1}{2\pi}\int_0^\infty f(t)\,dt
\mathcal{L}(X)^* * \mu
""".strip().splitlines()


def run(args, cwd):
    subprocess.run(args, cwd=cwd, check=True, stdout=subprocess.DEVNULL, timeout=60)


def math_page(parent, converter, index, expr):
    work = parent / f"{index:02d}"
    work.mkdir()
    tex = (r"\documentclass{article}\usepackage{amsmath,amssymb}\pagestyle{empty}"
           r"\begin{document}\[" + expr + r"\]\end{document}")
    (work / "source.tex").write_text(tex, encoding="utf-8")
    run(["pdflatex", "-no-shell-escape", "-halt-on-error", "source.tex"], work)
    typ = tex2typst.tex2typst(expr)
    (work / "converted.typ").write_text("#set text(size: 10pt)\n$ " + typ + " $", encoding="utf-8")
    # Keep the converter output intact, even when the reference renderer
    # rejects it. Retain the diagnostic and label the empty cell explicitly.
    ref = subprocess.run(["typst", "compile", "converted.typ"], cwd=work, capture_output=True, timeout=60)
    if ref.returncode:
        if b"unknown variable" not in ref.stderr:
            raise subprocess.CalledProcessError(ref.returncode, ref.args, stderr=ref.stderr)
        (work / "typst-error.txt").write_bytes(ref.stderr)
        (work / "diagnostic.typ").write_text('#set text(size: 9pt, fill: rgb("#ab4327"))\nUnknown Typst variable', encoding="utf-8")
        run(["typst", "compile", "diagnostic.typ", "converted.pdf"], work)
    run([converter, "source.tex", "--out", "yu", "--pdf"], work)
    source = (work / "yu/main.yu").read_text(encoding="utf-8")
    formula = re.search(r"\$\$(.*?)\$\$", source, re.DOTALL)
    if not formula or r"\literal(" in source or r"\tex_literal(" in source:
        raise ValueError(f"Yumark failed on {expr}")
    return [expr, typ, formula[1].strip()]


def place(page, path, x, y):
    # Discard page numbers and whitespace. Keep the original vector glyphs.
    xml = subprocess.check_output(["pdftotext", "-bbox", path, "-"])
    # Some TeX fonts map non-letter glyphs to XML control codes.
    xml = re.sub(rb"[\x00-\x08\x0b-\x1f]", b"", xml)
    words = [w.attrib for w in ET.fromstring(xml).findall(".//{*}word")
             if float(w.attrib["yMin"]) < 400]
    if not words:
        raise ValueError(f"No formula in {path}")
    def center(axis):
        return (min(float(w[axis + "Min"]) for w in words)
                + max(float(w[axis + "Max"]) for w in words)) / 2
    original = PdfReader(path).pages[0]
    height = float(original.mediabox.height)
    original.cropbox.bottom = height - 400
    page.merge_transformed_page(original, Transformation().translate(x - center("x"),
                                                                       y - height + center("y")))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)
    with (out / "formulas.csv").open("x", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream)
        writer.writerow(["TeX", "tex2typst", "Yumark"])
        for i, expr in enumerate(EXPRESSIONS, 1):
            writer.writerow(math_page(out, args.converter.resolve(), i, expr))
    template = """#set page(width: 600pt, height: 690pt, margin: 0pt)
#set text(size: 10pt, fill: rgb("#244554"))
#let rows = csv("formulas.csv").slice(1)
#let pages = calc.ceil(rows.len() / 7)
#for sheet in range(pages) {
  if sheet > 0 { pagebreak() }
  place(top + left, rect(width: 600pt, height: 56pt, fill: rgb("#153849")))
  for (i, name) in ("LaTeX", "tex2typst + Typst", "Yumark").enumerate() {
    place(top + left, dx: 13pt + i * 192pt, dy: 21pt,
          box(width: 190pt, align(center, text(fill: white, weight: "bold", name))))
  }
  for j in range(7) {
    if sheet * 7 + j >= rows.len() { break }
    let y = 56pt + j * 87pt
    let row = rows.at(sheet * 7 + j)
    for (i, code) in row.enumerate() {
      let size = if code.len() > 37 { 6.8pt } else { 7.6pt }
      place(top + left, dx: 13pt + i * 192pt, dy: y + 62pt,
            box(width: 190pt, align(center, text(font: "DejaVu Sans Mono",
                size: size, fill: rgb("#285d72"), code))))
    }
    place(top + left, dx: 22pt, dy: y + 86pt,
          line(length: 556pt, stroke: 0.4pt + rgb("#c2d5db")))
  }
  place(bottom + right, dx: -24pt, dy: -7pt,
        text(size: 7pt, fill: rgb("#53778a"), str(sheet+1) + " / " + str(pages)))
}
"""
    (out / "sheet.typ").write_text(template, encoding="utf-8")
    run(["typst", "compile", "sheet.typ"], out)
    result = PdfWriter()
    sheet = PdfReader(out / "sheet.pdf")
    for i in range(len(EXPRESSIONS)):
        if i % 7 == 0:
            page = result.add_page(sheet.pages[i // 7])
        for j, path in enumerate(["source.pdf", "converted.pdf", "yu/main.pdf"]):
            place(page, out / f"{i+1:02d}" / path, 108 + j * 192, 602 - (i % 7) * 87)
    result.write(out / "comparison.pdf")


if __name__ == "__main__":
    main()
