#!/usr/bin/env python3
"""Round-trip trusted, edited Beamer fixtures through the v3 server.

Only the fixed fixtures below go into the TeX engines. The original source
directory is never used as an output directory or shared with a TeX process.
"""
import argparse
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import tempfile

import pymupdf

here = Path(__file__).resolve().parent
v3 = runpy.run_path(str(here / "test-v3.py"))
themes = runpy.run_path(str(here / "test-beamer-themes.py"))
stock = runpy.run_path(str(here / "test-beamer-layout.py"))
EQUATIONS = r"""\begin{frame}{整列と参照}
後の式\eqref{mn}と式\ref{xy}を参照する。
\begin{equation}
a+b=c \label{e:first}
\end{equation}
式\eqref{e:first}を用いる。
\end{frame}
\begin{frame}{連立方程式}
前の行を確かめる。
\begin{align}
x+y&=4\tag{A}\label{xy}\\
x-y&=2\label{mn}
\end{align}
後の行を確かめる。
\end{frame}
\begin{frame}{計算式}
初めに式を置く。
\begin{align*}
x+y&=4\\
x-y&=2
\end{align*}
結論を示す。
\end{frame}
\begin{frame}{連番}
二つの式を整理する。
\begin{align}
p&=1\\
t&=3\notag\\
u&=4\label{last}
\end{align}
参照先は式\eqref{last}と式\eqref{xy}。
\end{frame}
\begin{frame}{補足}
\begin{equation*}
k=2\tag*{S1}\label{extra}
\end{equation*}
補足\ref{extra}は\pageref{last}ページの続き。
\end{frame}
\end{document}
"""


MATH_FACES = r"""\begin{frame}{記号}
確率変数 $\bm{x}\times\mathcal{F}$ を置く。
\[
\mathcal{A} \subset \mathbb{R}^n,\quad \hat{\alpha} = \bm{\Delta}+2\mathfrak{a}
\]
\end{frame}
\end{document}
"""


QR_TABLE = r"""\documentclass[aspectratio=169]{beamer}
\usepackage{qrcode}
\begin{document}
\begin{frame}{Choose a link}
\begin{center}
\begin{tabular}{cc}
{\setlength{\fboxsep}{14pt}\colorbox{white}{\color{black}\qrcode[height=2.2cm,nolink]{https://example.org/a}}} &
{\setlength{\fboxsep}{14pt}\colorbox{white}{\color{black}\qrcode[height=2.2cm,nolink]{https://example.org/b}}}\\[2pt]
Article & Slides
\end{tabular}
\end{center}
\end{frame}
\end{document}
"""


LINKS = r"""\documentclass{beamer}
\hypersetup{colorlinks=true,allcolors=red,urlcolor=blue}
\begin{document}
\begin{frame}{References}
Visit \href{https://example.org}{Website}.
\end{frame}
\end{document}
"""


def fixtures():
    yield "links", LINKS, "Website", "Project", "pdflatex"
    yield "codes", QR_TABLE, "Slides", "Talk", "pdflatex"
    yield "tables", stock["TABLES"], "Cloud", "Cloudy", "pdflatex"
    for case in stock["cases"]():
        if case.name in {"default", "size-8", "size-12", "bottom-columns", "overlay"}:
            yield case.name, stock["source"](case), "First line", "Fresh line", "pdflatex"
    for name, header in [("light", themes["LIGHT"]), ("round", themes["ROUNDED"])]:
        if name == "round":
            header = header.replace("aspectratio=169", "aspectratio=43")
        yield name, themes["document"](header), "第一段落の本文", "改訂した本文", "xelatex"
    yield "phases", themes["PHASES"], "桜", "梅", "xelatex"
    yield "subtitle", themes["subtitle_document"](themes["BOXED"]), "気温と日照時間", "気圧と日照時間", "xelatex"
    yield "equations", themes["DARK"] + EQUATIONS, "初めに式を置く", "最初に式を置く", "xelatex"
    for name, setup in [
            ("sans", ""),
            ("serif", r"\usefonttheme[onlymath]{serif}"),
            ("newtx", "\\usefonttheme{professionalfonts}\n\\usepackage{newtxmath}"),
            ("professional", r"\usefonttheme{professionalfonts}")]:
        header = themes["LIGHT"].replace(r"\begin{document}", setup + "\n" + r"\begin{document}")
        yield name, header + MATH_FACES, "確率変数", "確率過程", "xelatex"


