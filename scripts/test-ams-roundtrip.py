#!/usr/bin/env python3
"""Compare AMS displays before and after migration, without a reference PDF.

Only the fixed fixtures in this file and their standalone exports are compiled.
Requires pdfLaTeX and PyMuPDF, just like the jsclasses round-trip test.
"""
import argparse
import os
from pathlib import Path
import re
import runpy
import tempfile

import pymupdf


ROUNDTRIP = runpy.run_path(str(Path(__file__).with_name("test-tex-roundtrip.py")))
V3 = ROUNDTRIP["V3"]
run = ROUNDTRIP["JS"]["run"]
FORMS = {
    "plain": r"\[x=y\]",
    "eq": r"\begin{equation}x=y\end{equation}",
    "label": r"\begin{equation}\label{eq:q}x=y\end{equation}",
    "tag": r"\begin{equation}x=y\tag{K}\end{equation}",
    "row": r"\begin{align}x&=y\end{align}",
    "duo": r"\begin{align}x&=y\\x&=y\end{align}",
    "hidden": r"\begin{align}x&=y\notag\\x&=y\end{align}",
    "star": r"\begin{align*}x&=y\\x&=y\end{align*}",
    "trio": r"\begin{align}x&=y\\x&=y\\x&=y\end{align}",
    "group": r"\begin{equation}\begin{aligned}x&=y\\x&=y\end{aligned}\end{equation}",
    "mult": r"\begin{multline}x+y\\=z\end{multline}",
    "gather": r"\begin{gather}x=y\\x=y\end{gather}",
    "fraction": r"\begin{equation}\frac{1+x}{2}=y\end{equation}",
}
CASES = dict(FORMS)
for key in ("plain", "eq", "duo", "star"):
    CASES["long-" + key] = FORMS[key]
for first, second in (
    ("plain", "plain"), ("plain", "eq"), ("eq", "plain"), ("eq", "eq"),
    ("eq", "duo"), ("duo", "eq"), ("duo", "duo"), ("star", "duo"),
):
    CASES[f"{first}-{second}"] = FORMS[first] + "\n" + FORMS[second]


def fixture(size, side):
    lines = [rf"\documentclass[{size}pt,{side}]{{amsart}}", r"\begin{document}"]
    for index, (name, formula) in enumerate(CASES.items()):
        if index:
            lines.append(r"\newpage")
        intro = ("Quite a wide line ending towards the right margin."
                 if name.startswith("long-") else "Query.")
        lines.extend([intro, formula, "Result."])
    return "\n".join(lines + [r"\end{document}", ""])


def positions(path):
    result = {}
    with pymupdf.open(path) as doc:
        if len(doc) != len(CASES):
            raise ValueError(f"{path} has {len(doc)} pages, expected {len(CASES)}")
        for name, page in zip(CASES, doc):
            spans = [(s["text"].strip(), *s["origin"]) for b in page.get_text("dict")["blocks"]
                     for line in b.get("lines", []) for s in line["spans"]]
            # Ignore running heads. Measure from the preceding text baseline,
            # independently of the paper margins and page trim.
            base, = [y for text, _, y in spans if "Q" in text]
            rows = sorted({round(y - base, 3) for text, _, y in spans if "=" in text})
            end, = [y - base for text, _, y in spans if "R" in text]
            tags = [(text, x, y - base) for text, x, y in spans if re.fullmatch(r"\(\w+\)", text)]
            if not rows or not 0 < rows[0] <= rows[-1] < end:
                raise ValueError(f"{name} in {path} lost the display or the following line")
            result[name] = (rows + [end], tags)
    return result


def compare(original, path):
    peak = 0
    for name, (rows, tags) in positions(path).items():
        expected, labels = original[name]
        if len(rows) != len(expected) or [t[0] for t in tags] != [t[0] for t in labels]:
            raise ValueError(f"{name} in {path} changed the row count or equation numbers")
        delta = [abs(x - y) for x, y in zip(rows, expected)]
        for (_, x, y), (_, a, b) in zip(tags, labels):
            delta.extend([abs(x - a), abs(y - b)])
        if max(delta) > 0.06:
            raise ValueError(f"{name} in {path} differs by {max(delta):.3f} PDF points")
        peak = max(peak, max(delta))
    return peak


def compile_pdf(folder, env):
    run(["pdflatex", "-no-shell-escape", "-interaction=nonstopmode", "-halt-on-error",
         "main.tex"], folder, env)
    return folder / "main.pdf"


def test(root, size, side, converter, server, env):
    work = root / f"ams-{size}-{side}"
    work.mkdir()
    fixture_text = fixture(size, side)
    source = work / "main.tex"
    source.write_text(fixture_text, encoding="utf-8")
    original = positions(compile_pdf(work, env))
    run([converter, source, "--out", work / "out", "--pdf", "--no-reference"], work, env)
    if source.read_text(encoding="utf-8") != fixture_text:
        raise ValueError("converter modified the TeX file")
    native = compare(original, work / "out/main.pdf")
    documents = root / "documents"
    with (
        V3["server"](server, documents, root / "state") as address,
        V3["client"](address) as api,
    ):
        tex = ROUNDTRIP["export_case"](api, work.name + ".yu", work.name, work, documents)
    for token in (r"{amsart}", r"\begin{aligned}", r"\begin{multline}", r"\tag{K}"):
        if token not in tex:
            raise ValueError(f"missing {token!r} in {work.name}")
    # export_case has checked the archive against the standalone TeX.
    return native, compare(original, compile_pdf(work / "export", env))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="ams-roundtrip-") as tmp:
        root = Path(tmp).resolve()
        (root / "documents").mkdir()
        env = dict(os.environ, openin_any="p", openout_any="p")
        count = 0
        for size in (8, 9, 10, 11, 12):
            for side in ("leqno", "reqno"):
                a, b = test(root, size, side, args.converter.resolve(), args.server.resolve(), env)
                print(f"{size}pt {side} max deviation (bp)  Yumark {a:.3f}  LaTeX {b:.3f}", flush=True)
                count += len(CASES)
        print(f"{count} AMS display comparisons passed")


if __name__ == "__main__":
    main()
