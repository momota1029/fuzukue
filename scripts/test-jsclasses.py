#!/usr/bin/env python3
"""Compile the fixed fixtures below with TeX and the editable migration CLI.

Only these generated documents are sent to TeX, always with shell escape off.
--extended adds LuaTeX-ja, BXjscls and XeCJK. No reference PDF is supplied to
the converter. The tests check absolute coordinates in PDF points.
"""
import argparse
import csv
import os
from dataclasses import dataclass
from pathlib import Path
import subprocess
import tempfile
import unicodedata

import pymupdf


@dataclass(frozen=True)
class Case:
    name: str
    body: str
    options: str = "10pt"
    cls: str = "jsarticle"
    engine: str = "uplatex"
    tolerance: float = 0.06
    preamble: str = ""


HEADER = r"""\usepackage{amsmath,amssymb}
\title{解析と確率論}
\author{山田太郎}
\date{春の研究会}
"""
TITLE = "\\maketitle\n"
CHAPTER = "\\chapter{最初の章}\n"
BODY = r"""\section{最初の節}
これは最初の段落である。等式 $x+y=2$ を考える。

新しい段落である。この文章は折り返しを調べるための短い例文である。この文章は折り返しを調べるための短い例文である。

\subsection{補足}
最後の段落である。
\[
 \sum_{i=1}^{n}i=\frac{n(n+1)}{2}
\]
以上で終わり。
"""
BOOK = TITLE + CHAPTER + BODY + r"""\newpage
別のページである。

\chapter{第二の章}
\section{最初の節}
新しい章の本文。
"""
HEADINGS = r"""\section{最初の節}
登場する文章は短い。
\subsection{補足}
次に必要なものをそろえる。
\subsubsection{新しい項}
順番も重要である。
\paragraph{段落の見出し}
文章をここに書く。
\subparagraph{追記の見出し}最後の段落である。
\paragraph*{別の見出し}続きの文章を書く。

終わり。
"""
ABSTRACT = r"""\begin{abstract}
概要の最初の段落をここに記す。$\mathcal{A}$ の定義は本文を参照のこと。

次の段落も考える。
\end{abstract}
"""
COLUMNS = r"""最初の段落である。

次の文章である。
\newpage
右側の段落の文章。

\section{次の節}
例文。これは折り返して長くなる。これは折り返して長くなる。これは折り返して長くなる。
\clearpage
新しいページの本文。
\newpage
最後の文章。
"""
MATH = r"""最初の文章。
\begin{align}
  a&=b+c \\
  x+y&=z \\
  \sum_{k=1}^n k &= \frac{n(n+1)}2 .
\end{align}
次の文章。
\[
  \begin{aligned} f(x)&=ax+b \\ &=g(x)+b \end{aligned}
\]
継続の文章。
\[
 \begin{pmatrix} a&b\\c&d\end{pmatrix}
 = \begin{pmatrix} x_i&x_j\\ y_i&y_j \end{pmatrix}
\]
以降の文章。
\[
 f(x)=\begin{cases} x^2 & x>0\\ x & x\le0\end{cases}
\]
終了の文章。
"""
REFERENCES = r"""参照先は式\eqref{eq:a}と式\eqref{eq:c}と式\eqref{eq:x}にある。
\begin{align}
  a&=b+c \label{eq:a}\\
  x+y&=z \notag\\
  \sum_{k=1}^n k &= \frac{n(n+1)}2 . \label{eq:c}
\end{align}
次の文章。
\begin{equation}
  f(x)=a x+b \label{eq:x}
\end{equation}
終了。
"""
STYLES = r"""通常と小さな字を $ {\scriptstyle x+y}+{\scriptscriptstyle A}$ で比べる。

インラインで $\displaystyle \sum_{i=1}^n i$ を計算する。

本文の大きさで次を示す。
\[
 A=\overline{\textstyle\bigcup_{i=1}^n X_i}
\]
次の行。
\[
 F(x)=\dfrac{\displaystyle\sum_{i=1}^n b_i}{\textstyle x+y}
\]
最後。
"""
NODES = r"""\section{構成の見取り図}
\begin{center}
\begin{tikzpicture}[node distance=6mm,
 box/.style={draw,rounded corners,align=center,minimum width=3.3cm,minimum height=9mm,fill=gray!10},
 arr/.style={-{Stealth},thick}]
\node[box] (a) {種 $X=(X,d,\mu)$\\{\footnotesize §2}};
\node[box,right=of a] (b) {集合 $K(X)\subset H_X$\\{\footnotesize §4}};
\node[box,below=12mm of a,fill=yellow!15] (c) {測度 $a^n$\\{\footnotesize §3}};
\draw[arr] (a)--(b);
\draw[arr] (a)--(c);
\draw[arr,dashed,blue!70!black] (c) to[bend right=12] node[below]{\footnotesize 主定理} (b);
\end{tikzpicture}
\end{center}
下の文章は本文である。簡単な式 $x^2$ を加える。

その次は二番目の図を示す。
\begin{center}
\begin{tikzpicture}[scale=0.85]
\draw[rounded corners,fill=blue!6] (-0.2,-0.3) rectangle (12.6,2.3);
\node[anchor=west] at (0,2.0) {\small 題目};
\node[draw,rounded corners,fill=white,align=center] (a) at (1.6,0.8) {\small $G^K_{E,m,s}$};
\node[draw,rounded corners,fill=white,align=center] (b) at (5.4,0.8) {\small $G^K_{F,m,s}$\\[-1pt]{\scriptsize $E\subset F$}};
\draw[-{Stealth},thick] (b)--node[above]{\scriptsize 射影} (a);
\end{tikzpicture}
\end{center}
その後の文章。
"""
PROOFS = r"""\section{見出し}
\begin{definition}[例]
あいうえお，ここでは次のようにする。
\[
\int_X x^2\,d\mu(x)<\infty
\]
とする。
\end{definition}
最後の仮定は常に満たせる。
\begin{definition}[重み]
次の方針を採用する。
\[
X_n=\Bigl(X^{k_n},\ \ D_n(x,y)=\frac1{A_n}\sum_{i=1}^{k_n}a_{n,i}\,d(x_i,y_i),\ \ \mu^{\otimes k_n}\Bigr)
\]
とする。続いて次を仮定する。
\[A_n>0\quad(n>2).\]
\end{definition}
\textbf{注記}．条件を導入した。
\begin{theorem}
本文をここに記す。
\end{theorem}
\begin{theorem}
続けて別の定理を書く。
\end{theorem}
通常の文章に戻る。
"""
FENCES = r"""はじめに $A=\bigl\{x\mid x>0\bigr\}$ を考える。
\begin{equation}\label{eq:fence}
\begin{aligned}
G=\min_l\big\{&Pa^2+Ra(b+c)+U(b+c)^2/4\\
              &+3\big(q(b-c)^2-2Lc(b-c)+D_0c^2\big)/4\big\}.
\end{aligned}
\end{equation}
次に左右の括弧を明示する。
\[
\big(x\big)\quad\Big[a\Big]\quad\bigg\langle a\bigg\rangle\quad\Bigg\{b\Bigg\}
\]
絶対値と床関数 $\big\lvert x\big\rvert+\Big\lfloor y\Big\rfloor+\big\| z\big\|$ が残る。
おわり。
"""
INLINE = r"""等号 $x+y=2$ を考える。

大文字 $X+Y=Z$ を考える。

ギリシャ $\alpha_i+\beta_j=\sigma^2$ を考える。

集合 $\mathcal{G}_E\subset\mathbb R^n$ を考える。

写像 $K(X)\otimes_1K(Y)\subset K(X\times_1Y)$ を考える。

恒等式 $F(x)=x_i^{n+1}+f'(x)$ を考える。

ノルム $\|x\|_{L^2(\mu)}$ を考える。

総和 $\sum_{i=1}^n i$ を考える。

命題 $\max_{1\le i\le n}a_{n,i}\to0$ を考える。

確率 $\Gamma^{\times_1\infty}_{A^2}(K(X))$ を考える。

短い式。
\[ x^2+y_i^2=z_{i+1}^2 \]
分数。
\[ \frac{a+b}{n+1}=\frac{1}{2} \]
総和。
\[ \sum_{i=1}^n i=\frac{n(n+1)}{2} \]
積分。
\[ \int_0^1f(t)\,dt=1 \]
根号。
\[ \sqrt{1+x^2}+\sqrt{\frac{a}{b}} \]
以上。
"""
XE = r"""\usepackage{fontspec}
\usepackage{xeCJK}
\setCJKmainfont{IPAexMincho}[AutoFakeBold=3]
\setmainfont{Latin Modern Roman}
\usepackage[margin=20mm]{geometry}
\setlength{\parindent}{0pt}
\setlength{\parskip}{0.5em}
"""