def compare_codes(original, output):
    def boxes(pdf):
        with pymupdf.open(pdf) as doc:
            if len(doc) != 1 or doc[0].get_links():
                raise ValueError("expected one frame with unlinked codes")
            paths = [p for p in doc[0].get_drawings() if len(p["items"]) > 30]
            if len(paths) != 2:
                raise ValueError("expected two vector QR codes")
            labels = [doc[0].search_for(label)[0] for label in ("Article", "Talk")]
            for path, label in zip(paths, labels, strict=True):
                rect = path["rect"]
                if (abs(rect.width - 22 * 72 / 25.4) > .03 or
                        abs(rect.x0 + rect.x1 - label.x0 - label.x1) > 1 or rect.y1 >= label.y0):
                    raise ValueError(f"code and caption disagree: {rect}, {label}")
            return [(p["rect"], len(p["items"])) for p in paths]
    for (a, n), (b, m) in zip(boxes(original), boxes(output), strict=True):
        if n != m or max(abs(x-y) for x, y in zip(a, b)) > .025:
            raise ValueError(f"vector QR cell changed: {a} → {b}")


def bands(page):
    for shape in page.get_drawings():
        rect = shape["rect"]
        if shape["type"] == "s":
            half = shape["width"] / 2
            rect = rect + (0, -half, 0, half)
        if rect.width < 1 or rect.height < .05:
            continue
        rgb = tuple(round(v * 255) for v in (shape["fill"] or shape["color"]))
        # The TeX driver paints a white page before the slide background.
        if rgb == (255, 255, 255) and rect.height > .99 * page.rect.height:
            continue
        yield rgb, rect


def compare(name, native, compiled):
    with pymupdf.open(native) as left, pymupdf.open(compiled) as right:
        if len(left) != len(right) or not left:
            raise ValueError(f"{name}: different page counts")
        count, worst = 0, 0
        for i, (a, b) in enumerate(zip(left, right), 1):
            if max(abs(x-y) for x, y in zip(a.rect, b.rect)) > .01:
                raise ValueError(f"{name} {i}: different sheet dimensions")
            lhs, rhs = [themes["positions"]["origins"](p)["slide"] for p in (a, b)]
            if not lhs or [p.char for p in lhs] != [p.char for p in rhs]:
                raise ValueError(f"{name} {i}: Japanese text order changed")
            for x, y in zip(lhs, rhs):
                delta = max(abs(x.x-y.x), abs(x.y-y.y), abs(x.size-y.size))
                if x.color != y.color or delta > 1:
                    raise ValueError(f"{name} {i}: {x} -> {y}")
                count += 1
                worst = max(worst, delta)
            themes["check_markers"](a, b, False)
            for (ink, rect), (color, area) in zip(bands(a), bands(b), strict=True):
                # The fraction's horizontal origin also includes TeX's
                # script and italic corrections, unlike a frame rule.
                fraction = i == 10 and name in {"light", "round"} and 80 < rect.y0 < 170
                dx = max(abs(rect.x0-area.x0), abs(rect.x1-area.x1))
                dy = max(abs(rect.y0-area.y0), abs(rect.y1-area.y1))
                if ink != color or dy > .05 or dx > (.25 if fraction else .05):
                    raise ValueError(f"{name} {i}: bar or panel {ink} {rect} -> {color} {area}")
            if name == "equations":
                links = [[item.get("page") for item in pg.get_links()] for pg in (a, b)]
                expected = [[1, 1, 0], [], [], [3, 1], [4, 3]][i-1]
                if links != [expected, expected]:
                    raise ValueError(f"equation links changed on page {i}: {links}")
                for pg in (a, b):
                    text = "".join(pg.get_text().split())
                    marker = ["後の式(2)と式A", "(A)", "計算式", "式(4)と式(A)", "補足S1は4"][i-1]
                    if "??" in text or marker not in text:
                        raise ValueError(f"equation number changed on page {i}: {text}")
        print(f"{name}: {len(left)} pages, {count} Japanese glyphs, max change {worst:.3f}pt")


