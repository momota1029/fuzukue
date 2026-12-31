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


PAUSED_EQUATIONS = r"""\begin{frame}{式と参照}
初めに式を置く。式\eqref{b}は\pageref{b}ページにある。
\pause
\begin{align}
  p &= 1\label{a}\\
  t &= 3\notag\\
  u &= 4\label{b}
\end{align}
後の行。
\end{frame}
\begin{frame}{補足}
前の式\eqref{b}は\pageref{b}ページ。
\end{frame}
\end{document}
"""


TALL_EQUATIONS = r"""\begin{frame}{二つの式}
前の行。
\begin{align}
  p &= 1 \label{a}\\
  t &= 3 \notag \\
  u &= 4 \label{b}
\end{align}
後の行。
\end{frame}
\begin{frame}{分数}
次の計算。
\begin{align}
  a&=\dfrac{x^2+xy}{x+y}\label{d}\\
  b&=\dfrac{z^2+1}{z-1}\label{e}\\
  c&=2\label{f}
\end{align}
結論。
\end{frame}
\begin{frame}{行の整列}
前の行。
\begin{gather}
  s=x+1 \label{g} \\
  t=y+2 \label{h}
\end{gather}
後の行。
\end{frame}
\end{document}

"""


WRAPPED_LINKS = r"""\begin{frame}{研究用資料}
\small
\begin{columns}[T,onlytextwidth]
\column{0.48\textwidth}
{\large\bfseries 使い方}\par\vspace{0.12cm}
資料と記録を確認する。
\column{0.30\textwidth}
{\large\bfseries 配布先}\par\vspace{0.12cm}
下のリンクから一式を取得できる。
\par\vspace{0.12cm}
{\footnotesize\url{https://example.org/notes/research--log}}
\column{0.17\textwidth}
次の節へ。
\end{columns}
\end{frame}
\begin{frame}{関連資料}
\small
\begin{columns}[T,onlytextwidth]
\column{0.48\textwidth}
左側の説明はここにある。
\column{0.30\textwidth}
\href{https://example.org/article/23}{この報告の詳しい説明と準備のための研究資料を開く}
\column{0.17\textwidth}
次の節へ。
\end{columns}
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


STRIPES = r"""\documentclass[aspectratio=169,10pt]{beamer}
\usepackage{xeCJK}
\setCJKsansfont[BoldFont=HaranoAjiGothic-Bold.otf]{HaranoAjiGothic-Medium.otf}
\setmainfont[BoldFont=texgyretermes-bold.otf,ItalicFont=texgyretermes-italic.otf,BoldItalicFont=texgyretermes-bolditalic.otf]{texgyretermes-regular.otf}
\setsansfont{texgyreheros-regular.otf}[BoldFont=texgyreheros-bold.otf,ItalicFont=texgyreheros-italic.otf]
\usefonttheme[onlymath]{serif}
\definecolor{night}{HTML}{102635}
\definecolor{bright}{HTML}{F1F6F9}
\definecolor{muted}{HTML}{A9BDCA}
\definecolor{teal}{HTML}{59C2B8}
\definecolor{amber}{HTML}{E0A136}
\definecolor{border}{HTML}{385363}
\definecolor{panel}{HTML}{14303D}
\setbeamercolor{block title}{fg=teal,bg=panel}
\setbeamercolor{block body}{fg=bright,bg=panel}
\setbeamerfont{block title}{size=\normalsize,series=\bfseries}
\setbeamertemplate{blocks}[default]
\setbeamercolor{normal text}{fg=bright,bg=night}
\setbeamercolor{frametitle}{fg=bright,bg=night}
\setbeamercolor{structure}{fg=teal}
\setbeamercolor{footline}{fg=muted,bg=night}
\setbeamerfont{footline}{size=\tiny}
\setbeamertemplate{navigation symbols}{}
\setbeamersize{text margin left=8mm,text margin right=8mm}
\setbeamertemplate{headline}{\hbox{\color{teal}\rule{\paperwidth}{1.4pt}}}
\setbeamertemplate{frametitle}{%
  \vspace*{1.5mm}\begin{beamercolorbox}[wd=\paperwidth,leftskip=8mm,rightskip=8mm]{frametitle}%
  {\fontsize{7.5}{9}\selectfont\bfseries\color{teal}\insertsectionhead}\par\vspace{.8mm}%
  {\fontsize{17}{20}\selectfont\bfseries\insertframetitle}\par\vspace{.5mm}%
  {\fontsize{9}{11}\selectfont\color{muted}\insertframesubtitle}%
  \end{beamercolorbox}\vspace{.8mm}%
}
\setbeamertemplate{footline}{%
  \begin{beamercolorbox}[wd=\paperwidth,ht=3.8mm,dp=1.2mm,leftskip=8mm,rightskip=8mm]{footline}%
  \color{border}\rule{\dimexpr\paperwidth-16mm\relax}{.3pt}\par\vspace{.5mm}%
  \color{muted}Workshop notes on linear algebra and geometry\hfill\insertframenumber
  \end{beamercolorbox}%
}
\newcommand{\plainemph}[1]{{\itshape #1}}
\renewcommand{\emph}[1]{{\color{amber}\itshape #1}}
\newcommand{\credit}[1]{\vfill{\let\emph\plainemph\color{muted}\fontsize{5.8}{7}\selectfont #1\par}}
\begin{document}
\begin{frame}[plain]
  \vspace*{8mm}
  {\color{teal}\small WORKSHOP\par}
  \vspace{10mm}
  {\fontsize{24}{30}\selectfont\bfseries 行列と\\幾何学\par}
\end{frame}
\section{実験 A 前半}
\begin{frame}[t]{長さの比較}
  \noindent{\color{teal}\rule{.075cm}{.42cm}}\hspace{.14cm}{\color{teal}\bfseries 結論\par}
  \bigskip
  数式と \emph{distance}
  \[ a^2+b^2=c^2. \]
  \credit{Source: \emph{Geometry}}
\end{frame}
\begin{frame}[t]{図形の比較}
  ここも \emph{distance}
  \begin{block}{距離と積分}
    \[ \sum_i x_i=y. \]
  \end{block}
  結論は $\displaystyle\int_0^1 f(t)\,dt$ から従う．
  \begin{block}{定理}
    最初の行から
    一続きの和文を書き，
    \textbf{和文}を続ける
  \end{block}
  次の段落。
\end{frame}
\section{後半}
\begin{frame}[t]{まとめ}
  行内の空きを入れてもここで段落を分けず
  \medskip
  同じ行の続きとして次の語を書いて自然な折り返し位置を決める

  独立した次の段落
  \smallskip
  最後の語

  終わり
\end{frame}
\begin{frame}[t]{下端の余白}
  \vspace*{63mm}
  最後の一行を原寸で組む
\end{frame}
\end{document}
"""


def fixtures():
    yield "stripes", STRIPES, "実験 A 前半", "実験 B 前半", "xelatex"
    yield "links", LINKS, "Website", "Project", "pdflatex"
    yield "wrapped-links", themes["LIGHT"] + WRAPPED_LINKS, "資料と記録", "本文と記録", "xelatex"
    yield "codes", QR_TABLE, "Slides", "Talk", "pdflatex"
    yield "tables", stock["TABLES"], "Cloud", "Cloudy", "pdflatex"
    for case in stock["cases"]():
        if case.name in {"default", "size-8", "size-12", "bottom-columns", "overlay"}:
            yield case.name, stock["source"](case), "First line", "Fresh line", "pdflatex"
    for name, header in [("light", themes["LIGHT"]), ("round", themes["ROUNDED"])]:
        if name == "round":
            header = header.replace("aspectratio=169", "aspectratio=43")
        engine = "lualatex" if name == "round" else "xelatex"
        yield name, themes["document"](header), "第一段落の本文", "改訂した本文", engine
    yield "phases", themes["PHASES"], "桜", "梅", "lualatex"
    yield "subtitle", themes["subtitle_document"](themes["BOXED"]), "気温と日照時間", "気圧と日照時間", "lualatex"
    yield "equations", themes["DARK"] + EQUATIONS, "初めに式を置く", "最初に式を置く", "lualatex"
    spaced = themes["DARK"].replace(
        r"\begin{document}", r"\setlength{\jot}{6pt}" + "\n" + r"\begin{document}")
    yield "tall-equations", spaced + TALL_EQUATIONS, "次の計算", "式の計算", "lualatex"
    yield "paused-equations", spaced + PAUSED_EQUATIONS, "初めに式を置く", "最初に式を置く", "lualatex"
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
            # A tall rule can be a narrow vertical stroke in XeTeX
            # and a thick horizontal one in the native PDF.
            rect = rect + ((-half, 0, half, 0) if rect.width == 0 else (0, -half, 0, half))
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
            def layers(page):
                drawings = list(bands(page))
                if name == "stripes":
                    # The footer divider and the body's boxes never
                    # overlap. The two writers emit them in opposite order.
                    drawings.sort(key=lambda item: item[1].y0)
                return drawings

            for (ink, rect), (color, area) in zip(layers(a), layers(b), strict=True):
                # The fraction's horizontal origin also includes TeX's
                # script and italic corrections, unlike a frame rule.
                fraction = i == 10 and name in {"light", "round"} and 80 < rect.y0 < 170
                dx = max(abs(rect.x0-area.x0), abs(rect.x1-area.x1))
                dy = max(abs(rect.y0-area.y0), abs(rect.y1-area.y1))
                if ink != color or dy > .05 or dx > (.25 if fraction else .05):
                    raise ValueError(f"{name} {i}: bar or panel {ink} {rect} -> {color} {area}")
            if name == "equations":
                links = [[item.get("page") for item in pg.get_links()] for pg in (a, b)]
                expected = [0] + [[1, 1, 0], [], [], [3, 1], [4, 3]][i-1]
                if links != [expected, expected]:
                    raise ValueError(f"equation links changed on page {i}: {links}")
                for pg in (a, b):
                    text = "".join(pg.get_text().split())
                    marker = ["後の式(2)と式A", "(A)", "計算式", "式(4)と式(A)", "補足S1は4"][i-1]
                    if "??" in text or marker not in text:
                        raise ValueError(f"equation number changed on page {i}: {text}")
        print(f"{name}: {len(left)} pages, {count} Japanese glyphs, max change {worst:.3f}pt")


def equation_positions(page):
    labels, rows = [], []
    for block in page.get_text("rawdict")["blocks"]:
        for line in block.get("lines", []):
            for span in line["spans"]:
                text = "".join(c["c"] for c in span["chars"]).strip()
                if re.fullmatch(r"\((?:[1-9]|A)\)|S1", text):
                    labels.append((text, span["font"], span["color"], *span["origin"], span["size"]))
                rows.extend(c["origin"] for c in span["chars"] if c["c"] == "=")
    return sorted(labels, key=lambda s: s[4]), sorted(rows, key=lambda p: p[1])


def after_page_number(page):
    for block in page.get_text("rawdict")["blocks"]:
        for line in block.get("lines", []):
            for span in line["spans"]:
                for c in span["chars"]:
                    if c["c"] == "ペ":
                        yield c["origin"]


def reference_pdf(source, native, engine):
    # Compile the fixed, trusted source separately from the export.
    folder = native.parent / "reference"
    folder.mkdir()
    (folder / "main.tex").write_text(source, encoding="utf-8")
    for _ in range(2):
        subprocess.run([engine, "-no-shell-escape", "-halt-on-error", "-interaction=batchmode",
                        "main.tex"], check=True, cwd=folder, stdout=subprocess.DEVNULL, timeout=120)
    return folder / "main.pdf"


def check_stripes(source, main, tex, native, exported):
    # Appended text remains outside the colour/size and local macro scopes.
    assert "divider = foot_rule(\n            width =" in main
    assert "\n        ),\n        \"Workshop notes" in main
    assert main.count(r"\fontsize(leading=30.0, 24.0)") == 2 and r"\bigskip()" in main
    assert r"分けず \after_line(6.0)同じ行" in main
    assert r"段落 \after_line(3.0)最後" in main
    assert r"\block[定理]:" in main
    assert r"最初の行から一続きの和文を書き，\strong[和文]を続ける" in main
    assert "color_block(normal = true, bold = true" in main
    assert "display(integral" in main and r"\displaystyle" in tex
    assert r"\rule(0.75, 4.2)" in main and r"\rule{0.75mm}{4.2mm}" in tex
    assert main.count(r"\textit[distance]") == 2 and r"\textit[Geometry]" in main
    assert r"\section{実験 B 前半}" in tex and "実験 A 前半" not in tex
    assert 'math = "termes"' in main and "texgyretermes-italic.otf" in tex
    assert r"\usepackage{lmodern}" not in tex

    def spans(page):
        return [s for b in page.get_text("dict")["blocks"]
                for line in b.get("lines", []) for s in line["spans"]]

    def tall_rule(page):
        [rect] = [box for color, box in bands(page)
                  if color == (89, 194, 184) and box.height > 8 and box.width < 3]
        return rect

    def first(page, letter):
        return next(c["origin"] for b in page.get_text("rawdict")["blocks"]
                    for line in b.get("lines", []) for s in line["spans"]
                    for c in s["chars"] if c["c"] == letter)

    def variables(page):
        return [(c["c"], *c["origin"]) for b in page.get_text("rawdict")["blocks"]
                for line in b.get("lines", []) for s in line["spans"]
                if s["font"] == "TeXGyreTermes-Italic"
                for c in s["chars"] if c["c"].strip()]

    def panels(page):
        return sorted((rect for color, rect in bands(page) if color == (20, 48, 61)),
                      key=lambda r: r.y0)

    with (pymupdf.open(reference_pdf(source, native, "xelatex")) as original,
          pymupdf.open(native) as draft, pymupdf.open(exported) as tex_pdf):
        expected = tall_rule(original[1])
        # Only the ink depth differs between the two 17pt headings.
        shift = first(original[2], "こ")[1] - first(original[1], "結")[1]
        assert .05 < shift < .09, shift
        for doc in (original, draft, tex_pdf):
            assert [[l.get("page") for l in page.get_links()] for page in doc] == [[], [1], [1], [3], [3]]
            # The last frame exceeds Beamer's text height but its ink
            # still clears the rule. A smaller fallback would move it up.
            assert abs(first(doc[4], "最")[1] - first(original[4], "最")[1]) < .02
            assert any("最後" in s["text"] and abs(s["size"]-10*72/72.27) < .02
                       for s in spans(doc[4]))
            bar = tall_rule(doc[1])
            assert abs(bar.width-expected.width) < .02 and abs(bar.height-expected.height) < .02
            assert abs(bar.x0-expected.x0) < .02 and abs(bar.y0-expected.y0) < .02, (doc.name, bar, expected)
            # The first skip stays inside a line of prose. The second
            # is on its paragraph's last line and moves the next one.
            for page, letters in [(1, "B前長結d"), (2, "B前図こd距結定最次"), (3, "行同折返位独最終")]:
                for letter in letters:
                    a, b = first(original[page], letter), first(doc[page], letter)
                    assert max(abs(x-y) for x,y in zip(a,b)) < .02, (doc.name, page, letter, a, b)
            glyphs = variables(doc[1])
            assert [c for c, x, y in glyphs] == list("abc"), (doc.name, glyphs)
            for (_, x, y), (_, u, v) in zip(variables(original[1]), glyphs, strict=True):
                assert max(abs(x-u), abs(y-v)) < .02, (doc.name, x, y, u, v)
            assert len(panels(doc[2])) == 4
            for a, b in zip(panels(original[2]), panels(doc[2]), strict=True):
                assert max(abs(x-y) for x,y in zip(a,b)) < .02, (doc.name, a, b)
            for title in ("距離と積分", "定理"):
                assert any(title in s["text"] and s["color"] == 0x59c2b8
                           and "Bold" in s["font"] and abs(s["size"]-10*72/72.27) < .02
                           for s in spans(doc[2])), (doc.name, title)
            for s in ("行列と", "幾何学"):
                assert any(s in a["text"] and abs(a["size"]-24*72/72.27) < .02
                           and "Bold" in a["font"] for a in spans(doc[0]))
            for i in (1, 2):
                assert any("distance" in a["text"] and a["color"] == 0xe0a136 for a in spans(doc[i]))
            assert any("Geometry" in a["text"] and a["color"] == 0xa9bdca for a in spans(doc[1]))
            assert any("Workshop" in a["text"] for a in spans(doc[1]))
            assert not any(a["color"] == 0 and a["text"].strip() for a in spans(doc[1]))


def check_wrapped_links(source, native, exported):
    def links(page):
        return sorted([(link["uri"], link["from"]) for link in page.get_links() if "uri" in link],
                      key=lambda item: item[1].y0)

    with (pymupdf.open(reference_pdf(source, native, "xelatex")) as original,
          pymupdf.open(native) as draft, pymupdf.open(exported) as tex):
        for i, pages in enumerate(zip(original, draft, tex, strict=True), 1):
            rows = links(pages[0])
            assert len(rows) == 2 and rows[0][0] == rows[1][0]
            for target in pages[1:]:
                for (uri, a), (address, b) in zip(rows, links(target), strict=True):
                    # Hyperref and the native renderer use different ink
                    # padding. Both must cover the right column on each line.
                    if (uri != address or abs(a.x0 - b.x0) > 1 or abs(a.x1 - b.x1) > 1.5 or
                            abs(a.y0 + a.y1 - b.y0 - b.y1) > 4):
                        raise ValueError(f"link moved on page {i}: {uri} {a} → {address} {b}")
                if i == 1 and "research--log" not in "".join(target.get_text().split()):
                    raise ValueError("lost the literal hyphens in the wrapped address")


def check_equations(source, native, exported):
    # With separate displays, even correct tags can drift to another line.
    with (pymupdf.open(reference_pdf(source, native, "lualatex")) as original,
          pymupdf.open(native) as draft, pymupdf.open(exported) as tex):
        for i, pages in enumerate(zip(original, draft, tex, strict=True), 1):
            labels, rows = equation_positions(pages[0])
            if r"\pause" in source:
                # Beamer records the first page of the frame in .aux even
                # when the equation is revealed on the second overlay.
                assert len(original) == 3 and len(rows) == (3 if i == 2 else 0)
                for target in pages[1:]:
                    assert "(2)は1ページ" in "".join(target.get_text().split())
                    assert [link.get("page") for link in target.get_links()] == [0, 0, 0]
            elif not rows:
                raise ValueError(f"missing original equation on page {i}")
            for target in pages[1:]:
                # Check the first glyph following the page number. Text
                # extraction rectangles can have different font ascenders.
                for a, b in zip(after_page_number(pages[0]), after_page_number(target), strict=True):
                    if max(abs(x - y) for x, y in zip(a, b)) > .05:
                        raise ValueError(f"page reference spacing changed on page {i}: {a} → {b}")
                tags, equations = equation_positions(target)
                for x, y in zip(labels, tags, strict=True):
                    if x[:3] != y[:3] or max(abs(a-b) for a, b in zip(x[3:], y[3:])) > .05:
                        raise ValueError(f"equation tag changed on page {i}: {x} → {y}")
                for x, y in zip(rows, equations, strict=True):
                    if max(abs(a - b) for a, b in zip(x, y)) > .05:
                        raise ValueError(f"equation row moved on page {i}: {x} → {y}")


def roundtrip(root, api, converter, name, source, old, new, engine):
    folder = root / name
    folder.mkdir()
    original = folder / "input.tex"
    original.write_text(source, encoding="utf-8")
    grouped = name in {"equations", "tall-equations", "paused-equations"}
    exports = ["--tex", "--pdf"] if grouped else []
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
    if grouped:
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
    if grouped:
        assert (draft / "main.pdf").read_bytes().startswith(b"%PDF-")
        assert main.count(r"\align:") == (1 if name == "paused-equations" else 3)
        for output in ((draft / "main.tex").read_text(encoding="utf-8"), tex):
            for env in ("align", "align*", "gather"):
                marker = r"\begin{" + env + "}"
                if source.count(marker) != output.count(marker):
                    raise ValueError(f"split {env} environment")
            assert r"\notag" in output
            # The template links the section head to its first frame.
            labels = re.findall(r"\\label\{([^}]+)\}", source) + ["yu-frame-section-1"]
            assert sorted(re.findall(r"\\label\{([^}]+)\}", output)) == sorted(labels)
            if name == "equations":
                assert r"\tag{A}" in output and r"\tag*{S1}" in output
                for ref in (r"\eqref{e:first}", r"\eqref{mn}", r"\ref{xy}", r"\eqref{last}"):
                    assert ref in output, ref
            else:
                assert r"\setlength{\jot}{6pt}" in output
    if name == "links":
        # A stock paragraph should survive editing as an ordinary frame.
        # Verify the source as well as the clickable link and PDF ink below.
        if (r"\yuAt{" in tex or r"\begin{frame}{References}" not in tex
                or rf"Visit \href{{https://example.org}}{{{new}}}." not in tex):
            raise ValueError("The stock link must remain editable in its sentence")
        if r"\documentclass[aspectratio=43,11pt]{beamer}" not in tex or r"\geometry{" in tex:
            raise ValueError("The default 4:3 deck must retain its Beamer aspect ratio")
    elif r"\yuAt{" not in tex:
        raise ValueError(f"{name}: missing positioned content")
    if (new not in tex or not tex.startswith(f"% !TeX program = {engine}\n")
            or re.search(r"\\(?:input|include|read|write|catcode|openout|openin|immediate)\b", tex)):
        raise ValueError(f"{name}: unexpected export from synthetic slide")
    dest = folder / "output"
    dest.mkdir()
    (dest / "main.tex").write_text(tex, encoding="utf-8")
    # LuaTeX opens the Unicode data files of luaotfload by absolute path.
    # Only these in-tree synthetic slides are compiled here.
    read_policy = "r" if engine == "lualatex" else "p"
    for _ in range(2):
        proc = subprocess.run([engine, "-no-shell-escape", "-halt-on-error", "-interaction=nonstopmode",
                               "main.tex"], cwd=dest, stdout=subprocess.PIPE, timeout=120,
                              env={**os.environ, "openin_any": read_policy, "openout_any": "p"})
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
        if grouped:
            check_equations(source, native, dest / "main.pdf")
        if name == "wrapped-links":
            check_wrapped_links(source, native, dest / "main.pdf")
        if name == "stripes":
            check_stripes(source.replace(old, new, 1), main, tex, native, dest / "main.pdf")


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
