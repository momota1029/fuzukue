#!/usr/bin/env python3
"""Exercise editable Japanese Beamer themes without reference-PDF assistance.

Build only these fixed fixtures with XeLaTeX and LuaLaTeX, never user input.
The reference PDFs live outside the importer directory. Compare glyph order
and positions in physical points, including navigation and footers.
"""
import argparse
import json
from pathlib import Path
import runpy
import subprocess
import tempfile
import unicodedata

import pymupdf

positions = runpy.run_path(str(Path(__file__).with_name("check-tex-positions.py")))
geometry = runpy.run_path(str(Path(__file__).with_name("check-tex-layout.py")))
LIGHT = r"""\documentclass[aspectratio=169,11pt]{beamer}
\usepackage{xeCJK}
\setCJKmainfont{IPAexGothic}
\setCJKsansfont{IPAexGothic}
\setsansfont{Liberation Sans}
\definecolor{paper}{RGB}{248,248,248}
\definecolor{rich}{RGB}{14,40,64}
\definecolor{faint}{RGB}{100,111,120}
\definecolor{leaf}{RGB}{30,100,60}
\definecolor{track}{RGB}{200,210,210}
\setbeamercolor{normal text}{fg=rich,bg=paper}
\setbeamercolor{structure}{fg=leaf}
\setbeamercolor{frametitle}{fg=leaf}
\setbeamercolor{section in head/foot}{fg=rich,bg=paper}
\setbeamerfont{frametitle}{size=\Large,series=\bfseries}
\setbeamersize{text margin left=.9cm,text margin right=.9cm}
\setbeamertemplate{navigation symbols}{}
\def\mainframetotal{\inserttotalframenumber}
\setbeamertemplate{headline}{%
\begin{tikzpicture}[baseline=0pt]\fill[track] (0,0) rectangle (\paperwidth,2pt);\fill[leaf] (0,0) rectangle ({\insertframenumber/\mainframetotal*\paperwidth},2pt);\end{tikzpicture}\par\vspace{-0.1ex}%
\begin{beamercolorbox}[wd=\paperwidth,ht=2.6ex,dp=.8ex,leftskip=.9cm,rightskip=.9cm]{normal text}\scriptsize\insertsectionnavigationhorizontal{\textwidth}{}{}\end{beamercolorbox}}
\setbeamertemplate{frametitle}{\vspace*{.18cm}\insertframetitle\par\vspace{.12cm}\textcolor{track}{\rule{\linewidth}{.7pt}}}
\setbeamertemplate{footline}{\begin{beamercolorbox}[wd=\paperwidth,ht=3.2ex,dp=1.4ex,leftskip=.9cm,rightskip=.9cm]{normal text}\scriptsize\textcolor{faint}{\insertsectionhead\quad 月刊研究会}\hfill\textcolor{faint}{\insertframenumber/\inserttotalframenumber}\end{beamercolorbox}}
\usepackage{tikz}
\begin{document}
\section{序章}
"""

DARK = r"""\documentclass[aspectratio=169,10pt]{beamer}
\usepackage{luatexja-fontspec}
\setmainjfont{HaranoAjiGothic-Medium.otf}
\setsansjfont{HaranoAjiGothic-Medium.otf}
\setsansfont{Liberation Sans}
\definecolor{ink}{RGB}{248,252,252}
\definecolor{night}{RGB}{14,26,32}
\definecolor{leaf}{RGB}{40,202,206}
\definecolor{fog}{RGB}{170,190,210}
\setbeamercolor{normal text}{fg=ink,bg=night}
\setbeamercolor{structure}{fg=leaf}
\setbeamersize{text margin left=.7cm,text margin right=.7cm}
\setbeamertemplate{navigation symbols}{}
\setbeamertemplate{frametitle}{\vspace*{.12cm}{\color{fog}\scriptsize\insertsectionhead}\par{\Large\bfseries\color{leaf}\insertframetitle}\par\vspace{.05cm}}
\setbeamertemplate{footline}{\hfill{\tiny\color{fog}月刊研究会\quad\insertframenumber/\inserttotalframenumber}\hspace{.5cm}\vspace{.15cm}}
\begin{document}
\section{序章}
"""