def cases(extended):
    for option in ("10pt", "11pt", "12pt", "11pt,nomag*", "12pt,nomag*", "10pt,b5paper"):
        suffix = option.replace(",", "-").replace("*", "s")
        yield Case("title-" + suffix, TITLE + BODY, option, tolerance=0.3)
        yield Case("body-" + suffix, BODY.split("\n", 1)[1], option, tolerance=0.3)
    for cls in ("jsreport", "jsbook"):
        yield Case(cls, BOOK, "11pt,nomag*", cls, tolerance=0.3)
        yield Case(cls + "-chapter", CHAPTER + HEADINGS, cls=cls)
        yield Case(cls + "-columns", CHAPTER + HEADINGS, "twocolumn", cls)
    yield Case("inline", INLINE, tolerance=0.03)
    yield Case("fences", FENCES)
    yield Case("math-styles", STYLES, tolerance=0.2)
    yield Case("references", REFERENCES, tolerance=0.09)
    sizes = "tiny scriptsize footnotesize small normalsize large Large LARGE huge Huge HUGE"
    yield Case("sizes", "".join(f"\\{n} {label}は大きさの確認。英字 ABC。\n\n"
                               for n, label in zip(sizes.split(), "極脚注小通大拡特巨最超", strict=True)))
    digits = "零一二三四五六七八九"
    long = "".join("第" + "".join(digits[int(c)] for c in str(i)) + "段落の本体。\n\n"
                   for i in range(180))
    for name, option in (("standard", "10pt"), ("nomag", "11pt,nomag*"),
                         ("double", "twocolumn"), ("double11", "twocolumn,11pt")):
        yield Case(name + "-sections", TITLE + HEADINGS, option)
        yield Case(name + "-summary", TITLE + ABSTRACT + HEADINGS, option, tolerance=0.3)
        yield Case(name + "-equations", MATH, option)
        yield Case(name + "-flow", TITLE + long, option)
        if "twocolumn" in option:
            yield Case(name + "-wide", ABSTRACT + TITLE + HEADINGS, option, tolerance=0.3)
            yield Case(name + "-breaks", TITLE + COLUMNS, option)
    if not extended:
        return
    for engine, tag in (("lualatex", "ltjs"), ("uplatex", "bxjs"),
                        ("lualatex", "bxjs"), ("xelatex", "bxjs")):
        for kind in ("article", "book", "report"):
            for pt in ([10, 11, 12] if kind == "article" else [11]):
                cls = tag + kind
                options = f"{pt}pt,a4paper"
                if tag == "bxjs":
                    options += f",{engine},ja=standard"
                    if engine == "uplatex":
                        options += ",dvipdfmx"
                yield Case(f"{cls}-{engine}-{pt}", TITLE + BODY if kind == "article" else BOOK,
                           options, cls, engine, 0.4)
    yield Case("xe-graph", NODES, "11pt,a4paper", "article", "xelatex", 1.,
               XE + "\\usepackage{tikz}\n\\usetikzlibrary{positioning,arrows.meta}\n")
    yield Case("xe-amsthm", PROOFS, "11pt,a4paper", "article", "xelatex", 1.,
               XE + "\\usepackage{amsmath,amsthm}\n\\theoremstyle{definition}\n"
               "\\newtheorem{definition}{定義}\n\\newtheorem{theorem}{定理}\n")
    for size in (10, 11, 12):
        for variant in ("title", "no-title", "empty-author"):
            yield Case(f"xe-{size}-{variant}", ("" if variant == "no-title" else TITLE) + BODY,
                       f"{size}pt,a4paper", "article", "xelatex", 1., XE)