def roundtrip(root, api, converter, name, source, old, new, engine):
    folder = root / name
    folder.mkdir()
    original = folder / "input.tex"
    original.write_text(source, encoding="utf-8")
    exports = ["--tex", "--pdf"] if name == "equations" else []
    subprocess.run([converter, original.name, "--no-reference", "--out", "draft", *exports],
                   cwd=folder, check=True, timeout=150, stdout=subprocess.DEVNULL)
    draft = folder / "draft"
    main = (draft / "main.yu").read_text(encoding="utf-8")
    info = json.loads((draft / "main.yu.map.json").read_text(encoding="utf-8"))
    if (info.get("reference_pdf") or info.get("unresolved_references") or
            info.get("project", {}).get("pending") or any(f.get("reason") for f in info["math"]["formulas"])):
        raise ValueError(f"{name}: expected an editable import without PDF guidance")
    file = name + ".yu"
    revision = api("create", "saved", file=file, source=main)["revision"]
    if name == "equations":
        info["draft"]["path"] = file
        (root / "docs" / (file + ".map.json")).write_text(json.dumps(info), encoding="utf-8")
    edited = main.replace(old, new, 1)
    if edited == main:
        raise ValueError(f"{name}: edit did not match")
    api("save", "saved", file=file, source=edited, base=revision)
    current = api("sync", "snapshot", file=file)
    if current["source"] != edited:
        raise ValueError("saved edit did not survive")
    native = folder / "edited.pdf"
    native.write_bytes(v3["export"](api, file, current["known"], "pdf"))
    tex = v3["export"](api, file, current["known"], "tex")
    if name == "equations":
        assert (draft / "main.pdf").read_bytes().startswith(b"%PDF-")
        for output in ((draft / "main.tex").read_text(encoding="utf-8"), tex):
            assert sorted(re.findall(r"\\label\{([^}]+)\}", output)) == sorted(
                re.findall(r"\\label\{([^}]+)\}", source))
            for ref in (r"\eqref{e:first}", r"\eqref{mn}", r"\ref{xy}", r"\eqref{last}"):
                assert ref in output, ref
    if (new not in tex or r"\yuAt{" not in tex or not tex.startswith(f"% !TeX program = {engine}\n")
            or re.search(r"\\(?:input|include|read|write|catcode|openout|openin|immediate)\b", tex)):
        raise ValueError(f"{name}: unexpected export from synthetic slide")
    dest = folder / "output"
    dest.mkdir()
    (dest / "main.tex").write_text(tex, encoding="utf-8")
    for _ in range(2):
        proc = subprocess.run([engine, "-no-shell-escape", "-halt-on-error", "-interaction=nonstopmode",
                               "main.tex"], cwd=dest, stdout=subprocess.PIPE, timeout=120,
                              env={**os.environ, "openin_any": "p", "openout_any": "p"})
        if proc.returncode:
            raise RuntimeError(proc.stdout[-1000:].decode(errors="replace"))
    log = (dest / "main.log").read_text(encoding="utf-8", errors="replace")
    for warning in ("Overfull", "Underfull", "Missing character", "Yumark Warning",
                    "undefined references", "multiply defined"):
        if warning in log:
            raise ValueError(f"{name}: {warning}")
    if original.read_text(encoding="utf-8") != source:
        raise ValueError(f"{name}: changed input")
    if engine == "pdflatex":
        if name == "tables":
            stock["check_tables"](native, dest / "main.pdf")
        if name == "codes":
            compare_codes(native, dest / "main.pdf")
        if name == "links":
            assert r"\hypersetup{colorlinks=true," in tex
            for path in (native, dest / "main.pdf"):
                with pymupdf.open(path) as document:
                    page = document[0]
                    urls = [a["uri"] for a in page.get_links() if "uri" in a]
                    assert "https://example.org" in urls, (path.name, urls)
                    spans = [s for b in page.get_text("dict")["blocks"] for ln in b.get("lines", [])
                             for s in ln["spans"] if new in s["text"]]
                    assert spans and all(s["color"] == 0x0000ff for s in spans), (path.name, spans)
        result = stock["compare"](native, dest / "main.pdf", min_pages=1 if name in ("codes", "links") else 3)
        print(f"{name}: {result['glyphs']} glyphs, max horizontal change {result['dx']:.3f}pt")
    else:
        compare(name, native, dest / "main.pdf")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="beamer-edit-") as tmp:
        root = Path(tmp)
        docs = root / "docs"
        docs.mkdir()
        with v3["server"](args.server.resolve(), docs, root / "state") as addr, v3["client"](addr) as api:
            for case in fixtures():
                roundtrip(root, api, args.converter.resolve(), *case)


if __name__ == "__main__":
    main()