ROUNDED = DARK.replace(r"\begin{document}", r"""\setbeamercolor{block title}{fg=night,bg=leaf}
\setbeamercolor{block body}{fg=ink,bg=fog!40}
\setbeamercolor{block title alerted}{fg=night,bg=leaf}
\setbeamercolor{block body alerted}{fg=ink,bg=fog!40}
\setbeamertemplate{blocks}[rounded][shadow=false]
\begin{document}""")


SPACED = LIGHT.replace(r"\begin{document}",
                       "\\setlength{\\parskip}{.2em}\n" + r"\begin{document}")


BOXED = DARK.split(r"\setbeamertemplate{frametitle}")[0] + r"""
\setbeamercolor{frametitle}{fg=leaf}
\setbeamertemplate{frametitle}{%
  \vspace*{.15cm}\begin{beamercolorbox}[wd=\paperwidth,leftskip=.7cm,rightskip=.7cm]{frametitle}
  {\fontsize{8.3}{10}\selectfont\bfseries\color{fog}\insertsectionhead}\par\vspace{.105cm}
  {\fontsize{20}{24}\selectfont\bfseries\insertframetitle}\par\vspace{.07cm}
  {\fontsize{10}{12.5}\selectfont\color{fog}\insertframesubtitle}
  \end{beamercolorbox}\vspace{.13cm}}
\setbeamertemplate{footline}{\hfill{\tiny\color{fog}月刊研究会\quad\insertframenumber/\inserttotalframenumber}\hspace{.5cm}\vspace{.15cm}}
\setlength{\parskip}{4pt}
\begin{document}
"""


def subtitle_document(header):
    parts = [header]
    for section in ("", r"\section{季節}"):
        parts.append(section)
        for subtitle in ("", r"\framesubtitle{気温と日照時間}", "{気温と日照時間}"):
            for options in ("[t]", ""):
                parts += [r"\begin{frame}" + options + "{春夏秋冬}" + subtitle,
                          r"最初に気温を示す。\par 次に日照時間を示す。", r"\end{frame}"]
    return "\n".join([*parts, r"\end{document}", ""])


PHASES = (Path(__file__).resolve().parents[1] /
          "crates/fuzukue-v3-chat/tests/beamer-phases.tex").read_text(encoding="utf-8")