def source(case):
    driver = ""
    prefix = ""
    if case.engine == "uplatex" and case.cls.startswith("js"):
        # dvipdfmx otherwise keeps its installation-wide stock (usually A4),
        # even when the class has already computed a B5 text frame.
        prefix = "uplatex,dvipdfmx,papersize,"
        driver = "\\usepackage[haranoaji,noalphabet]{pxchfon}\n"
    text = (f"\\documentclass[{prefix}{case.options}]{{{case.cls}}}\n"
            + driver + case.preamble + HEADER + "\\begin{document}\n" + case.body + "\\end{document}\n")
    if case.name.endswith("-empty-author"):
        text = text.replace("山田太郎", "").replace("解析と確率論", r"解析と確率論\\[2pt]{\large 副題について}")
        text = text.replace(r"\section{", r"\section*{")
    return text


def run(cmd, cwd, env):
    result = subprocess.run(cmd, cwd=cwd, env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, timeout=120)
    if result.returncode:
        raise RuntimeError(result.stdout.decode(errors="replace")[-1200:])


def glyphs(page):
    for b in page.get_text("rawdict", flags=pymupdf.TEXTFLAGS_RAWDICT &
                          ~pymupdf.TEXT_PRESERVE_IMAGES)["blocks"]:
        for line in b.get("lines", ()):
            for span in line["spans"]:
                for ch in span["chars"]:
                    c = ch["c"]
                    if "ぁ" <= c <= "ヿ" or "一" <= c <= "鿿" or c == "■":
                        yield c, *ch["origin"], span["size"]


def symbol_origins(page, value="="):
    for b in page.get_text("rawdict")["blocks"]:
        for line in b.get("lines", ()):
            for span in line["spans"]:
                for ch in span["chars"]:
                    if unicodedata.normalize("NFKC", ch["c"]) == value and span["size"] > 9:
                        yield ch["origin"]