def pages():
    yield "", r"第一段落の本文"
    yield "", r"第一段落の本文\par 第二段落の本文\par 第三段落の本文"
    yield "", r"\small 第一段落の本文\par 第二段落の本文\par 第三段落の本文"
    yield "", r"\begin{itemize}\item 最初の項目\item 次の項目\item 最後の項目\end{itemize}"
    yield "", r"\small 前の行\begin{itemize}\item 一つ目の項目\item ふたつ目の項目\end{itemize}次の行"
    yield "", r"\small 前の行\begin{itemize}\item 一つ目の項目\item ふたつ目の項目\end{itemize}\vfill 次の行"
    yield "", r"\small 前の行\par\vspace{.12cm}次の行\par\vfill 最終行"
    yield "", r"\small \begin{columns}[T,onlytextwidth]\column{.48\textwidth}{\large 左の見出し}\par\vspace{.12cm}\begin{itemize}\item 一つ目\item 二つ目\end{itemize}\column{.48\textwidth}{\large 右の見出し}\par\vspace{.12cm}\begin{itemize}\item 別の一つ目\item 別の二つ目\item 別の三つ目\end{itemize}\end{columns}\vfill 結びの文章"
    yield "", r"\small 前段です\par\begin{columns}[T,onlytextwidth]\begin{column}{.46\textwidth}左側。一行目\par 左側。二行目\end{column}\begin{column}{.52\textwidth}右側。一行目\par 右側。二行目\par 右側。三行目\end{column}\end{columns}\par 後段です"
    yield "", r"対称性を利用する\[\sum_{i=1}^{n} x_i = \frac{n(n+1)}{2}\]帰納法を使う"
    yield "", r"\begin{block}{主張すること}数式や文章による説明。\end{block}\begin{alertblock}{気を付けること}注意点を明記する。\end{alertblock}"
    yield "", r"\begin{center}{\Large 大きな文字の行}\par 中央の文章\end{center}"
    yield "[t]", r"上寄せの文\par 第二段落の本文"
    yield "[b]", r"下寄せの文\par 第二段落の本文"
    yield "[plain]", r"\begin{center}\Huge 区切りの文章\end{center}"
    yield "", r"日本語とABCの境界。$u$ と $v$ の間を比べる（丸括弧）．次の句と、末尾について考える。"

    yield "", r"先頭\par\begin{itemize}\item 第一項\begin{itemize}\item 第一の補足\item 第二の補足\end{itemize}\item 二番目の項目\end{itemize}\par 文末"
    yield "", r"\begin{itemize}\item 第一項\item 第二項\begin{itemize}\item 第一の補足\item {\scriptsize 第二の補足}\end{itemize}\end{itemize}"
    yield "", r"\small \begin{itemize}\item 第一項\begin{itemize}\item 第一の補足\item 第二の補足\end{itemize}\item 二番目の項目\end{itemize}"
    yield "", r"\footnotesize \begin{itemize}\item 第一項\begin{itemize}\item 第一の補足\item 第二の補足\end{itemize}\item 二番目の項目\end{itemize}"
    yield "", r"\begin{itemize}\Large\setlength{\itemsep}{.35em}\item 第一項\item 第二項\item 第三項\end{itemize}\vfill 最後の行"
    yield "", r"\begin{enumerate}\item 第一項\item 第二項\item 第三項\end{enumerate}\vfill \begin{center}\footnotesize 最後の行\end{center}"
    yield "", r"\begin{itemize}\item 「括弧を含む」段落。ひらがな、カタカナと漢字の混在。比較しながら次の行の先頭も判断する。\item 東西南北，国語。算数．文章中の「開き括弧」と閉じ括弧：これは文章の例である。テストを続ける。\end{itemize}"
    yield "", r"\small {\large 統一的な説明。}\par 前半{\scriptsize 注意書き}後半\par 最後の段落"
    # Normal and large lists are tall enough to need finite glue shrink.
    for size, count in (("", 12), (r"\large ", 12), (r"\small ", 11)):
        yield "", size + r"\begin{itemize}" + r"\item 文章の行と高さを比べる。" * count + r"\end{itemize}"


def display_pages():
    # Keep the text on both sides editable. A display's vertical skips
    # depend on the measured end of the preceding line and its own width.
    for before, formula in (
        (r'準備する。', r'x=1'),
        (r'ある数列の和について考える。', r'x=y+1'),
        (r'ある数列の和がどこに収束するのかを考える。', r'x=y+1'),
        (r'考える。', r'a+b+c+d+e+f+g+h+i=j+k+l+m+n+o+p+q+r'),
        (r'ある数列の和について考える。', r'a+b+c+d+e+f+g+h+i=j+k+l+m+n+o+p+q+r'),
        (r'各項を求める。', r'x=\frac{a+b}{c+d}'),
        (r'観測値を $X_1,\ldots,X_n$ とおく。', r'\overline{X}_n=\frac{1}{n}\sum_{k=1}^n X_k,\qquad \mathrm{Var}(\overline{X}_n)=\frac{\sigma^2}{n}.'),
        (r'観測値を足し合わせて数式に代入する。', r'x=\frac{a+b}{c+d}'),
        (r'長い文の末尾を折り返す。ここでは文の途中で数式を使わずに改行の位置を確認する。', r'x=1'),
        (r'各点で $x+y=z$ が成り立つとする。', r'\sum_{i=1}^n a_i=b'),
        ('', r'\sum_{i=1}^n a_i=b'),
        (r'例を示す。\[x=1\]', r'y=2'),
        (r'\small 各項を求める。', r'x=\frac{a+b}{c+d}'),
        (r'\small ある数列の和がどこに収束するのかを考える。', r'x=y+1'),
        (r'\large 各項を求める。', r'x=1'),
        (r'\large 数列の和について考える。', r'\sum_{i=1}^n a_i=b'),
        (r'数の和を考える。', r'\frac{1}{x}+\frac{1}{y}=\frac{x+y}{xy}'),
        (r'次の式について標本平均の値を計算する。', r'a^2+b^2=c^2'),
    ):
        yield before + r"\[" + formula + r"\]" + "\n従って結論を得る。"
    for before, after in ((r"\par ", ""), ("", r"\par "), (r"\par ", r"\par "),
                          ("", "\n\n"), ("", r"\par \[y=2\]"), ("", r"\[y=2\]\par ")):
        yield "準備する。" + before + r"\[x=1\]" + after + "従って結論を得る。"


def document(preamble):
    parts = [preamble]
    for n, (opts, body) in enumerate(pages(), 1):
        if n in (6, 12):
            parts.append(r"\section{構成}" if n == 6 else r"\section{確認}")
        title = "" if opts == "[plain]" else "{季節の移ろいと数の名前}"
        parts.extend([rf"\begin{{frame}}{opts}{title}", body, r"\end{frame}"])
    return "\n".join([*parts, r"\end{document}", ""])


def check_rule(a, b):
    def measure(page):
        for shape in page.get_drawings():
            rect = shape["rect"]
            if rect.width > page.rect.width * .75 and 45 < rect.y0 < 60 and rect.height < 2:
                width = shape["width"] if shape["type"] == "s" else rect.height
                return rect.x0, rect.x1, (rect.y0 + rect.y1) / 2, width
        raise ValueError(f"missing title rule on page {page.number + 1}")

    expected = measure(a)
    got = measure(b)
    if max(abs(x - y) for x, y in zip(expected, got)) > 0.05:
        raise ValueError(f"title rule {expected} changed to {got}")


def check_progress(a, b, plain):
    """Match both bars, including the track, and the absence on a plain frame."""
    def bars(page):
        for path in page.get_drawings():
            rect = path["rect"]
            if path["fill"] and rect.y0 < .05 and .1 < rect.height <= 5:
                yield tuple(round(c * 255) for c in path["fill"]), rect

    expected, actual = list(bars(a)), list(bars(b))
    if len(expected) != (0 if plain else 2) or len(expected) != len(actual):
        raise ValueError(f"page {a.number + 1} progress count {len(expected)} → {len(actual)}")
    for (color, line), (ink, rect) in zip(expected, actual):
        if color != ink or max(abs(x-y) for x, y in zip(line, rect)) > .05:
            raise ValueError(f"page {a.number + 1} progress {color} {line} → {ink} {rect}")


def check_phases(a, b, plain):
    """Compare the top edge and the visible parts of the two-phase progress bar."""
    def bars(page):
        for path in page.get_drawings():
            rect = path["rect"]
            if rect.width < 100 or rect.height > 5:
                continue
            # LuaTeX strokes hairlines. Yumark fills rectangles.
            if path["type"] == "s":
                rect = rect + (0, -path["width"] / 2, 0, path["width"] / 2)
            yield tuple(round(c * 255) for c in (path["fill"] or path["color"])), rect

    expected, actual = list(bars(a)), list(bars(b))
    if plain:
        if expected or actual:
            raise ValueError("progress visible on plain frame")
        return
    if len(expected) not in (2, 3) or len(actual) != 3:
        raise ValueError(f"page {a.number + 1} missing progress bar {expected} → {actual}")
    # TeX puts the remaining length after the active part. Yumark draws
    # the whole track and paints the completed length over it.
    top, (color, track), active = actual
    if abs(track.x0 - active[1].x0) > .05 or track.x1 + .05 < active[1].x1:
        raise ValueError(f"page {a.number + 1} active bar {active[1]} outside {track}")
    actual = [top, active]
    if track.x1 > active[1].x1 + .05:
        actual.append((color, pymupdf.Rect(active[1].x1, track.y0, track.x1, track.y1)))
    if len(expected) != len(actual) or any(
            ink != other or max(abs(x-y) for x, y in zip(line, rect)) > .05
            for (ink, line), (other, rect) in zip(expected, actual)):
        raise ValueError(f"page {a.number + 1} phase or progress changed {expected} → {actual}")