def compare(case, path):
    with pymupdf.open(path / "main.pdf") as tex, pymupdf.open(path / "out/main.pdf") as yu:
        if len(tex) != len(yu):
            raise ValueError(f"page count {len(tex)} → {len(yu)}")
        errors = []
        for i, (a, b) in enumerate(zip(tex, yu, strict=True), 1):
            if max(abs(x-y) for x, y in zip(a.rect, b.rect)) > 0.05:
                raise ValueError(f"page {i} size {a.rect} → {b.rect}")
            left, right = list(glyphs(a)), list(glyphs(b))
            if [c[0] for c in left] != [c[0] for c in right]:
                raise ValueError(f"page {i} Japanese text differs ({len(left)} → {len(right)})")
            for x, y in zip(left, right):
                errors.append(tuple(abs(u-v) for u, v in zip(x[1:], y[1:])))
            if case.name == "xe-graph":
                def boxes(p):
                    return [(*d["rect"], d["width"]) for d in p.get_drawings()
                            if d["fill"] and d["rect"].width > 25 and d["rect"].height > 10]
                src, dst = boxes(a), boxes(b)
                if len(src) != 6 or len(dst) != len(src):
                    raise ValueError("missing node boxes")
                for x, y in zip(src, dst):
                    if any(abs(u-v) > 0.6 for u, v in zip(x, y)) or abs(x[-1]-y[-1]) > 0.01:
                        raise ValueError(f"node box displaced {x} → {y}")
            if case.name == "fences":
                for ch in "GP+":
                    src, dst = (list(symbol_origins(p, ch)) for p in (a, b))
                    if not src or len(src) != len(dst) or any(abs(u-v) > 0.06
                            for x, y in zip(src, dst) for u, v in zip(x, y)):
                        raise ValueError(f"aligned row lost its position at {ch}")
            if case.name == "references":
                coords = list(symbol_origins(b))
                if len(coords) != 4 or any(abs(x-y) > 0.035 for p, q in
                       zip(symbol_origins(a), coords, strict=True) for x, y in zip(p, q)):
                    raise ValueError(f"alignment or equal signs differ on page {i}")
                tags = [s["text"] for block in b.get_text("dict")["blocks"]
                        for line in block.get("lines", []) for s in line["spans"]
                        if s["origin"][0] > 490 and s["text"].startswith("(")]
                if tags != ["(1)", "(2)", "(3)"] or len(b.get_links()) < 3:
                    raise ValueError(f"missing tags or links {tags}")
        dx, dy, size = map(max, zip(*errors))
        if max(dx, dy) > case.tolerance or size > 0.025:
            raise ValueError(f"max |Δx|={dx:.3f} |Δy|={dy:.3f} |Δsize|={size:.3f}")
        return [case.name, len(tex), len(errors), round(dx, 4), round(dy, 4), round(size, 4)]


def test(case, folder, cli, env):
    path = folder / case.name
    path.mkdir()
    main = path / "main.tex"
    main.write_text(source(case), encoding="utf8")
    for _ in range(2 if case.name == "references" else 1):
        run([case.engine, "-no-shell-escape", "-interaction=nonstopmode", "-halt-on-error",
             "main.tex"], path, env)
    if case.engine == "uplatex":
        run(["dvipdfmx", "-q", "main.dvi"], path, env)
    run([cli, main, "--out", path / "out", "--pdf", "--no-reference"], path, env)
    if main.read_text(encoding="utf8") != source(case):
        raise ValueError("the original TeX file was modified")
    return compare(case, path)


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("converter", type=Path)
    ap.add_argument("--extended", action="store_true")
    ap.add_argument("--only", nargs="+")
    ap.add_argument("--out", type=Path, help="new folder for the test documents and positions.csv")
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="jsclasses-") as tmp:
        folder = (args.out or Path(tmp) / "test").absolute()
        folder.mkdir(parents=True)
        cache = Path(tmp) / "tex-cache"
        cache.mkdir()
        env = dict(os.environ, TEXMFVAR=str(cache), TEXMFCACHE=str(cache))
        results = []
        failures = []
        for case in cases(args.extended):
            if args.only and not any(case.name.startswith(p) for p in args.only):
                continue
            try:
                results.append(test(case, folder, args.converter.resolve(), env))
            except (ValueError, RuntimeError, OSError, subprocess.TimeoutExpired) as err:
                failures.append(case.name)
                print(case.name, err, flush=True)
        with (folder / "positions.csv").open("x", encoding="utf-8", newline="") as csvfile:
            writer = csv.writer(csvfile)
            writer.writerow(["case", "pages", "ja_glyphs", "max_dx_pt", "max_dy_pt", "max_size_pt"])
            writer.writerows(results)
        print(f"{len(results)} passed, {len(failures)} failed")
        if failures or not results:
            raise SystemExit(1)


if __name__ == "__main__":
    main()