def check_number(a, b, plain):
    """Keep a logical frame number on every visible step, including the first."""
    def number(page):
        return [(c["c"], *c["origin"])
                for block in page.get_text("rawdict")["blocks"]
                for line in block.get("lines", []) for span in line["spans"]
                for c in span["chars"] if c["origin"][1] > page.rect.height - 16
                and c["c"] in "0123456789/"]

    src, dst = number(a), number(b)
    if (bool(src) == plain or len(src) != len(dst) or any(
            c != d or max(abs(x-u), abs(y-v)) > .05
            for (c, x, y), (d, u, v) in zip(src, dst))):
        raise ValueError(f"page {a.number + 1} frame number {src} → {dst}")


def check_blocks(a, b):
    def panels(page):
        for shape in page.get_drawings():
            rect = shape["rect"]
            if shape["fill"] and rect.width > 120 and rect.height > 6:
                rgb = tuple(round(c * 255) for c in shape["fill"])
                yield rgb, rect

    expected, got = list(panels(a)), list(panels(b))
    if len(expected) != 5 or len(got) != 5:
        raise ValueError(f"missing background or block fills {len(expected)} -> {len(got)}")
    for (a_color, a_box), (b_color, b_box) in zip(expected, got):
        if a_color != b_color or max(abs(x - y) for x, y in zip(a_box, b_box)) > 0.05:
            raise ValueError(f"block {a_color} {a_box} changed to {b_color} {b_box}")


def check_markers(a, b, numbered):
    """The triangle is raised and colored independently of the paragraph."""
    def markers(page):
        for block in page.get_text("rawdict", flags=0)["blocks"]:
            for line in block.get("lines", []):
                for span in line["spans"]:
                    for char in span["chars"]:
                        c = char["c"]
                        x, y = char["origin"]
                        if c == "▶" or (numbered and c in "123." and 54 < y < page.rect.height - 19):
                            yield c, span["color"], x, y, span["size"]

    source, result = list(markers(a)), list(markers(b))
    if len(source) != len(result) or (numbered and not source):
        raise ValueError(f"page {a.number + 1} changed marker count")
    for p, q in zip(source, result):
        if p[:2] != q[:2] or max(abs(x - y) for x, y in zip(p[2:], q[2:])) > .35:
            raise ValueError(f"page {a.number + 1} changed a list marker {p} -> {q}")


def verify(original, converted, header, plain, lists=None):
    count, worst = 0, 0
    with pymupdf.open(original) as src, pymupdf.open(converted) as dst:
        if len(src) != len(dst) or len(src) != len(plain):
            raise ValueError(f"page count {len(src)} -> {len(dst)}")
        for page, (a, b) in enumerate(zip(src, dst), 1):
            if max(abs(x - y) for x, y in zip(a.rect, b.rect)) > .05:
                raise ValueError(f"page {page} sheet {a.rect} → {b.rect}")
            if page == 1 and header == DARK and len(src) == len(list(pages())):
                # Harano Aji's bounding box may differ by several points
                # between the two PDFs even with identical text origins.
                for key in ("title_baseline", "body_baseline"):
                    if abs(geometry["metrics"](a)[key] - geometry["metrics"](b)[key]) > .05:
                        raise ValueError(f"page {page} changed {key}")
            if header == PHASES:
                check_phases(a, b, plain[page - 1])
            else:
                check_number(a, b, plain[page - 1])
            if r"\setbeamertemplate{blocks}[rounded]" in header and page == 11:
                check_blocks(a, b)
            if lists and page in lists:
                check_markers(a, b, lists[page])
            if r"\mainframetotal" in header:
                check_progress(a, b, plain[page - 1])
                if not plain[page - 1]:
                    check_rule(a, b)
            left, right = (positions["origins"](p)["slide"] for p in (a, b))
            if not left or [c.char for c in left] != [c.char for c in right]:
                raise ValueError(f"page {page} text order changed ({len(left)} -> {len(right)})")
            for p, q in zip(left, right):
                delta = max(abs(p.x - q.x), abs(p.y - q.y), abs(p.size - q.size))
                if r"\insertframesubtitle" in header and (
                        p.color != q.color or (p.y < 100 and delta > .05)):
                    raise ValueError(f"page {page} subtitle or text style changed at {p} -> {q}")
                if delta > 1:
                    raise ValueError(f"page {page} moved by {delta:.3f}pt at {p} -> {q}")
                worst = max(worst, delta)
                count += 1
    return count, worst


def test(converter, engine, header, root, overlay=False, displays=False):
    original = root / "original"
    source = root / "input"
    original.mkdir(parents=True)
    source.mkdir()
    lists = {}
    if header == PHASES:
        tex = PHASES
        plain = [True, False, False, False]
    elif r"\insertframesubtitle" in header:
        tex = subtitle_document(header)
        plain = [False] * tex.count(r"\begin{frame}")
    elif displays:
        bodies = list(display_pages())
        plain = [False] * len(bodies)
        frames = [r"\begin{frame}{数列の和}" + "\n" + body + "\n" + r"\end{frame}"
                  for body in bodies]
        tex = "\n".join([header, *frames, r"\end{document}", ""])
    elif overlay:
        plain = [False, False, True, False]
        tex = header + r"""\begin{frame}{春}花\par\pause 雨\end{frame}
\begin{frame}[plain]白\end{frame}
\begin{frame}{夏}空\end{frame}
\end{document}
"""
    else:
        plain = [opts == "[plain]" for opts, _ in pages()]
        lists = {i: r"\begin{enumerate}" in body for i, (_, body) in enumerate(pages(), 1)
                 if r"\begin{itemize}" in body or r"\begin{enumerate}" in body}
        tex = document(header)
    (original / "test.tex").write_text(tex, encoding="utf-8")
    (source / "test.tex").write_text(tex, encoding="utf-8")
    for _ in range(2):  # Resolve the section navigation and frame count.
        proc = subprocess.run([engine, "-no-shell-escape", "-halt-on-error",
                               "-interaction=nonstopmode", "test.tex"],
                              cwd=original, stdout=subprocess.PIPE, timeout=120)
        if proc.returncode:
            raise RuntimeError(proc.stdout[-1300:].decode(errors="replace"))
    subprocess.run([converter, "test.tex", "--out", "draft", "--no-reference", "--pdf"],
                   cwd=source, check=True, stdout=subprocess.DEVNULL, timeout=180)
    draft = source / "draft"
    data = json.loads((draft / "main.yu.map.json").read_text(encoding="utf-8"))
    text = (draft / "main.yu").read_text(encoding="utf-8")
    if r"\frame" not in text or any(token in text for token in (r"\tex_", "slide-fill ", "slide-v1 ", "beamer-v1 ")):
        raise ValueError("expected ordinary frame commands without generated layout programs")
    if (data.get("reference_pdf") or "slide-guide " in text or r"\literal(" in text
            or data.get("project", {}).get("pending")
            or any(f.get("reason") for f in data["math"]["formulas"])):
        raise ValueError(f"{engine} unexpected reference, literal TeX or unresolved command")
    count, worst = verify(original / "test.pdf", draft / "main.pdf", header, plain, lists)
    if displays:
        newtx = r"\usepackage{newtxmath}" in header
        professional = r"\usefonttheme{professionalfonts}" in header
        serif = r"\usefonttheme[onlymath]{serif}" in header
        expected = ("STIXTwoMath-Regular" if newtx else
                    "LatinModernMath-Regular" if professional else
                    "LMRoman italic" if serif else "LiberationSans-Italic")
        with pymupdf.open(draft / "main.pdf") as pdf:
            for page in pdf:
                spans = (s for block in page.get_text("dict", flags=0)["blocks"]
                         for line in block.get("lines", []) for s in line["spans"])
                names = {s["font"] for s in spans}
                italic = any(name.startswith("LMRoman") and name.endswith("-Italic") for name in names)
                if ((not italic if serif else expected not in names)
                        or (professional and "LiberationSans-Italic" in names)):
                    raise ValueError(f"page {page.number + 1}: expected {expected}, found {names}")
    print(f"{root.name}: {len(plain)} pages, {count} Japanese glyphs, max coordinate or size change {worst:.3f}pt")


def test_plain_background(converter, root):
    # Only the slide color is set. The inline formulas carry optional
    # relation breaks even though the frame has no text layout metadata.
    tex = r"""\documentclass[aspectratio=169]{beamer}
\definecolor{ink}{RGB}{241,246,249}
\definecolor{paper}{RGB}{14,27,39}
\setbeamercolor{normal text}{fg=ink,bg=paper}
\begin{document}
\begin{frame}{計算}
和と等式 $x+y=z$ と $a=b+c$ を確かめる。
\end{frame}
\end{document}
"""
    (root / "plain.tex").write_text(tex, encoding="utf-8")
    subprocess.run([converter, "plain.tex", "--out", "draft", "--no-reference", "--pdf"],
                   cwd=root, check=True, stdout=subprocess.DEVNULL, timeout=120)
    draft = root / "draft"
    source = (draft / "main.yu").read_text(encoding="utf-8")
    if ("background = ink(14, 27, 39)" not in source or "basic = true" not in source
            or r"\frame[計算]" not in source or r"\tex_" in source or r"\literal(" in source):
        raise ValueError("expected an editable frame with only a background")
    with pymupdf.open(draft / "main.pdf") as pdf:
        corner = pdf[0].get_pixmap().pixel(3, 3)
        if any(abs(u - v) > 1 for u, v in zip(corner, (14, 27, 39))):
            raise ValueError(f"wrong background at the page edge: {corner}")
        text = unicodedata.normalize("NFKC", "".join(pdf[0].get_text().split()))
        if len(pdf) != 1 or "和と等式x+y=zとa=b+cを確かめる。" not in text:
            raise ValueError("inline equations did not survive on the slide")
    print("plain background with inline equations passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as scratch:
        test_plain_background(args.converter.resolve(), Path(scratch))
        test(args.converter.resolve(), "lualatex", PHASES, Path(scratch) / "phases")
        classic = LIGHT.replace("aspectratio=169", "aspectratio=43")
        # A different ink on the headline track catches a reused title colour.
        test(args.converter.resolve(), "xelatex",
             classic.replace(r"\fill[track]", r"\fill[faint]"), Path(scratch) / "reveal", overlay=True)
        cases = [("xelatex", LIGHT), ("xelatex", SPACED), ("lualatex", DARK), ("lualatex", ROUNDED),
                 ("xelatex", classic), ("xelatex", LIGHT.replace("aspectratio=169", "aspectratio=1610")),
                 ("lualatex", ROUNDED.replace("aspectratio=169", "aspectratio=43")),
                 # A centred full-width colon must not supply enough shrink
                 # to pull the next character onto the first line of a list.
                 ("xelatex", LIGHT.replace("aspectratio=169", "aspectratio=32"))]
        for i, (engine, header) in enumerate(cases):
            test(args.converter.resolve(), engine, header, Path(scratch) / f"{engine}-{i}")
        smaller = BOXED.replace("10pt]", "11pt]").replace("{20}{24}", "{16}{19}")
        smaller = smaller.replace("{10}{12.5}", "{9}{11}").replace(r"\setlength{\parskip}{4pt}", "")
        for i, header in enumerate((BOXED, smaller)):
            test(args.converter.resolve(), "lualatex", header, Path(scratch) / f"subtitles-{i}")
        for engine, header in (("xelatex", LIGHT), ("lualatex", DARK)):
            for aspect in ("169", "43"):
                text = header.replace("aspectratio=169", f"aspectratio={aspect}")
                test(args.converter.resolve(), engine, text, Path(scratch) / f"math-{engine}-{aspect}",
                     displays=True)
            for theme in (r"\usefonttheme[onlymath]{serif}", r"\usefonttheme{professionalfonts}"):
                text = header.replace(r"\begin{document}", theme + "\n" + r"\begin{document}")
                name = "serif" if "onlymath" in theme else "professional"
                test(args.converter.resolve(), engine, text, Path(scratch) / f"math-{engine}-{name}",
                     displays=True)
            text = header.replace(r"\begin{document}", r"""\usepackage{newtxmath}
\usefonttheme{professionalfonts}
\begin{document}""")
            test(args.converter.resolve(), engine, text, Path(scratch) / f"math-{engine}-newtx",
                 displays=True)
        test(args.converter.resolve(), "xelatex", SPACED, Path(scratch) / "math-parskip", displays=True)
