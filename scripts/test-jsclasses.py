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


STEPS = r"""\usepackage{xcolor}
\newcounter{phase}
\newcommand{\proofstep}[2]{\par\medskip\refstepcounter{phase}\label{#1}\noindent\textcolor{blue!50!black}{\textbf{Step \thephase（#2）}}\quad}
"""
STEP_BODY = r"""証明に入る前の段落。
\proofstep{p:a}{条件}まず $a$ とおく。
\proofstep{p:b}{結論}前の\ref{p:a}を使う。
\proofstep{p:c}{補足と式 $x+y$}最後の段階。

次の段落。
"""
PUNCT = r"""先頭1（条件）と続き。

先頭A「実験」あと。

数字12（項目）\quad 末尾。

これは、\quad 第一。

終わる。\quad 第二。

式 $x$（条件）でも。

（冒頭）の例。

「文頭」と括弧。

次に\quad（まとめ）。

最初（注意）$x$と続き。

英字A、英字B。次はC！後。

英字A！後、もう一回B？次。

英語C！Dと！？英字。

句読点（注）！終わり。

注意！続き？（試験）もう一つ。

前（丸）　次。　見出し。

そのA ・B：試験とX・Y。

後ろ A （括弧） A と B　（括弧）。

最後の英字A：あ、あ：A・例。
"""

MULTI = r"""本文。{\fontsize{8}{11}\selectfont 小さい}続き。{\fontsize{11}{13}\selectfont 大きい}と続く。

{\fontsize{8.25}{10}\selectfont 外側{\fontsize{13.2}{15}\selectfont 内側}続き}次の段落。

{\fontsize{13.2}{20}\selectfont 大きい{\small 小さい}もどる}ふつう。

{\small 小さい{\fontsize{7.75}{9}\selectfont さらに小さい}終わり}ふつう。

{\fontsize{10}{13}\selectfont 標準の大きさ}と{\fontsize{12}{14}\selectfont 標準の後}続き。

最後の段落。
"""

TYPER = r"""\newcommand{\registerface}[3]{\expandafter\def\csname face@#1\endcsname{\fontsize{#2}{#3}\selectfont}}
\newcommand{\pickface}[1]{\csname face@#1\endcsname}
\registerface{note}{8.5}{11}
\newcommand{\minitext}{\fontsize{9.2}{12.8}\selectfont}
"""
POINTS = r"""普通の本文。{\pickface{note}注記の幅}を調べる。{\minitext 補足事項}のあと。

{\fontsize{11pt}{13.5pt}\selectfont 段落の本文。二行目の折り返しを確かめるために長い文を置く。短い文の続き、もう一つの文。段落の終わり。\par}

次の段落。{\fontsize{8.5pt}{11pt}\selectfont 式 $x+y$ と注記}の続き。
"""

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
VERTICAL_PREAMBLE = r"""\usepackage[dvipdfm,margin=20mm]{geometry}
\newcommand{\breakline}{\par\vspace{.1ex}\hrule height .7pt\vspace{1.0ex}}
\newcommand{\parthead}[2]{\clearpage\refstepcounter{section}\label{#1}#2\breakline}
\newcommand{\sub}[1]{\par\addvspace{1.55ex plus .6ex}\noindent{\sffamily\bfseries\gtfamily#1}\par\nobreak\vspace{.2ex}}
\setlength{\parindent}{0pt}
\setlength{\parskip}{2pt}
"""
QUOTATIONS = r"""引用の前。
\begin{quote}
一つ目の引用。

左をそろえた段落。
\end{quote}
\begin{quotation}
次の引用。

字下げする段落。
\end{quotation}
引用の後。
"""
LECTURE_COVER = r"""\begin{center}
{\LARGE\bfseries\gtfamily\color{ink}距離と $\ell^1$ 積\par}
\vspace{2mm}
{\large 著者名\par}
\vspace{1.5mm}
{\small 草稿\quad 改訂版}
\end{center}
\begin{quote}\small
\textbf{概要}\quad 距離の和を考える。

係数を $a$ とおく。
\end{quote}
\section{初めに}\label{sec:first}
本文に戻る。
\clearpage
\phantomsection\label{sec:index}
\pdfbookmark[1]{記号と式}{nav-index}
\markboth{記号と式・索引}{}
{\Large\gtfamily\bfseries\color{ink}記号と式\par}
\breakline
最初の節は第\ref{sec:first}節。
"""
LECTURE_REFS = r"""文献\cite[系1，$p=1$]{a}と\cite{b}。
\begingroup
\small\setlength{\parskip}{1pt}
\makeatletter
\renewcommand{\section}{\@ifstar{\sub}{\sub}}
\makeatother
\renewcommand{\refname}{参考文献}
\phantomsection\label{sec:bib}\pdfbookmark[1]{参考文献}{sources}
\begin{thebibliography}{9}
\setlength{\itemsep}{2pt}
\bibitem{b}文献乙。
\bibitem{a}文献甲。
\end{thebibliography}
\noindent 引用先の節番号は各原稿に従う。
\endgroup
"""
MATH_ALPHABETS = r"""記号 $\mathcal{X}$ と $\mathscr{X}$ と $\mathfrak{X}$ を区別する。

条件 $\mathscr{A}_{i}$ と $\mathscr{C}^j$ を満たす $\mathfrak{a}_i$ を取る。

添字 $X_{\mathscr{A}}$ と $Y_{\mathfrak{X}}$ と $Z_{x_{\mathscr{C}}}$ の場合。

集合 $\mathscr{X}\subset\mathscr{C}$ 上で $\mathfrak{X}_{\mathcal{G}_{X,M}}$ を考える。

分数を用いず $X/M$ と $V/Y$ を記す。添字 $X_{V,Y}$ と $W_{X/M}$ を比較する。
"""
# A text-style sum is exactly one em tall. TeX drops its subscripts
# relative to the operator box, affecting the lineskip above a display.
INLINE_OPERATORS = r"""次の和 $\sum_{i,j} a_{ij}$ について
\[
  S = \sum_{i,j} a_{ij}
\]
とおく。次の積 $\prod_{i,j} b_{ij}$ について
\[
  T = \prod_{i,j} b_{ij}
\]
とおく。添字のある文字 $x_{i,j}$ に戻る。
"""
VERTICAL_FLOW = r"""\setlength{\abovedisplayskip}{7pt}
\setlength{\belowdisplayskip}{7pt}
\setlength{\abovedisplayshortskip}{5pt}
\setlength{\belowdisplayshortskip}{6pt}
最初の段落。
\sub{小見出し}
\begin{equation}x=y\end{equation}
次の段落。

\[x=y\]

独立した段落。\par
\begin{align}x&=y\end{align}
ここで終わる。
\section{新しい節}
\[\frac{m}{k}=p\]
本文に戻る。
\hrule
\begin{equation}x=y\end{equation}
最後の段落。
"""
OPENING_ALIGNMENT = r"""\begin{align*}
x&=1\\
y&=2
\end{align*}

最初の段落。
\[ z=x+y \]
続きの文章。
"""
GROUPED_DISPLAYS = r"""{\small \[a=b\]}

本文。

{\large \begin{equation*}\mathcal{A}=B\end{equation*}}

{\footnotesize $$c=d$$}

終わり。
"""
# The line endings depend on TeX's integer badness and on the stretch
# on both sides of '='. Leave the spaces at the math boundaries intact.
JUSTIFIED_INLINE = (
    r"候補となるすべての点を集めた平面上の集合$\mathcal{A}$ のなかで以下の方程式$x=y$ "
    r"を満たす点の個数がある正の整数の二倍$2n$ であると仮定したとき各点（要素） "
    r"に対応する第一座標を取り出して$a_i$を昇順に並べて得る列を考える．" "\n\n"
    r"有限列の各項に順番に番号をつけるとき， 与えられた列の長さを$2n$ "
    r"としてもとの列の最初の項に割り当てる番号を$1$ と定めることにして数列の各項をすべて足し合わせた値を$x$ "
    r"と書く場合にこの総和に最も近い値をとるようなある一つの項$a_i$ についての添字（番号） "
    r"の値が最も小さいものを代表元として選べば$a_i$の値はただ一つに定まる．" "\n"
)
DISPLAY_SIZE = r"""最初の段落。
\SIZE 続きの文である。
\[x=y\]
次の文である。
\begin{equation}x=y\end{equation}
次の文の続き。

以降の本文。
\newpage
\normalsize
標準に戻す。

{\SIZE 変更した文字。
\[x=y\]
続きの文章。

最後の行。
}

ここで終わり。
"""
PROOF_PREAMBLE = r"""\usepackage{amsmath,amsthm}
\newtheorem{theorem}{定理}[section]
\renewcommand{\proofname}{証明}
\renewcommand{\baselinestretch}{STRETCH}
"""
PROOF_FLOW = r"""\begin{center}
{\Large 研究会の資料}\\[4pt]
日付と著者
\end{center}
\section{最初の資料}
最初の段落。

次の段落。
\begin{theorem}この定理を示す。\end{theorem}
\begin{proof}
仮定より、結論が得られる。
\end{proof}
\subsection{次の項目}
段落の始まり。
\begin{proof}[別証]
追加の証明をここに置く。
\end{proof}
次の文が続く。
\begin{proof}
二番目の証明である。

さらに議論を続ける。
\end{proof}
普通の本文を置く。
\newpage
\section{節の確認}
本文の始まり。
\subsection{後の小節}
本文の続き。
\begin{proof}
短い証明。
\end{proof}
最後の段落。
\newpage
\subsection{小節の確認}
前半の式を用いる。
\[
x+y=1
\]
その後の式を用いる。
\[
z=\frac{1}{2}
\]
補足の文章。
\begin{proof}
最初に確認する。
\[
 x=y+1
\]
これで示せた。
\end{proof}
最後の文章。
\newpage
別の段落。
\begin{proof}
等式が得られる。
\[ x=y \qedhere \]
\end{proof}
次の段落。
\begin{proof}
番号のある式。
\begin{equation}
 x=1. \qedhere
\end{equation}
\end{proof}
次の段落。
\begin{proof}
\begin{enumerate}
\item 前半の文章。
\item 後半の文章。
\end{enumerate}
\end{proof}
補足の文章。
\begin{proof}[]
短い説明。
\end{proof}
終わりの段落。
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


PICTURE = r"""\begin{figure}[htbp]
\centering
\setlength{\unitlength}{0.8pt}
\begin{picture}(360,157)(-5,4)
\put(18,24){\vector(1,0){307}}
\put(18,24){\vector(0,1){121}}
\put(333,18){$x$}
\put(4,138){$y$}
\qbezier(25,36)(160,189)(318,50)
\put(25,36){\circle*{5}}
\put(318,50){\circle{6}}
\multiput(88,24)(86,0){3}{\line(0,1){27}}
\put(45,7){$(a_1,b_1)$}
\put(127,7){$(a_1+a_2,b_2)$}
\put(73,126){$f_0\longrightarrow f_1 \longrightarrow f_2$}
\end{picture}
\caption{座標と曲線}\label{fig:curve}
\end{figure}
図\ref{fig:curve}は曲線を表す。
"""

ARROWS = r"""長い矢印の幅を調べる。
\[
A\longrightarrow K\longleftarrow K\longleftrightarrow K
\]
\[
B\Longrightarrow K\Longleftarrow K\Longleftrightarrow K
\]
本文で $A\longrightarrow K\Longrightarrow K$ と置く。

添字 $x_{A\longrightarrow K\Longrightarrow K}$ の場合。
"""

DISPLAY_PAIRS = r"""\setlength{\abovedisplayshortskip}{2pt}
\setlength{\belowdisplayshortskip}{6pt}
\setlength{\abovedisplayskip}{13pt}
\setlength{\belowdisplayskip}{11pt}
行頭。
\[ X=A \]
\[ X=B \]
\[ X=C \]

\[ X=D \]
\begin{equation}X=E\end{equation}
\begin{align} X&=F\\ X&=G\end{align}
\[ X=H \]
本文。
"""

LONGTABLE = r"""表\ref{tab:length}は\pageref{tab:length}ページ。
\begin{longtable}@position@{|>{\raggedright\arraybackslash}p{.3\textwidth}|p{.42\textwidth}|}
\caption[短い題]{測定値}\label{tab:length}\\
\hline 列名 & 単位\\\hline\endfirsthead
\hline 列名 & 単位\\\hline\endhead
@rows@
\end{longtable}
次の段落。
"""

PAIRED_TABLES = r"""\section{用語と出典}
\subsection*{記号の対応}
\begin{indexentries}
距離と半径 & 前半で用いた記号と出典の一覧\\
半径の比較 & 体積の比と集中の関係\\
\end{indexentries}

\subsection*{補題の対応}
\begin{indexentries}
定義の復習 & 序章で導入した記号の説明\\
測度の随伴 & 第二章の補題\\
\end{indexentries}
次の段落。
"""
INDEX_ENTRIES = r"""\usepackage{booktabs,array}
\newenvironment{indexentries}
{\begin{center}\footnotesize
 \setlength{\tabcolsep}{3pt}
 \setlength{\emergencystretch}{3em}
 \sloppy
 \renewcommand{\arraystretch}{1.18}
 \begin{tabular}{@{}p{.25\textwidth}p{.45\textwidth}@{}}
 \toprule 項目 & 初出と説明\\\midrule}
{\bottomrule\end{tabular}\end{center}}
"""
TABLE_SECTIONS = r"""頁と見出しを対応させる。
\subsection*{最初の対応}
\begin{longtable}[c]{@{}p{.50\textwidth}p{.14\textwidth}@{}}
識別子 & 種類\\
\midrule
\endhead
前提 & 定義\\
\end{longtable}
\subsection*{続きの対応}
\begin{longtable}[c]{@{}p{.50\textwidth}p{.14\textwidth}@{}}
識別子 & 種類\\
\midrule
\endhead
最初の結果 & 定理\\
二番目の結果 & 補題\\
\end{longtable}
本文に戻る。
"""

GRID = r"""\begin{center}
\begin{tabular}{|p{24mm}|p{62mm}|p{36mm}|}
\hline
列名 & 見出し & 行末\\
\hline
正方形 & 三角形\newline 左右に並べる & 図形の面積\\
\hline
東京 & 札幌 & 高松\\
\hline
\end{tabular}
\end{center}
"""
RESIZED = r"""\begin{table}[ht]
\centering
\scriptsize
\begingroup
\hbadness=10000
\setlength{\tabcolsep}{2.5pt}
\renewcommand{\arraystretch}{1.2}
\resizebox{0.96\textwidth}{!}{%
\begin{tabular}{|p{20mm}|p{36mm}|p{22mm}|p{25mm}|p{17mm}|p{20mm}|}
\hline
番号 & 図形 & 説明 & 周長 & 高さ & 面積\\
\hline
赤 & 正方形\newline 正五角形 & 一辺 & 青 & 緑 & 黒\\
\hline
黄 & 直角三角形 & 底辺 & 紫 & 白 & 茶\\
\hline
\end{tabular}}
\endgroup
\end{table}
"""


COMMUTATIVE = r"""\begin{figure}[ht]
\centering
\begin{tikzcd}[column sep=6em,row sep=4em,cells={nodes={inner xsep=.5ex,inner ysep=.5ex}}]
A \arrow[r,shift left=1.1ex,"f"]
  \arrow[r,phantom,"\bot"{description,fill=none,inner sep=0pt}]
  \arrow[d,xshift=1.5ex,"p"]
  \arrow[d,phantom,"\vdash"{description,fill=none,inner sep=0pt}]
  & B \arrow[l,shift left=1.1ex,"g"] \arrow[d,"q"] \\
C \arrow[u,xshift=-1.5ex,"r"] \arrow[r,"h"'] & D
\end{tikzcd}
\end{figure}
図式。
"""


EMPTY_ARG = r"""空引数 $\Family{}$ と $\Family{x}$ を比べる。
続けて $\Family{}+\Family{y}=Z$ を計算。
"""


PAGE_POINTS = r"""段落は\pageref{run:in}頁、補足は\pageref{extra}頁。
\newpage
\paragraph{補助計算}\label{run:in}この段落は短い。
\newpage
別の説明。\phantomsection\label{extra}

先の段落は\pageref{run:in}頁。追記は\pageref{last}頁。
\newpage
\phantomsection\label{last}追記。
"""


APPENDIX = r"""\LEVEL{本文}
\begin{theorem}\label{t}最初の主張。\end{theorem}
\begin{lemma}\label{l}次の主張。\end{lemma}
参照は \ref{t} と \ref{a} と \ref{b} と \ref{x} である。
\appendix
\LEVEL{証明}\label{a}
\begin{theorem}\label{x}付録の主張。\end{theorem}
\begin{lemma}\label{y}次の主張。\end{lemma}
\LOWER{補足}
\LEVEL{詳細}\label{b}
\begin{lemma}\label{z}最後の主張。\end{lemma}
"""
APPENDIX_PREAMBLE = r"""\usepackage{amsthm,hyperref}
\newtheorem{theorem}{定理}[LEVEL]
\newtheorem{lemma}[theorem]{補題}
"""
APPENDIX_EQUATIONS = r"""\section{本文}
参照は式\eqref{eq:a}と式\ref{eq:b}。
\appendix
\section{証明}
\begin{equation}\label{eq:a}1+1=2\end{equation}
\section{詳細}
\begin{equation}\label{eq:b}2+2=4\end{equation}
"""
CUSTOM_TAGS = r"""\section{式番号}
先に\ref{eq:s}と\eqref{eq:a}を参照する。
\begin{equation}1+1=2\end{equation}
\begin{equation*}2+2=4\tag*{特例A}\label{eq:s}\end{equation*}
\[3+3=6\tag {通常B}\label{eq:a}\]
\begin{equation}4+4=8\end{equation}
"""
PARTS = r"""\frontmatter
\maketitle
\tableofcontents
\mainmatter
\part{測度と変換}\label{part:a}
\chapter{基礎}\label{ch:first}
\section{準備}
最初の本文。
\part{距離と曲率}\label{part:b}
\chapter{応用}\label{ch:second}
次の章の本文。
"""

MATTER = r"""\frontmatter
\chapter{序文}\label{pref}
序文の一頁。
\newpage
続きの頁。
\mainmatter
\chapter{基本}\label{base}
前付は\pageref{pref}頁。本文は\pageref{base}頁。
\backmatter
\chapter{補遺}
本文の第\ref{base}章を参照。
"""


STEALTH = r"""\begin{figure}[ht]
\centering
\begin{tikzpicture}[>=stealth]
\node[draw,rounded corners,align=center] (x) at (-3,2) {入力\\$\boldsymbol u$};
\node[draw,rounded corners,align=center] (y) at (3,2) {変換\\$f$};
\node[draw,rounded corners,align=center] (z) at (0,0) {結果\\$f(\boldsymbol u)$};
\draw[->] (x) -- (z);
\draw[->,line width=.8pt] (y) to (z);
\node[align=center] at (0,-1.7) {$v$ を計算\\次の段階へ};
\end{tikzpicture}
\end{figure}
計算図。
"""


SLOPED = r"""\begin{figure}[ht]
\centering
\begin{tikzpicture}[x=1cm,y=1cm,>=Latex,
  dot/.style={circle,fill=black,inner sep=1.6pt},
  guide/.style={draw=black!50,densely dashed,line width=.7pt}]
\coordinate (P) at (0,0);
\coordinate (Q) at (4,2);
\coordinate (R) at (8,0);
\draw[blue,line width=1pt] (P) -- (Q) -- (R);
\draw[guide] (P) -- (R);
\draw[decorate,decoration={brace,amplitude=5pt,raise=5pt}]
  (R) -- node[midway,yshift=-14pt,inner sep=1pt] {$L$} (P);
\node[dot,label=above left:$P$] at (P) {};
\node[dot,label=above:$Q$] at (Q) {};
\node[dot,label={[xshift=2pt]above right:$R$}] at (R) {};
\path (P) -- node[pos=.53,sloped,above,fill=white,inner sep=2pt] {$a+\lambda$} (Q);
\path (Q) -- node[pos=.47,sloped,above,fill=white,inner sep=2pt] {$b-\lambda$} (R);
\node[draw=black,rounded corners=2pt,anchor=east,align=center,inner sep=3pt]
  (key) at (-1,0) {長さ\\$a+b$};
\draw[-{Latex[length=2mm]}] (key.east) -- (-.15,0);
\end{tikzpicture}
\end{figure}
図の確認。
"""


# The two definitions differ in register, title box, widths and spacing.
# No command name or threshold is fixed by the importer.
INDEX_MACROS = r"""
\newcommand{\shortrow}[3]{%
  \par\noindent\begin{minipage}{\linewidth}%
  \setbox2=\hbox{$#2$}\ifdim\wd2>.48\linewidth
  #1\hfill#3\par\nobreak\noindent\hspace{1em}\box2%
  \else\makebox[.4\linewidth][l]{#1}\box2\hfill#3%
  \fi\end{minipage}\par\vspace{5pt}}
\newcommand{\symbolrow}[3]{%
  \par\noindent\begin{minipage}{\linewidth}%
  \setbox0=\hbox{$\textstyle #2$}\ifdim\wd0>.5\linewidth
  #1\hfill#3\par\nobreak\noindent\hspace{1em}\box0%
  \else\parbox[c]{.25\linewidth}{\raggedright #1}%
  \hspace{.05\linewidth}\box0\hfill#3%
  \fi\end{minipage}\par\vspace{4pt}}
"""
FORMULAS = r"""\shortrow{加法}{x+y=2}{第一}
\symbolrow{差の公式}{a-b=1}{第二}
\shortrow{長い式}{a_1+a_2+a_3+a_4+a_5+a_6+a_7+a_8+a_9+a_{10}+a_{11}+a_{12}=0}{第三}
\symbolrow{長い項目名は二行に折り返す}{u=v}{第四}
\shortrow{面積}{\mathcal A(r)=\pi r^2}{第五}
\symbolrow{検算}{t=z}{第六}
"""

def cases(extended):
    short = TITLE + "\\section{章節}\n記述の位置。\n"
    running = r"""\usepackage{fancyhdr}
\pagestyle{fancy}\fancyhf{}
\fancyhead[L]{\small 見出し}\fancyhead[R]{\small 右端}
\fancyfoot[C]{\thepage}
\setlength{\headheight}{14pt}
"""
    runin = r"""\paragraph{Metric と距離}本文の最初の行。

\subparagraph{Measure と測度}続きの本文。

\paragraph*{mm 空間と集中．} mm 空間を考える。

\paragraph{Local}本文の始まり。
"""
    yield Case("runin-fonts", runin, "11pt", "jsbook")
    # Only the first line of this run-in paragraph would fit on page 1.
    # Shrinking the display skips to squeeze that line in changes both pages.
    body = ("先に式を置く。\n" + r"\[ x=1 \]" + "\n\n" + "本文の行。\n\n" * 34
            + r"\paragraph{距離と集中}補足の説明をここから始める。"
            + "同じ段落を続けて次の行まで書く。" * 8 + "\n\n締めくくり。\n")
    yield Case("runin-break", body, "11pt", "jsbook")
    yield Case("running-11", "本文の先頭。\\newpage\n次の頁。\n", "11pt", preamble=running)
    yield Case("running-12", "本文の先頭。\n", "12pt,b5paper",
               preamble=running + "\\setlength{\\headsep}{15pt}\n\\setlength{\\footskip}{24pt}\n"
               "\\renewcommand{\\headrulewidth}{0.6pt}\n")
    yield Case("running-default", "既定の見出し位置。\n",
               preamble=running.split(r"\setlength")[0])
    for name, left, right in (
        ("normal", "点群から地図へ", "資料 第三版"),
        ("mixed", r"\small 小さな見出し", "分類の方法"),
        ("opposite", "分類の方法", r"\small 小さな見出し"),
    ):
        heads = (r"\usepackage[margin=24mm]{geometry}" + "\n"
                 + running.replace(r"\small 見出し", left)
                 .replace(r"\small 右端", right).split(r"\setlength")[0])
        yield Case("running-" + name, "最初の頁。\\newpage\n次の頁。\n",
                   "11pt", "ltjsarticle", "lualatex", .03, heads)
    for label, option in (("10pt", "10pt"), ("11pt", "11pt"), ("12pt", "12pt"),
                          ("columns", "twocolumn"), ("titlepage", "titlepage")):
        yield Case("undated-" + label + "-both", short, option)
    yield Case("undated-book-both", short, cls="jsbook")
    book_numbers = r"""\section{前置}\label{early}
\subsection{注記}\label{note}
節\ref{early}と項\ref{note}と式\eqref{one}の参照。
\begin{equation}1+1=2\label{one}\end{equation}
\chapter{本章}
\section{準備}
\begin{equation}2+2=4\label{first}\end{equation}
\section{議論}
\begin{equation}3+3=6\label{second}\end{equation}
式\eqref{first}と式\eqref{second}を参照。
"""
    for cls in ("jsbook", "jsreport"):
        for scope in ("chapter", "section"):
            pre = "\\usepackage{amsmath,hyperref}\n"
            if scope == "section":
                pre += "\\numberwithin{equation}{section}\n"
            yield Case(f"book-number-{cls}-{scope}", book_numbers, "openany", cls, preamble=pre)
    yield Case("undated-date", short)
    yield Case("undated-summary-both", TITLE + "\\begin{abstract}\n概要の説明。\n\\end{abstract}\n" + BODY)
    yield Case("italic-steps", r"""\begin{proof}[{補題1.2の証明}]
\emph{Step 1.} 仮定を使う。

\emph{Step 2.} Step 1 と同様である。
\end{proof}
""", "11pt", preamble=r"\usepackage{amsthm}" + "\n")
    yield Case("italic-math", r"""\begin{proof}[{Step 1. $\text{(2)}\Rightarrow\text{(1)}$ の証明}]
\emph{Step 2. $\text{A}$} を確認する。
\end{proof}
\textsf{Case $\text{B}$} の補足。
\emph{日本語で $\text{条件}$} の判定。

\textsf{深さ $\text{乙}$} 以上。

\emph{補題 $\operatorname{X-1}(x)$} の場合。

$\operatorname{X-1}x$ の値。

$\sin(x)+\cos x$ の値。

時
aの値。

時
$x$の値。
""", preamble=r"\usepackage{amsthm}" + "\n")
    yield Case("ja-line-end", r"""以下を考える。
\begin{equation}\label{eq:line}
  x+y=z.
\end{equation}
式\ref{eq:line}から従う。
""")
    yield Case("italic-body", r"""\textit{Leaf} の先にある。\emph{leaf}, 枝。\emph{A.} 文字。End. 続き。

{\small \textit{Small} 例。}

{\footnotesize \emph{Note.} 註。}

{\large \emph{Large.} 本文。}

{\scriptsize \textit{Note.} 記号。}
""")
    yield Case("xspcode", "和(文)の[括弧]の内側。和+欧,文.文:文;文 \\%文。和A文。\n")
    yield Case("custom-tags", CUSTOM_TAGS, preamble="\\usepackage{amsmath,hyperref}\n")
    yield Case("formula-branches", r"""\section{連立方程式}
二つの式を比べる。
\[ a\overset{\eqref{eq:b}}{=}b \]
\begin{subequations}\label{eq:pair}
\begin{align}
  a &= 1\label{eq:a}\\
  b &= 2\label{eq:b}
\end{align}
\end{subequations}
\begin{equation}\label{eq:next}c=3\end{equation}
\[
  A\xrightarrow{\text{\ref*{eq:a}, \eqref{eq:pair}}}B
\]
""", preamble="\\usepackage{amsmath,hyperref}\n")
    yield Case("formula-captions", r"""\section{準備}\label{sec:first}
番号とリンクを区別する。
\[
  a\xrightarrow{\text{\jump{sec:two}{比較}}}b
\]
\[
  \underbrace{a+b}_{\text{\hyperref[sec:three]{次の例}}}
\]
\newpage
\section{比較の節}\label{sec:two}
次の例を見る。
\[ X\xleftarrow{\text{\jump{sec:three}{例へ}}}Y \]
\newpage
\section{例}\label{sec:three}
ここで終わる。
""", preamble=r"""\usepackage{amsmath,hyperref}
\newcommand{\jump}[2]{\hyperref[#1]{#2}\,{\scriptsize p.\pageref*{#1}}}
""")
    yield Case("formula-folios", r"""\section{序論}\label{sec:first}
参照する。
\[ a\xrightarrow{\text{\go{sec:last}{比較}}}b \]
""" + "\\newpage\n本文。\n" * 8 + r"""\newpage
\section{比較の節}\label{sec:last}
最終ページ。
""", preamble=r"""\usepackage{amsmath,xcolor,hyperref}
\newcommand{\go}[2]{\hyperref[#1]{#2}\,\textcolor{blue}{\scriptsize p.\pageref*{#1}}}
""")
    yield Case("formula-unlinked", r"""\section{序論}\label{sec:first}
単独では\ref*{sec:last}と\pageref*{sec:last}。

前方の\hyperref[sec:last]{第\ref*{sec:first}節の補足}を見る。

\hyperref[sec:last]{比較 $a+b$}へ。
\newpage
\section{参照先}\label{sec:last}
最終ページ。
""", preamble="\\usepackage{amsmath,hyperref}\n")
    yield Case("formula-tags", r"""\section{式番号}
先の式と後の式を比べる。
\begin{equation*}x=0\tag*{特例A}\label{eq:s}\end{equation*}
\[
  X\xleftarrow[\ref{eq:s}]{\eqref{eq:a}}Y
\]
\begin{equation*}y=1\tag{通常B}\label{eq:a}\end{equation*}
\[x\underset{\eqref{eq:a}}{+}y=1\]
""", preamble="\\usepackage{amsmath,hyperref}\n")
    yield Case("formula-links", r"""\section{準備}\label{sec:intro}
番号の例。
\begin{equation}\label{eq:first}a=1\end{equation}
\[
  a\overset{\eqref{eq:later}}{=}b
\]
\newpage
番号の続き。
\setcounter{equation}{9}
\begin{equation}\label{eq:later}b=1\end{equation}
\[
  A\xrightarrow{\text{\ref{sec:intro}, \eqref{eq:first}}}B
\]
""", preamble="\\usepackage{amsmath,hyperref}\n")
    yield Case("label-aliases", r"""\section{基本}\label{sec:one}\label{sec:also}
参照は第\ref{sec:also}節の式\eqref{eq:other}と式\eqref{eq/part=2}。
\begin{equation}\label{eq:a}\csname ltx@label\endcsname{eq:other}
x=1
\end{equation}
   \begin{equation*}\tag{LD}\label{eq:x}\alsoLabel{eq/part=2}
    y=2
   \end{equation*}
\begin{equation}\label{eq:last}z=3\end{equation}
最後は式\eqref{eq:last}。
""", preamble=r"""\usepackage{amsmath,hyperref}
\makeatletter
\newcommand*{\alsoLabel}[1]{\ifmeasuring@\else\AddToHookNext{label}{\ltx@label{#1}}\fi}
\makeatother
""")
    yield Case("empty-arg", EMPTY_ARG, preamble=r"\newcommand{\Family}[1]{\mathcal F_{#1}}"+"\n")
    yield Case("page-points", PAGE_POINTS, preamble=r"\usepackage{hyperref}"+"\n")
    for cls, level, lower in [("jsarticle", "section", "subsection"), ("jsbook", "chapter", "section")]:
        yield Case("appendix-" + cls, APPENDIX.replace("LEVEL", level).replace("LOWER", lower),
                   cls=cls, preamble=APPENDIX_PREAMBLE.replace("LEVEL", level))
    yield Case("appendix-equations", APPENDIX_EQUATIONS, preamble=(
        "\\usepackage{amsmath,hyperref}\n\\numberwithin{equation}{section}\n"))
    yield Case("book-parts", PARTS, "11pt,openany", "jsbook",
               preamble="\\usepackage[margin=24mm]{geometry}\n")
    # A part fits at the foot of the contents page, but the chapter
    # that follows does not. Keep the two entries together.
    many = "".join(r"\section{資料の整理}" + "\n節の本文。\n" for _ in range(32))
    contents = r"""\frontmatter
\tableofcontents
\mainmatter
\chapter{準備}
""" + many + r"""\part{応用}
\chapter{対応表}
\section{後編}
章の本文。
"""
    yield Case("book-parts-toc", contents, "11pt,a4paper,openany", "jsbook",
               preamble="\\usepackage[margin=24mm]{geometry}\n")
    yield Case("book-parts-right", PARTS, "10pt,openright", "jsbook")
    yield Case("book-parts-report", PARTS.replace(r"\frontmatter", "").replace(r"\mainmatter", ""),
               "11pt,openany", "jsreport", preamble="\\usepackage[margin=24mm]{geometry}\n")
    refs = r"""\begin{thebibliography}{99}
\bibitem{a} 第一の文献、著者の名前と書名。書名の後ろに長い補足を追加し、次の行に続くところで折り返しの位置と字下げを調べる。
\bibitem{b} 第二の文献。続きの行も本文の先頭に合わせる。
\bibitem{c} 第三の文献。
\bibitem{d} 第四の文献。
\bibitem{e} 第五の文献。
\bibitem{f} 第六の文献。
\bibitem{g} 第七の文献。
\bibitem{h} 第八の文献。
\bibitem{i} 第九の文献。
\bibitem{j} 第十の文献。二桁の文献番号を付ける。
\end{thebibliography}
"""
    for cls in ("jsbook", "jsreport", "jsarticle"):
        opening = r"\section{参照}" if cls == "jsarticle" else "\\tableofcontents\n\\chapter{参照}"
        yield Case(f"manual-refs-{cls}", opening + "\n" + r"文献 \cite{a} と \cite{j} を参照する。" + "\n" + refs,
                   "11pt,openany" if cls != "jsarticle" else "11pt", cls)
    ragged = refs.replace("{99}", "{99}\n" + r"\raggedright")
    ragged = ragged.replace("第三の文献。", "On the structure of families of spaces with a prescribed "
                            "boundary and the stability of weak solutions. Quarterly Journal, 2026.")
    yield Case("manual-refs-left", ragged, "11pt,openany", "jsbook")
    color_setup = r"""\usepackage{xcolor}
\definecolor{WebInk}{HTML}{2364AA}
\usepackage[colorlinks,allcolors=blue!35!black]{hyperref}
\hypersetup{urlcolor=WebInk,citecolor={green!40!black}}
\usepackage{pxjahyper}
"""
    links = r"""\tableofcontents
\chapter{基本事項}\label{ch:key}
\section{参照先}
第\ref{ch:key}章の\pageref{ch:key}頁、文献\cite{guide}を参照する。

\href{https://example.org/guide}{参照元}と\url{https://example.org/item}を開く。
\begin{thebibliography}{1}
\bibitem{guide} 参考資料。
\end{thebibliography}
"""
    for scope in ("section", "all", "page", "none"):
        setup = color_setup + ("" if scope == "section" else "\\hypersetup{linktoc=" + scope + "}\n")
        yield Case("link-colors-" + scope, links, "11pt,openany", "jsbook", preamble=setup)
    running_book = r"""\chapter{本論}
\section{最初の節}
本文の始まり。
\newpage
二枚目の本文。
\newpage
三枚目の本文。
"""
    for label, options, margin in [
            ("a4", "11pt,a4paper", "margin=24mm"),
            ("nomag", "11pt,nomag", "margin=24mm"),
            ("override", "11pt,b5paper", "a4paper,margin=22mm"),
            ("oneside", "11pt,oneside", "margin=24mm"),
            ("iso", "11pt,b5paper", "margin=22mm"),
            ("jis", "11pt,b5paper", "b5j,margin=22mm")]:
        yield Case("book-header-" + label, running_book, options + ",openany", "jsbook",
                   preamble="\\usepackage[" + margin + "]{geometry}\n")
    marks = r"""\chapter*{序章}
\phantomsection\addcontentsline{toc}{chapter}{序章}\markboth{序章}{序章}\label{pre}
\section*{見出し}
本文をここから始める。
\newpage
偶数ページの本文。
\newpage
奇数ページの本文。
\newpage
\markboth{左の柱}{右の柱}
ここから柱を変える。
\newpage
片側の柱。
\newpage
\markright{改めた柱}
奇数ページだけ変更する。
\newpage
最後の頁。
"""
    yield Case("book-page-titles", marks, "11pt,openany", "jsbook",
               preamble="\\usepackage[hidelinks]{hyperref}\n")
    entry = r"""\tableofcontents
\chapter*{序章}\label{pre}
\phantomsection\addcontentsline{toc}{chapter}{序章}
\markboth{序章}{}
本文の先頭。
\clearpage
\phantomsection\addcontentsline{toc}{chapter}{参考文献}
\begin{thebibliography}{1}
\bibitem{a} 著者。書名。
\end{thebibliography}
"""
    yield Case("book-explicit-toc", entry, "openany", "jsbook",
               preamble="\\usepackage[hidelinks]{hyperref}\n")
    yield Case("matter", MATTER, cls="jsbook")
    short = MATTER.replace("\\newpage\n続きの頁。\n", "")
    yield Case("matter-odd", short, cls="jsbook")
    yield Case("matter-openany", short, "openany", "jsbook")
    yield Case("matter-symmetric", short, "11pt,openany", "jsbook",
               preamble="\\usepackage[margin=24mm]{geometry}\n")
    yield Case("matter-symmetric-oneside", short, "11pt,oneside,openany", "jsbook",
               preamble="\\usepackage[margin=24mm]{geometry}\n")
    yield Case("matter-oneside", short, "oneside", "jsbook")
    yield Case("book-open-left", r"""\chapter{最初}
余白を比べる。
\chapter{次章}
一つの例。
""", "openleft", "jsbook")
    yield Case("report-inline-title", TITLE + "最初の文。\n", "notitlepage", "jsreport")
    yield Case("list-numbering", r"""項目の順番を確かめる。
\begin{enumerate}[label=(\alph*),start=3,leftmargin=3zw,itemsep=2pt]
\item 最初の項目。
\item 次の項目。
\end{enumerate}
別の一覧に切り替える。
\begin{enumerate}[label=\arabic*),start=7]
\item 最初の数字。
\item 次の数字。
\end{enumerate}
以上である。
""", preamble=r"\usepackage{enumitem}"+"\n")
    yield Case("list-resume", r"""仮定を並べる。
\begin{enumerate}
\item 最初の仮定。
\item 次の仮定。
\item 最後の仮定。
\end{enumerate}
さらに次の項目が従う。
\begin{enumerate}[resume]
\item 追加の条件。
\end{enumerate}
\begin{enumerate}[series=parts,label=(\alph*),start=3]
\item 補足の前半。
\end{enumerate}
別の番号を挟む。
\begin{enumerate}\item 独立の項目。\end{enumerate}
\begin{enumerate}[resume*=parts]
\item 補足の後半。
\end{enumerate}
""", preamble=r"""\usepackage{enumitem}
\setlist[enumerate]{leftmargin=2em,topsep=0.4em,itemsep=0.2em}
""")
    yield Case("proof-end", r"""\begin{proof}この性質から次の式が従う。
\[a=b\]
を得る．$\theta\downarrow0$ より，直前に得られた評価を使い (12.34) を得る．結論は (12.34) と同一の式になっている．
\end{proof}
次の段落。
\begin{proof}この性質から次の式が従う。
\[a=b\]
を得る．$\theta\downarrow0$ より，直前に得られた評価を使い (12.34) を得る．結論は (12.34) と同一の式になっているとわかる．
\end{proof}
最後の段落。
""", "11pt,a4paper,openany", "jsbook", preamble=r"""\usepackage[margin=24mm]{geometry}
\usepackage{amsmath,amsthm}
""")
    yield Case("theorem-title-spaces", r"""定理名と副題。
\begin{lemma}[A bound for Sets~I--III]
単語間に空白がある。
\end{lemma}
\begin{proof}[Proof of Lemma~I]
成立する。
\end{proof}
""", preamble=r"""\usepackage{amsthm}
\newtheorem{lemma}{Auxiliary Lemma}
""")
    yield Case("named-theorems", r"""前の段落。
\begin{lemma}共通の番号を使う。\end{lemma}
\begin{proof}短い証明。\end{proof}
\begin{theorem}[有界性]次の主張。\end{theorem}
\begin{lemma}もう一つの補題。\end{lemma}
\begin{proof}[別証]別の証明。\end{proof}
最後の段落。
""", preamble=r"""\usepackage{amsthm}
\newtheoremstyle{ofga}{0.8em}{0.5em}{\normalfont}{}{\bfseries}{．}{0.5em}{}
\theoremstyle{ofga}
\newtheorem{lemma}{補題}
\newtheorem{theorem}[lemma]{定理}
\renewcommand{\proofname}{\textbf{証明}}
""")
    yield Case("named-theorems-again", r"""前の段落。
\begin{lemma}[仮定 $x$]この文字から主張が始まる。\end{lemma}
\begin{example}和文と数式を含める。\end{example}
\begin{lemma}[安定性]次の条件を課す。\end{lemma}
別の段落。
\section{補足}
\begin{example}最後の例。\end{example}
次の段落。
""", "11pt,a4paper", preamble=r"""\usepackage{amsthm}
\newtheoremstyle{jpplain}{.6em}{.6em}{\normalfont}{}{\bfseries}{．}{.5em}{}
\newtheoremstyle{extra}{1.2em}{.4em}{\itshape}{}{\bfseries}{:}{1em}{}
\theoremstyle{jpplain}
\newtheorem{lemma}{補題}
\theoremstyle{extra}
\newtheorem{example}[lemma]{例}
""")
    yield Case("counter-families", r"""\begin{lemma}一つ目。\end{lemma}
\section{初節}
\begin{lemma}二つ目。\end{lemma}
\begin{theorem}大事な内容。\end{theorem}
\begin{note}補足説明。\end{note}
\begin{theorem}別の内容。\end{theorem}
""", preamble=r"""\usepackage{amsthm}
\newtheorem{lemma}{補題}
\newtheorem{theorem}{定理}[section]
\newtheorem*{note}{注}
""")
    yield Case("stealth", STEALTH, preamble=r"\usepackage{tikz}"+"\n")
    yield Case("sloped", SLOPED,
               preamble="\\usepackage{tikz}\n\\usetikzlibrary{arrows.meta,decorations.pathreplacing}\n")
    yield Case("commutative", COMMUTATIVE, preamble=r"\usepackage{tikz-cd}"+"\n")
    yield Case("commutative-wide", COMMUTATIVE.replace("B ", "X_1 + Y_2 + B "), preamble=r"\usepackage{tikz-cd}"+"\n")
    yield Case("grid", GRID)
    yield Case("grid-after-heading", "表の前の本文。\n\\paragraph{表の見出し}\n"
               + GRID + "表の後の本文。\n")
    yield Case("limits-inline", r"""下限の集合は $\{x\mid\inf_{i\in I}a_i<x\}$。

括弧を伸ばす場合は $\left\{x\mid\inf_{i\in I}a_i<x\right\}$。
""", preamble="\\setlength{\\emergencystretch}{1.5em}\n")
    yield Case("grid-array", GRID, preamble=r"\usepackage{array}"+"\n")
    yield Case("grid-gaps", GRID.replace(
        r"行末\\", r"行末\\[2.5mm]").replace(
        r"面積\\", r"面積\\[1pt]"), preamble=r"\usepackage{array}"+"\n")
    # Short off-centre tables exercise caption placement independently
    # of page breaking. The long example uses the default alignment.
    for pos, count in (("c", 85), ("l", 2), ("r", 2)):
        rows = "\n".join(f"長さ{i}" + r" & メートル\\\hline" for i in range(count))
        body = LONGTABLE.replace("@position@", "" if pos == "c" else f"[{pos}]").replace("@rows@", rows)
        yield Case("longtable-" + pos, body, preamble=r"\usepackage{array,longtable}" + "\n")
    yield Case("grid-resized", RESIZED, "11pt", preamble=r"\usepackage{graphicx}"+"\n")
    yield Case("picture", PICTURE)
    yield Case("arrows", ARROWS)
    yield Case("display-pairs", DISPLAY_PAIRS)
    for option in ("10pt", "11pt", "12pt", "11pt,nomag*", "12pt,nomag*", "10pt,b5paper"):
        suffix = option.replace(",", "-").replace("*", "s")
        yield Case("title-" + suffix, TITLE + BODY, option, tolerance=0.3)
        yield Case("body-" + suffix, BODY.split("\n", 1)[1], option, tolerance=0.3)
    for cls in ("jsreport", "jsbook"):
        yield Case(cls, BOOK, "11pt,nomag*", cls, tolerance=0.3)
        yield Case(cls + "-chapter", CHAPTER + HEADINGS, cls=cls)
        yield Case(cls + "-columns", CHAPTER + HEADINGS, "twocolumn", cls)
    yield Case("quotes", QUOTATIONS)
    yield Case("quotes-columns", QUOTATIONS, "twocolumn")
    yield Case("lecture-references", LECTURE_REFS, "11pt,nomag*,a4paper",
               preamble=VERTICAL_PREAMBLE + r"\usepackage[hidelinks]{hyperref}" + "\n")
    yield Case("lecture-cover", LECTURE_COVER, "10pt,a4paper",
               preamble=VERTICAL_PREAMBLE + r"""\usepackage{xcolor}
\definecolor{ink}{RGB}{18,52,81}
\usepackage[hidelinks]{hyperref}
""")
    yield Case("math-alphabets", MATH_ALPHABETS, preamble="\\usepackage{mathrsfs}\n")
    yield Case("text-spaces", "語の間隔。\n\n" + r"a\,b\:c\;d\enspace e\quad f\qquad g" + "\n")
    yield Case("roman-quotes", r"""約物の比較。

\noindent He wrote ``one word,'' and ``two words.'' End. 終

\noindent Page 2--5. A---B. The \textquoteleft{}single\textquoteright{} mark. 次
""")
    # Natural width 472pt, measure 406.86pt. Even removing all the
    # space on only one side of each plus cannot make this line fit.
    tight = "前の行。\n\\[\n" + "+".join(["x"] * 27) + "\n\\]\n後の行。\n"
    yield Case("tight-display", tight, "11pt")
    # The lemma shares the theorem counter, including cleveref's family.
    # The number stays live after editing; names never come from label IDs.
    smart = r"""\usepackage{amsmath,amsthm}
\usepackage[hidelinks]{hyperref}
\usepackage{cleveref}
\newtheorem{theorem}{定理}[section]
\newtheorem{lemma}[theorem]{補題}
\crefname{theorem}{定理}{定理}
\Crefname{theorem}{定理}{定理}
\crefname{lemma}{補題}{補題}
\Crefname{lemma}{補題}{補題}
\crefname{section}{節}{節}
\Crefname{section}{節}{節}
\crefname{equation}{式}{式}
\Crefname{equation}{式}{式}
"""
    body = r"""\section{主張}\label{sec:first}
先に\Cref{lem:aux}と\Cref{thm:main}を使う。
\begin{lemma}\label{lem:aux}
補助的な結果。
\end{lemma}
\begin{theorem}\label{thm:main}
主結果。
\begin{equation}\label{eq:test}
  x=1
\end{equation}
\end{theorem}
\Cref{sec:first}と\Cref{eq:test}から従う。式\eqref{eq:test}も残す。
"""
    yield Case("typed-refs", body, "11pt", preamble=smart)
    yield Case("typed-refs-linked", body, "11pt", preamble=smart.replace(
        r"\usepackage{cleveref}", r"\usepackage[nameinlink,noabbrev]{cleveref}"))
    many = body + r"""
\begin{theorem}\label{thm:last}
最後の定理。
\end{theorem}
\Cref{thm:main,lem:aux}。

\Cref{thm:main,lem:aux,thm:last}。

\Cref{thm:main,sec:first,eq:test,lem:aux}。

\cref{thm:last,lem:aux,eq:test}。

\begin{equation}\label{eq:second} y=2 \end{equation}
\begin{equation}\label{eq:last} z=3 \end{equation}
\Cref{eq:test,eq:second,eq:last}。
"""
    yield Case("typed-refs-many", many, "11pt", preamble=smart)
    yield Case("typed-refs-nosort", many, "11pt", preamble=smart.replace(
        r"\usepackage{cleveref}", r"\usepackage[nosort]{cleveref}"))
    # The only flexible gaps here are inside the parentheses.
    inner = "括弧の内側。\n\\[\n" + "(x+x+x)" * 9 + "\n\\]\n次の行。\n"
    yield Case("tight-groups", inner, "11pt")
    yield Case("inline-groups", r"""各添字 $ (0 \le j \le J) $ と整数 $ (1 \le k \le K) $ に対して，あらかじめ対応する二つの数を選び，それらの差を順に調べる。
""", "11pt")
    yield Case("inline-operators", INLINE_OPERATORS, "11pt", "jsbook")
    yield Case("vertical-display", VERTICAL_FLOW, "11pt,nomag*,a4paper",
               preamble=VERTICAL_PREAMBLE)
    yield Case("table-centers", PAIRED_TABLES, "11pt,a4paper,openany", "jsbook",
               preamble=INDEX_ENTRIES)
    yield Case("table-sections", TABLE_SECTIONS, "11pt,a4paper,openany", "jsbook",
               preamble=r"""\usepackage[margin=24mm]{geometry}
\usepackage{booktabs,longtable}
""")
    codes = (TABLE_SECTIONS.replace("最初の対応", r"\texttt{notes/short-table.tex}")
             .replace("続きの対応", r"\texttt{notes/second-table.tex}")
             .replace("前提 &", r"\texttt{\small sec:setup} &")
             .replace("最初の結果 &", r"\texttt{\small sec:long-result-id} &")
             .replace("二番目の結果 &", r"\texttt{\small sec:second-id} &"))
    yield Case("table-literals", codes, "11pt,a4paper,openany", "jsbook",
               preamble=r"""\usepackage[margin=24mm]{geometry}
\usepackage{booktabs,longtable}
""")
    # One cut in a long table, several at the end of a table, and a
    # heading followed by a table whose header and first row cannot fit.
    boundaries = (8, 9, 14, 1, 7, 6, 4, 8, 3, 2, 8, 6, 2, 5, 4, 2, 2, 1, 3, 7, 8)
    for name, mode, counts in [
        ("series", "", (42, 1, 7, 6, 4, 3)),
        ("nomag", "nomag*,", (42, 1, 7, 6, 4, 3)),
        ("boundaries", "", boundaries),
        # Two headings have descenders. Using ink bounds instead of the
        # typewriter font's TeX depths moves the last row to the next page.
        ("depth", "", (6, 12, 14)),
    ]:
        series = "資料を分類する。\n" if name in ("series", "nomag") else ""
        for table, count in enumerate(counts, start=1):
            folder = "types" if name == "depth" and table > 1 else "notes"
            series += rf"\subsection*{{\texttt{{{folder}/table-{table}.tex}}}}" + "\n"
            series += r"""\begin{longtable}{@{}p{.5\linewidth}p{.14\linewidth}@{}}
識別子 & 種類\\\midrule\endhead
"""
            for row in range(1, count + 1):
                series += rf"\texttt{{\small tag:{table}-{row}}} & 補題\\" + "\n"
            series += "\\end{longtable}\n"
        yield Case("table-" + name, series + "本文に戻る。\n", f"11pt,a4paper,{mode}openany", "jsbook",
                   preamble="\\usepackage[margin=24mm]{geometry}\n\\usepackage{booktabs,longtable}\n")
    yield Case("opening-alignment", OPENING_ALIGNMENT)
    yield Case("grouped-displays", GROUPED_DISPLAYS)
    # TeX has no feasible first pass and hyphenates "functions".
    yield Case("inline-hyphenation", r"""英語と数式。

The uniform bound for $x=y$ follows from the elementary inequality for continuous
functions. The same argument works on the boundary.

続き。
""", "11pt", preamble=r"\usepackage{amsmath,amssymb}"+"\n")
    # The first pass takes the binary penalty after the minus inside
    # the norm. Its final subscript stays with the closing double bar.
    yield Case("inline-norm", r"""式の改行。

The two estimates give the first inequality for the distance between measures
$d_n=\frac12\|\sigma_{a,i,n}-\rho_{a,i}\|_1 \leq e_n$ for every index.

続き。
""", "11pt", preamble=r"\usepackage{amsmath,amssymb}"+"\n")
    # A tight first pass can require a break after '=', even though the
    # relation penalty is higher than the cost of a much looser line.
    yield Case("inline-pass", r"""いま与えられた数列のすべての項を二倍して得られる数列について最初の六項の和$S(6)=a_1+a_2+a_3+a_4+a_5+a_6$を考える．ここで各項はすべて正の整数であるとする．
""", "11pt", preamble=r"\usepackage{amsmath,amssymb}"+"\n", tolerance=0.05)
    yield Case("justified-inline", JUSTIFIED_INLINE, "10pt,a4paper",
               preamble="\\usepackage[dvipdfm,margin=22mm]{geometry}\n")
    for size in ("footnotesize", "small", "large", "Large", "LARGE", "Huge"):
        yield Case("display-size-" + size, DISPLAY_SIZE.replace("SIZE", size),
                   preamble="\\usepackage[dvipdfm,margin=20mm]{geometry}\n")
    for factor in ("0.93", "1", "1.06"):
        yield Case(f"proof-flow-{factor}", PROOF_FLOW, "10pt,a4paper", tolerance=0.1,
                   preamble=r"\usepackage[dvipdfm,margin=20mm]{geometry}" + "\n"
                            + PROOF_PREAMBLE.replace("STRETCH", factor))
    yield Case("inline", INLINE, tolerance=0.03)
    yield Case("fences", FENCES)
    yield Case("fence-scripts", r"""添字に合わせて普通の括弧を伸ばさない。
\[
 H_{k+1}^\lambda(x)=xH_k^\lambda(x)-(H_k^\lambda)'(x)
\]
ここで $\psi_k=H_k^\lambda/\lVert H_k^\lambda\rVert_{L^2}$ とする。
前の分数は次の括弧の高さに影響しない。
\[
 \frac{1}{2}(H_k^\lambda)+\left[\left(\frac{x}{y}\right)\right]
\]
縦に積んだ分数の括弧は外側も伸ばす。
""", preamble=r"\usepackage{amsmath}")
    yield Case("math-styles", STYLES, tolerance=0.2)
    yield Case("math-accents", r"""添字を同じ文字につける。
\[
 \pb^j h = \partial_b^j h
\]
上の記号を比べる。
\[
 \check V_{F_a}+\dot p+\ddot x+\dddot y+\ddddot z+\breve t+\acute a+\grave b+\mathring{B}
\]
次の行にも注意する。
""", preamble=r"""\usepackage{amsmath,amssymb}
\newcommand{\pb}{\partial_b}
""")
    yield Case("references", REFERENCES, tolerance=0.09)
    sizes = "tiny scriptsize footnotesize small normalsize large Large LARGE huge Huge HUGE"
    yield Case("sizes", "".join(f"\\{n} {label}は大きさの確認。英字 ABC。\n\n"
                               for n, label in zip(sizes.split(), "極脚注小通大拡特巨最超", strict=True)))
    digits = "零一二三四五六七八九"
    long = "".join("第" + "".join(digits[int(c)] for c in str(i)) + "段落の本体。\n\n"
                   for i in range(180))
    yield Case("early-summary", ABSTRACT + TITLE + HEADINGS, "11pt", tolerance=0.3)
    yield Case("jsbook-summary-new", "前置きの文章。\n" + ABSTRACT + "\n改めて記す。\n",
               "11pt,openany", "jsbook", tolerance=.3)
    for cls in ("jsbook", "ltjsbook"):
        engine = "lualatex" if cls.startswith("lt") else "uplatex"
        yield Case(cls + "-summary", "前置きの文章。\n" + ABSTRACT + "解説を始める。\n",
                   "11pt,openany", cls, engine, .3)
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
    # LuaTeX-ja uses the Roman section sign, including at the boundary
    # with a Japanese character. The Japanese face consumes a full square.
    yield Case("section-mark", r"""
本文の §2、§3 を参照。続きは§4に示す。

{\small\noindent 手法文献：Alpha・Bravo・Gamma・Delta (2015 v1) / 同文献の該当ページ：v1 §2、式(3)、PDF p.3。\par}
""", "11pt", "ltjsarticle", "lualatex", .04, r"\usepackage[margin=24mm]{geometry}" + "\n")
    # With paragraph spacing the caption package still uses zero parskip.
    # The medium and small skips supply enough stretch to allow the code
    # to start on the first page after a conditional space request.
    caption = r"""\usepackage[margin=24mm]{geometry}
\usepackage{listings,hyperref,caption,needspace}
\setlength{\parskip}{5pt}
\renewcommand{\lstlistingname}{コード}
\lstset{basicstyle=\ttfamily\footnotesize,columns=fullflexible,
  breaklines=true,keepspaces=true,frame=tlr}
"""
    intro = "\n\n".join("\\\\\n".join(["説明の行。"] * n) for n in (3, 2, 5))
    lines = "\n".join(f"value = {i}" for i in range(70))
    # A short caption is centred. A longer one uses the full line length.
    # A fixed image contributes fractional points and the caption starts
    # with a fresh parskip even inside a manuscript with spaced paragraphs.
    for point, parskip in ((10, 0), (11, 5), (12, 6)):
        yield Case(f"plain-caption-{point}", r"""
段落の前半。

\begin{figure}[H]\centering
\includegraphics[width=0.38\linewidth]{block.pdf}
\caption*{短い説明}
\end{figure}

本文に戻る。
\begin{figure}[H]\centering
\includegraphics[width=0.38\linewidth]{block.pdf}
\caption*{\textbf{長い説明。}""" + "画像の見方を説明する。" * 12 + r"""{\small 縦と横の距離。}}
\end{figure}

さらに詳しく。
""", f"{point}pt,a4paper", "ltjsarticle", "lualatex", .06, r"""
\usepackage[margin=23mm]{geometry}
\usepackage{graphicx,float,caption}
""" + rf"\setlength{{\parskip}}{{{parskip}pt}}" + "\n")
    # Numbered captions keep their counters and links. caption.sty
    # replaces the class's smaller type and full-width separator.
    for point in (10, 11, 12):
        yield Case(f"plain-caption-numbered-{point}", r"""
\setcounter{figure}{25}
本文を始める。

\begin{figure}[H]\centering
\includegraphics[width=0.38\linewidth]{block.pdf}
\caption{短い説明}\label{fig:a}
\end{figure}

\addtocounter{figure}{-3}
続く本文。
\begin{figure}[H]\centering
\includegraphics[width=0.38\linewidth]{block.pdf}
\caption{""" + "二枚目の図を説明する。" * 11 + r"""}\label{fig:b}
\end{figure}

最後の文。
""", f"{point}pt,a4paper", "ltjsarticle", "lualatex", .06, r"""
\usepackage[margin=23mm]{geometry}
\usepackage{graphicx,float,caption}
\setlength{\parskip}{5pt}
""")
    # At the three boundaries the caption fits, only its text would fit
    # without the bottom skip, or a naive break splits it across two pages.
    for count in (29, 30, 32):
        yield Case(f"plain-caption-break-{count}", "\\\\\n".join(["直前の行。"]*count) + r"""

\begin{figure}[H]\centering
\includegraphics[width=0.42\linewidth]{block.pdf}
\caption*{\textbf{長い説明。}""" + "画像の見方を説明する。" * 12 + r"""{\small 縦と横の距離。}}
\end{figure}

続きの説明。
""", "11pt,a4paper", "ltjsarticle", "lualatex", .06, r"""
\usepackage[margin=23mm]{geometry}
\usepackage{graphicx,float,caption}
\setlength{\parskip}{5pt}
""")
    # Adjacent local headings leave \@nobreak set. Only the first
    # before-skip can stretch. A point label between them makes no line.
    def paragraphs(counts):
        return "\n\n".join("\\\\\n".join(["本文の行。"] * n) for n in counts)
    # The insertion skip is charged once and costs more than the visible
    # gap to the footnote rule. The last paragraph belongs on sheet two.
    yield Case("footnote-reserve",
               r"本文の注\footnote{脚注の行。}。" + "\\\\\n" + paragraphs((37, 1)),
               "11pt", "ltjsarticle", "lualatex", .04, caption)
    for pt in ("10", "11", "12"):
        yield Case("footnote-marks-" + pt, r"""
最初の注\footnote{脚注の例。}。

別の注\footnote[12]{指定した番号。}と続き\footnote{次の脚注。}。
""", pt + "pt", "ltjsarticle", "lualatex", .04, caption)
    local_heads = r"""
\usepackage[margin=24mm]{geometry}
\usepackage{bookmark,needspace}
\setlength{\parskip}{5pt}
\makeatletter
\newcommand{\unithead}[2]{%
  \par\needspace{6\baselineskip}%
  \@startsection{unithead}{#1}{\z@}%
    {2ex plus .5ex minus .2ex}{.8ex}{\normalfont\large\bfseries}*{#2}%
  \bookmark[level=#1,depth=8,dest=\@currentHref]{#2}%
}
\newcommand{\topichead}[2]{%
  \par\needspace{4\baselineskip}%
  \@startsection{topichead}{#1}{\z@}%
    {1.6ex plus .4ex minus .2ex}{.5ex}{\normalfont\normalsize\bfseries}*{#2}%
  \bookmark[level=#1,depth=8,dest=\@currentHref]{#2}%
}
\makeatother
"""
    yield Case("topic-break", paragraphs((3, 1, 5, 1, 4, 1, 1)) + "\n\n" +
               r"\paragraph{要点}" + paragraphs((4,)) + r"""

\unithead{2}{最初の見出し}\label{unit:a}
\phantomsection\label{point:a}
\topichead{3}{次の見出し}\label{unit:b}
""" + paragraphs((3, 1, 3, 1, 2, 1, 3, 2)),
               "11pt", "ltjsarticle", "lualatex", .03, local_heads)
    # A deep box forces lineskip before the zero-height box inserted
    # by the class. The skip is independent of the next title font.
    for name, title in (("topic", r"\topichead{3}{小見出し}"),
                        ("unit", r"\unithead{2}{見出し}"),
                        ("section", r"\section{節の先頭}")):
        yield Case("boxed-" + name, r"""
\noindent\begin{minipage}{\linewidth}
""" + paragraphs((2, 3, 2)) + r"""
\end{minipage}
""" + title + "\n次の段落。\n", "11pt", "ltjsarticle", "lualatex", .04, local_heads)
    yield Case("outline-counters", r"""
\section{序章}
\setcounter{section}{3}
\section{埋め込み}
\setcounter{subsection}{1}
\subsection{解析}
\setcounter{subsubsection}{2}
\subsubsection{整列法}\label{sec:align}
資料は第\ref{sec:align}節を参照。
\begingroup
\renewcommand{\paragraph}[1]{}
\paragraph{表示しない}資料を読む。
\endgroup

\paragraph{補足}本文。
\addtocounter{subsection}{2}
\subsection{比較}
\subsubsection{詳細}
この節は最初から始める。
""", "11pt", "ltjsarticle", "lualatex", 0.06, r"""
\usepackage{bookmark}
\hypersetup{bookmarksdepth=5,bookmarksnumbered=true}
\setcounter{section}{-1}
""")
    yield Case("outline-depth", r"""
\pdfbookmark[0]{導入}{guide}
\section{最初の節}
はじめに。
\paragraph[実験]{実験と資料}本文の段落。
\subparagraph{手順}別の段落。
\paragraph*{追加}番号のない見出し。
\newpage
\pdfbookmark[1]{補足}{extra}
見出しを付けない補足。
""", "11pt", "ltjsarticle", "lualatex", 0.06, r"""
\usepackage{bookmark}
\hypersetup{bookmarksdepth=5}
""")
    # A new paragraph in a list is separated by parsep. In particular,
    # a paragraph after an item label must not restore the outer parskip.
    yield Case("list-continue", r"""
開始。
\begin{enumerate}
\item 最初の項目。
\par\noindent 一つめの補足。
\par\noindent 二つめの補足。
\item 次の項目。
\par\noindent 最後の補足。
\end{enumerate}
続き。
""", "11pt", "ltjsarticle", "lualatex", .04, r"\setlength{\parskip}{5pt}" + "\n")
    # The class's default caption differs from the caption package.
    # A fixed box ending in a listing must include its bottom rule and skip.
    for points in (10, 11, 12):
        yield Case(f"listing-default-{points}", r"""
\noindent 前の段落。
\begin{lstlisting}[language=Python,frame=single,caption={計算例}]
value = 1
value = 2
\end{lstlisting}
後の説明。

\noindent\begin{minipage}{\linewidth}
\begin{lstlisting}[language=Python,frame=single,caption={次の例}]
value = 3
value = 4
\end{lstlisting}
\end{minipage}

外の段落。
""", f"{points}pt", "ltjsarticle", "lualatex", .04,
                   caption.replace("hyperref,caption,needspace", "hyperref,needspace"))
    for name, limit in (("omit", "0"), ("one", "1"), ("source", "*1")):
        yield Case("listing-empty-" + name, r"""
空行を挟む例。
\begin{lstlisting}[language=Python,numbers=left,firstnumber=18,emptylines=""" + limit + r"""]
value = 1


value = 2

value = 3
\end{lstlisting}
続く本文。
""", "11pt", "ltjsarticle", "lualatex", 0.02, caption)
    # A listing at the very start of a minipage retains its vertical
    # skip. The first code line may also carry an invisible anchor.
    for frame in ("single", "none"):
        yield Case("listing-first-" + frame, r"""
\noindent 前の段落。
\par\noindent\begin{minipage}{\linewidth}
\phantomsection\label{code:first}
\begin{lstlisting}[language=Python,frame=""" + frame + r"""]
value = 1
value = 2
value = 3
\end{lstlisting}
\noindent 後の説明。
\end{minipage}

外の段落。
""", "11pt", "ltjsarticle", "lualatex", 0.02, caption)
    # The frame glue is part of the minipage even without a preceding
    # baseline. A shift at the top can push the final line to a new sheet.
    for points in (10, 11, 12):
        yield Case("listing-top-" + str(points), r"""
\noindent\begin{minipage}{\linewidth}
\phantomsection\label{code:top}
\begin{lstlisting}[language=Python,frame=single]
value = 1
value = 2
value = 3
\end{lstlisting}
\par\nopagebreak[4]\phantomsection\label{code:end}
\noindent\begin{minipage}{\linewidth}
{\small\textbf{直上のコード：}計算の結果。\par}
\end{minipage}\end{minipage}

外の段落。
""", f"{points}pt", "ltjsarticle", "lualatex", 0.02, caption)
    # The requested height uses the body size at the request. Switching
    # to small print immediately afterwards does not reduce seven lines.
    yield Case("space-before-size", "\\\\\n".join(["説明の行。"] * 34) + r"""

\needspace{7\baselineskip}
{\small\noindent 小さな補足。\par}
次の段落。
""", "11pt", "ltjsarticle", "lualatex", .04, caption)
    # The run-in title waits for the first text. Neither a page request
    # nor a named destination or a font declaration starts a paragraph.
    yield Case("anchor-indent", r"""
\noindent 字下げのない書き出し。

普通の段落。
\par\phantomsection\label{first}\label{alias}\noindent\textbf{要点。}次の行。

\phantomsection\label{second}
\noindent ここも字下げしない。

\phantomsection\label{third}ここは通常の段落。
段落の途中に\phantomsection\label{fourth}\noindent 置いた指示。
""", "11pt", "ltjsarticle", "lualatex", .04, caption)
    yield Case("runin-pending", r"""
最初の本文。

\paragraph{小見出し}
\needspace{7\baselineskip}
\phantomsection\label{pending}
{\small\noindent 続く補足の本文。\par}

次の段落。
""", "11pt", "ltjsarticle", "lualatex", .04, caption)
    # In LuaTeX-ja the end of a group does not hide an immediately
    # preceding Japanese glyph from the input callback. A literal space
    # on the same line, a blank line and a Latin ending stay distinct.
    yield Case("grouped-endline", r"""
\textbf{手順。}
  \nolinkurl{foo_bar}を調べる。

\textbf{手順。} \nolinkurl{foo_bar}を調べる。

{\textbf{手順。}}
  次の項目。

\textbf{Note}
  次の項目。

\textbf{末尾。}

この行は別段落。
""", "11pt", "ltjsarticle", "lualatex", .04, caption)
    yield Case("grouped-justified", r"""
\textbf{計算の手順。}
\nolinkurl{sample_points}の入力、\texttt{A}は標本の座標、\texttt{n}は標本数、\texttt{seed}は乱数列を決める整数である。次の関数は各行の和を記録する。最後に、途中で得られた値の比較を行う。

前段の計算。Sample と標本。「集計の条件」を定める。すべての行で合計を求め、結果の一致を確かめる。補足。
""", "11pt", "ltjsarticle", "lualatex", .04, caption)
    # url.sty can break after /, but by default not after the hyphen.
    # Its empty subscript there also affects the justified line width.
    yield Case("path-break", r"""
\textbf{計算例。}
\nolinkurl{sample_points}の入力を一行ずつ読み取る。途中で読み込んだ座標を標本ごとに保存し、毎回同じ計算を繰り返すために用いた初期条件も記録する。保存先は\nolinkurl{examples/reading-notes/dataset/configuration.py}を参照。
""", "11pt", "ltjsarticle", "lualatex", .04, caption)
    yield Case("listing-reserve", intro + r"""
\needspace{8\baselineskip}
\phantomsection\label{lst:begin}
\begin{lstlisting}[language=Python,caption={手順}]
""" + lines + r"""
\end{lstlisting}
終わり。
""", "11pt", "ltjsarticle", "lualatex", 0.02, caption)
    # Top rule at the start of the sheet and a paragraph containing one
    # minipage between two listings. Internal parskip is zero. The outer
    # paragraph keeps its 5pt and both listings supply flexible glue.
    yield Case("listing-box", r"""
\begin{lstlisting}[language=Python]
""" + "\n".join(f"value = {i}" for i in range(10)) + r"""
\end{lstlisting}

\noindent\begin{minipage}{\linewidth}
  \noindent 手順の補足。

  \noindent 中間の説明。

  \noindent 最後の行。
\end{minipage}

\needspace{8\baselineskip}
\begin{lstlisting}[language=Python,caption={続きの手順}]
""" + "\n".join(f"value = {i}" for i in range(10, 70)) + r"""
\end{lstlisting}
終わり。
""", "11pt", "ltjsarticle", "lualatex", 0.06, caption)
    for suffix, cls, engine in (("lua", "ltjsarticle", "lualatex"), ("up", "jsarticle", "uplatex")):
        yield Case("steps-" + suffix, STEP_BODY, "10pt", cls, engine, 0.05, STEPS)
        yield Case("punctuation-" + suffix, PUNCT, "10pt", cls, engine, 0.05)
        for points in ("10", "11", "12"):
            yield Case("nested-" + suffix + points, MULTI, points + "pt", cls, engine, 0.05)
    yield Case("point-size-lua", POINTS, "10pt", "ltjsarticle", "lualatex", 0.05, TYPER)
    yield Case("point-size-up", POINTS, "10pt", "jsarticle", "uplatex", 0.05, TYPER)
    yield Case("formula-index", FORMULAS, "10pt", "ltjsarticle", "lualatex", 0.1, INDEX_MACROS)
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
        # geometry reads bare papersize as an option missing its value.
        prefix = "uplatex,dvipdfmx,"
        if "{geometry}" not in case.preamble:
            prefix += "papersize,"
        driver = "\\usepackage[haranoaji,noalphabet]{pxchfon}\n"
    text = (f"\\documentclass[{prefix}{case.options}]{{{case.cls}}}\n"
            + driver + case.preamble + HEADER + "\\begin{document}\n" + case.body + "\\end{document}\n")
    if case.name == "plain-caption-numbered-11":
        text = text.replace(case.body, "\\input{figures}\n")
    if case.name.startswith("undated-"):
        text = text.replace("春の研究会", "")
        if case.name.endswith("-both"):
            text = text.replace("山田太郎", "")
    if case.name.startswith("book-parts"):
        text = text.replace("山田太郎", "").replace("解析と確率論", r"解析と確率論\\[0.5em]\large 曲率と空間")
        text = text.replace("春の研究会", r"春の研究会\\四月")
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


def symbol_origins(page, value="=", min_size=9):
    for b in page.get_text("rawdict")["blocks"]:
        for line in b.get("lines", ()):
            for span in line["spans"]:
                for ch in span["chars"]:
                    if unicodedata.normalize("NFKC", ch["c"]) == value and span["size"] > min_size:
                        yield ch["origin"]


def check_word_break(a, b):
    x, y = next(symbol_origins(a, "-"))
    # The PDF can paint the extra hyphen without assigning any bytes
    # from the editable source to it. Check the ink in the TeX cell.
    box = pymupdf.Rect(x + .6, y - 4., x + 3.4, y - 1.)
    for page in (a, b):
        ink = page.get_pixmap(clip=box, matrix=pymupdf.Matrix(6, 6),
                              colorspace=pymupdf.csGRAY)
        if min(ink.samples, default=255) > 80:
            raise ValueError("missing discretionary hyphen in functions")
    for char in ("=", "t"):
        ref, new = (min(symbol_origins(page, char)) for page in (a, b))
        if max(abs(u-v) for u, v in zip(ref, new, strict=True)) > .03:
            raise ValueError(f"line with word break moved at {char}: {ref} → {new}")


def check_norm_break(a, b, tolerance=.02):
    # The minus must stay on the first line. The right bar and its
    # subscript follow on the next line, before the inequality.
    def points(page):
        equal, = symbol_origins(page, "=")
        minus, = symbol_origins(page, "−")
        leq, = symbol_origins(page, "≤")
        sub, = (pt for pt in symbol_origins(page, "1", min_size=0)
                if leq[1] < pt[1] < leq[1] + 4 and pt[0] < leq[0])
        return equal, minus, sub, leq

    expected, actual = points(a), points(b)
    if abs(expected[0][1] - expected[1][1]) > .01 or expected[3][1] - expected[1][1] < 10:
        raise ValueError(f"fixture did not split the norm: {expected}")
    if any(abs(x-y) > tolerance for p, q in zip(expected, actual, strict=True)
           for x, y in zip(p, q, strict=True)):
        raise ValueError(f"norm, subscript or inequality moved: {expected} → {actual}")


def ink_rules(page, *, proof=False):
    """Dvipdfmx strokes and Yumark's filled rules have the same ink bounds."""
    for item in page.get_drawings():
        rect = item["rect"]
        if proof and (rect.x0 < page.rect.width * 0.8 or max(rect.width, rect.height) > 10):
            continue
        x0, y0, x1, y1 = rect
        if item["type"] == "s":
            half = item["width"] / 2
            if rect.width == 0:
                x0, x1 = x0 - half, x1 + half
            else:
                y0, y1 = y0 - half, y1 + half
        yield x0, y0, x1, y1


def head_rule(a, b):
    def bounds(page):
        rules = [xy for xy in ink_rules(page) if xy[2] - xy[0] > page.rect.width / 2]
        if len(rules) != 1:
            raise ValueError(f"expected one running head rule, got {rules}")
        return rules[0]
    left, right = bounds(a), bounds(b)
    error = max(abs(x - y) for x, y in zip(left, right))
    if error > 0.03 or abs((left[3] - left[1]) - (right[3] - right[1])) > 0.002:
        raise ValueError(f"header rule ink {left} → {right}")
    return error


TABLE_LITERALS = {"table-literals", "table-series", "table-nomag", "table-boundaries", "table-depth"}


def check_roman_marks(a, b, tolerance, expected="“”“”–—‘’", max_size=100):
    def marks(page):
        return [(ch["c"], *ch["origin"], span["size"])
                for block in page.get_text("rawdict")["blocks"]
                for line in block.get("lines", [])
                for span in line["spans"] for ch in span["chars"]
                if ch["c"] in expected and span["size"] < max_size]

    original = marks(a)
    assert "".join(p[0] for p in original) == expected, original
    for before, after in zip(original, marks(b), strict=True):
        if before[0] != after[0] or max(abs(x-y) for x, y in zip(before[1:], after[1:])) > tolerance:
            raise ValueError(f"Roman mark moved: {before} -> {after}")


def check_book_headers(a, b):
    def folio(page):
        number = str(page.number + 1)
        return next(s["origin"] for block in page.get_text("dict")["blocks"]
                    for line in block.get("lines", []) for s in line["spans"]
                    if s["text"].strip() == number and ("CMBX" in s["font"] or "Bold" in s["font"]))
    left, right = folio(a), folio(b)
    if max(abs(x - y) for x, y in zip(left, right)) > 0.03:
        raise ValueError(f"folio {left} → {right}")
    if a.number:
        head_rule(a, b)


def check_runin_fonts(page):
    spans = [s for b in page.get_text("dict")["blocks"] for ln in b.get("lines", []) for s in ln["spans"]]
    for text, fonts in [("と距離", ("Gothic",)), ("Measure", ("CMSS", "Sans")),
                        ("本文の最初", ("Mincho", "Ryumin"))]:
        if not any(text in s["text"] and any(f in s["font"] for f in fonts) for s in spans):
            raise ValueError(f"unexpected run-in heading font for {text}")


def check_link_colors(a, b):
    def colored(page):
        fields = {}
        for block in page.get_text("dict", flags=pymupdf.TEXTFLAGS_TEXT)["blocks"]:
            for line in block.get("lines", ()):
                for span in line["spans"]:
                    if span["color"]:
                        key = f'{span["color"]:06x}'
                        fields[key] = fields.get(key, "") + "".join(span["text"].split())
        return fields

    left, right = colored(a), colored(b)
    if left != right:
        raise ValueError(f"page {a.number + 1} link colors {left} → {right}")
    if b.number == 0 and any(link["from"].width > 160 for link in b.get_links()):
        raise ValueError("the contents link includes the dot leaders")


def check_table_literals(a, b):
    def codes(page):
        for block in page.get_text("dict", flags=pymupdf.TEXTFLAGS_TEXT)["blocks"]:
            for line in block.get("lines", ()):
                for span in line["spans"]:
                    if "CMTT" in span["font"] or "LMMono" in span["font"]:
                        yield span["text"].strip(), *span["origin"], span["size"]

    source, target = list(codes(a)), list(codes(b))
    if not source or [s[0] for s in source] != [t[0] for t in target]:
        raise ValueError(f"page {a.number + 1} changed typewriter text")
    for s, t in zip(source, target, strict=True):
        if any(abs(x - y) > 0.05 for x, y in zip(s[1:], t[1:])):
            raise ValueError(f"table literal moved: {s} → {t}")


def check_listing_rows(tex, yu, counts):
    def rows(page):
        lines = (line["spans"] for block in page.get_text("dict", flags=pymupdf.TEXTFLAGS_TEXT)["blocks"]
                 for line in block["lines"])
        return [("".join(s["text"] for s in spans), *spans[0]["origin"])
                for spans in lines if spans and spans[0]["text"].startswith("value")]
    if len(tex) != 2:
        raise ValueError(f"expected a two-page listing, got {len(tex)}")
    for n, (a, b) in enumerate(zip(tex, yu, strict=True)):
        src, dst = rows(a), rows(b)
        if len(src) != counts[n] or len(dst) != len(src):
            raise ValueError(f"listing page {n+1}: {len(src)} lines → {len(dst)}")
        for (v, x, y), (w, u, z) in zip(src, dst):
            if v != w or abs(x-u) > .02 or abs(y-z) > .1:
                raise ValueError(f"listing position: {v} ({x}, {y}) → {w} ({u}, {z})")


def compare(case, path):
    with pymupdf.open(path / "main.pdf") as tex, pymupdf.open(path / "out/main.pdf") as yu:
        if len(tex) != len(yu):
            raise ValueError(f"page count {len(tex)} → {len(yu)}")
        if case.name in ("listing-reserve", "listing-box"):
            check_listing_rows(tex, yu, (41, 29) if case.name == "listing-reserve" else (51, 19))
        if case.name.startswith("listing-empty-"):
            def numbered_rows(page):
                rows = {}
                for block in page.get_text("dict", flags=0)["blocks"]:
                    for line in block.get("lines", []):
                        for s in line["spans"]:
                            token = s["text"].strip().split(" ", 1)[0]
                            if token == "value" or token.isdecimal() and int(token) >= 18:
                                rows.setdefault(round(s["origin"][1]), []).append(token)
                return sorted((y, "".join(sorted(tokens))) for y, tokens in rows.items())
            src, dst = numbered_rows(tex[0]), numbered_rows(yu[0])
            if not src or src != dst:
                raise ValueError(f"blank listing lines: {src} → {dst}")
            fence = (path / "out/main.yu").read_text(encoding="utf8")
            if "value = 1\n\n\nvalue = 2\n\nvalue = 3\n" not in fence:
                raise ValueError("a display setting changed the source program")
        if case.name == "topic-break":
            for doc in (tex, yu):
                if len(doc) != 2 or "最初の見出し" not in doc[1].get_text():
                    raise ValueError("adjacent headings must start the second page")
        if case.name.startswith("outline-"):
            src, dst = tex.get_toc(), yu.get_toc()
            expected = 7 if case.name == "outline-counters" else 5
            if len(src) != expected or src != dst:
                raise ValueError(f"outline entries: {src} → {dst}")
        errors = []
        for i, (a, b) in enumerate(zip(tex, yu, strict=True), 1):
            if max(abs(x-y) for x, y in zip(a.rect, b.rect)) > 0.05:
                raise ValueError(f"page {i} size {a.rect} → {b.rect}")
            left, right = list(glyphs(a)), list(glyphs(b))
            if [c[0] for c in left] != [c[0] for c in right]:
                raise ValueError(f"page {i} Japanese text differs ({len(left)} → {len(right)})")
            for x, y in zip(left, right):
                errors.append(tuple(abs(u-v) for u, v in zip(x[1:], y[1:])))
            if case.name.startswith("book-header-"):
                check_book_headers(a, b)
            if case.name.startswith("running-"):
                head_rule(a, b)
            if case.name.startswith("typed-refs"):
                # A matching name and number can still link the wrong text.
                def spans(page):
                    return [(link["from"].x0, link["from"].x1) for link in page.get_links()]
                src, dst = spans(a), spans(b)
                if not src or len(src) != len(dst) or any(
                    abs(x - y) > 0.03 for before, after in zip(src, dst)
                    for x, y in zip(before, after)
                ):
                    raise ValueError(f"reference boundaries differ: {src} → {dst}")
            if case.name == "inline-hyphenation":
                check_word_break(a, b)
            if case.name == "inline-norm":
                check_norm_break(a, b)
            if case.name == "inline-pass":
                src, dst = (list(symbol_origins(page)) for page in (a, b))
                if len(src) != 1 or len(dst) != 1 or any(
                    abs(x-y) > 0.05 for x, y in zip(src[0], dst[0])
                ):
                    raise ValueError(f"break after inline relation lost: {src} → {dst}")
            if case.name == "runin-fonts":
                check_runin_fonts(a)
                check_runin_fonts(b)
            if case.name.startswith("plain-caption-"):
                if case.name.startswith("plain-caption-numbered-"):
                    for page in (a, b):
                        text = "".join(page.get_text().split())
                        if any(f"図{n}:" not in text for n in (26, 24)):
                            raise ValueError(f"caption numbering: {text[:90]}")
                def rectangles(page):
                    return [line["rect"] for line in page.get_drawings() if line["fill"] is not None]
                left_boxes, right_boxes = rectangles(a), rectangles(b)
                expected = 2
                if case.name.startswith("plain-caption-break-"):
                    expected = int(i == (1 if case.name.endswith("-29") else 2))
                if len(left_boxes) != expected or len(right_boxes) != expected or any(
                    abs(x - y) > .04 for src, dst in zip(left_boxes, right_boxes)
                    for x, y in zip(src, dst)
                ):
                    raise ValueError(f"image rectangles: {left_boxes} → {right_boxes}")
            if case.name.startswith("link-colors-"):
                check_link_colors(a, b)
            if case.name == "roman-quotes":
                check_roman_marks(a, b, .12)
            if case.name.startswith("footnote-marks-"):
                # Check raised numbers in the body and the matching
                # smaller labels in the footnotes, excluding the folio.
                check_roman_marks(a, b, .04, "*1*12*2" * 2, max_size=9)
            if case.name in TABLE_LITERALS:
                check_table_literals(a, b)
            if case.name.startswith("manual-refs-"):
                # Check the labels as well as both hanging lines. The
                # narrower labels are right aligned to the two-digit one.
                for symbol in ("[]Q" if case.name == "manual-refs-left" else "[]"):
                    src, dst = (list(symbol_origins(page, symbol)) for page in (a, b))
                    # Q is after a whole line break and 24 Latin glyphs.
                    # No sentence space follows a bibliography period.
                    tolerance = 0.2 if symbol == "Q" else 0.035
                    if len(src) != len(dst) or any(
                        abs(x-y) > tolerance for s, t in zip(src, dst, strict=True)
                        for x, y in zip(s, t)
                    ):
                        raise ValueError(f"bibliography {symbol}: {src} → {dst}")
            if case.name == "math-accents":
                # The macro and the literal derivative must have the same
                # attachment points. In particular the lower index sits
                # left of the upper one by the OML italic correction.
                for symbol in ("∂", "j", "b", "h", "="):
                    src, dst = (list(symbol_origins(p, symbol, 0)) for p in (a, b))
                    if len(src) != len(dst) or not src or any(
                        abs(x - y) > 0.025
                        for first, second in zip(src[:2], dst[:2], strict=True)
                        for x, y in zip(first, second)
                    ):
                        raise ValueError(f"script placement of {symbol}: {src} → {dst}")
                marks = b.get_text()
                if any(marks.count(s) != 1 for s in "\u030c\u0307\u0308\u20db\u20dc\u0306\u0301\u0300\u030a"):
                    raise ValueError("missing or duplicated native accent")
            if case.name.startswith("longtable-"):
                # longtable emits two coincident strokes around breakpoints.
                # Require the same painted edges, including both page ends.
                src, dst = list(ink_rules(a)), list(ink_rules(b))
                for edges, others in ((src, dst), (dst, src)):
                    if not edges or any(not any(max(abs(x-y) for x, y in zip(edge, other)) < 0.06
                                                for other in others) for edge in edges):
                        raise ValueError(f"page {i} longtable rule missing or shifted")
                if b.get_text().count("列名") != 1 or ("測定値" in b.get_text()) != (i == 1):
                    raise ValueError(f"page {i} wrong continuation header or caption")
                if i == 1 and sorted(link["page"] for link in b.get_links()) != [0, 0]:
                    raise ValueError("longtable number or page link missing")
            if case.name.startswith("italic-"):
                def designs(page, prefix, suffix):
                    return {name[len(prefix):len(name)-len(suffix)]
                            for block in page.get_text("dict")["blocks"]
                            for line in block.get("lines", ()) for span in line["spans"]
                            for name in [span["font"].split("+")[-1]]
                            if name.startswith(prefix) and name.endswith(suffix)}
                source_faces = designs(a, "CMTI", "")
                converted = designs(b, "LMRoman", "-Italic")
                if not source_faces or source_faces != converted:
                    raise ValueError(f"page {i} italic designs {source_faces} → {converted}")
            if case.name == "italic-math":
                def formula_text(page):
                    return "".join(unicodedata.normalize("NFKC", page.get_text(sort=True)).split())
                if formula_text(a) != formula_text(b):
                    raise ValueError(f"page {i} styled formula text differs")
                draft = (path / "out/main.yu").read_text(encoding="utf-8")
                if r"\literal(" in draft or 'op("X-1")' not in draft:
                    raise ValueError("styled operator was not converted to editable math")
            if case.name == "ja-line-end":
                draft = (path / "out/main.yu").read_text(encoding="utf-8")
                if r"\literal(" in draft or [link["page"] for link in b.get_links()] != [0]:
                    raise ValueError("an endline before a display lost its equation reference")
            if case.name.startswith("book-number-"):
                if "".join(a.get_text(sort=True).split()) != "".join(b.get_text(sort=True).split()):
                    raise ValueError(f"page {i} book section or equation number differs")
                if sorted(link["page"] for link in b.get_links()) != ([0, 0, 0] if i == 1 else [1, 1]):
                    raise ValueError(f"page {i} book reference targets differ")
            if case.name.startswith("appendix-") or case.name == "custom-tags":
                if "".join(a.get_text(sort=True).split()) != "".join(b.get_text(sort=True).split()):
                    raise ValueError(f"page {i} number or heading differs")
                expected = ([0, 0, 0, 0] if case.cls == "jsarticle" else [0, 2, 2, 4]) if i == 1 else []
                if case.name in ("appendix-equations", "custom-tags"):
                    expected = [0, 0]
                if sorted(link["page"] for link in b.get_links()) != expected:
                    raise ValueError(f"page {i} reference targets differ")
            if case.name == "empty-arg":
                source_text = (path / "out/main.yu").read_text(encoding="utf-8")
                if (source_text.count('Family("")') != 2 or "Family(y)=Z" not in source_text
                        or r"\literal(" in source_text):
                    raise ValueError("empty macro arguments were lost or swallowed the next token")
            if case.name == "page-points":
                expected = [[1, 2], [], [1, 3], []]
                if len(yu) != 4 or sorted(link["page"] for link in b.get_links()) != expected[i - 1]:
                    raise ValueError(f"page {i} link destinations differ")
            if case.name.startswith("matter"):
                def compact(page):
                    return "".join(page.get_text().split())
                if compact(a) != compact(b):
                    raise ValueError(f"page {i} folio, title or reference {compact(a)} → {compact(b)}")
                if "前付は" in compact(a):
                    targets = sorted(link.get("page", -1) for link in b.get_links())
                    if targets != [0, i - 1]:
                        raise ValueError(f"page {i} link destinations {targets}")
            proof = case.name == "proof-end" or case.name.startswith("proof-flow-")
            if proof or case.name.startswith("grid"):
                # Four ink rectangles per proof mark. Each grid has four
                # horizontal rules and vertical rules for each of three rows.
                expected = (8 if case.name == "proof-end" else
                            4 * [3, 1, 1, 4][i - 1] if proof else
                            4 + 3 * (7 if case.name == "grid-resized" else 4))
                src = list(ink_rules(a, proof=proof))
                dst = list(ink_rules(b, proof=proof))
                if len(src) != expected or len(dst) != expected:
                    raise ValueError(f"page {i} expected {expected} rules, got {len(src)}, {len(dst)}")
                for rect in src:
                    def delta(candidate):
                        return max(abs(x-y) for x, y in zip(rect, candidate))

                    nearest = min(dst, key=delta)
                    if delta(nearest) > 0.025:
                        raise ValueError(f"page {i} misplaced rule {rect} → {nearest}")
                    dst.remove(nearest)
            checks = {
                "picture": {"f": 3, "x": 1, "y": 1},
                "arrows": {"K": 10},
                "display-pairs": {"X": 8},
                "tight-display": {"x": 27, "+": 26},
                "tight-groups": {"x": 27, "+": 18},
            }
            if case.name == "sloped":
                checks[case.name] = {"P": 1, "Q": 1, "R": 1, "L": 1, "λ": 2}

                def directions(page):
                    return sorted((y, x) for block in page.get_text("dict")["blocks"]
                                  for line in block.get("lines", ())
                                  for x, y in (line["dir"],) if abs(y) > 0.001)

                src, dst = directions(a), directions(b)
                if (len(src) != 2 or len(dst) != 2 or
                        any(abs(x-y) > 0.0005 for p, q in zip(src, dst) for x, y in zip(p, q))):
                    raise ValueError(f"label rotation {src} → {dst}")
            if case.name.startswith("commutative") or case.name == "stealth":
                if case.name == "stealth":
                    checks[case.name] = {"u": 2, "f": 2, "v": 1}
                    # Three frames, two arrows with a filled tip each.
                    segments = 7
                else:
                    checks[case.name] = dict.fromkeys("ABCDfgpqhr⊥⊢", 1)
                    # Six arrows with curved Computer Modern tips. The two
                    # phantom arrows have labels and no visible line.
                    segments = 12
                def strokes(page):
                    return [(*d["rect"], d["width"] or 0) for d in page.get_drawings()]

                expected, actual = strokes(a), strokes(b)
                if len(expected) != segments or len(actual) != segments:
                    raise ValueError("wrong number of arrow shafts or tips")
                for segment in expected:
                    def distance(other):
                        return max(abs(x-y) for x, y in zip(segment, other))

                    near = min(actual, key=distance)
                    if distance(near) > 0.025:
                        raise ValueError(f"arrow position or width {segment} → {near}")
                    actual.remove(near)
            for symbol, count in checks.get(case.name, {}).items():
                src = list(symbol_origins(a, symbol, 0))
                dst = list(symbol_origins(b, symbol, 0))
                if (len(src) != count or len(dst) != count
                        or any(abs(x-y) > 0.03 for p, q in zip(src, dst) for x, y in zip(p, q))):
                    raise ValueError(f"positions of {symbol} {src} → {dst}")
            if case.name == "picture":
                def axes(page):
                    return [(*item["rect"], item["width"]) for item in page.get_drawings()
                            if item["type"] == "s" and len(item["items"]) == 1
                            and max(item["rect"].width, item["rect"].height) > 20]
                src, dst = axes(a), axes(b)
                if (len(src) != 5 or len(dst) != 5
                        or any(abs(x-y) > 0.03 for p, q in zip(src, dst) for x, y in zip(p, q))):
                    raise ValueError(f"line endpoints or widths {src} → {dst}")
                source_text = (path / "out/main.yu").read_text(encoding="utf-8")
                if r"\quadratic(" not in source_text or source_text.count(r"\pin(") != 5:
                    raise ValueError("expected editable curve and labels")
            if case.name == "vertical-display":
                src, dst = list(symbol_origins(a)), list(symbol_origins(b))
                if (len(src) != 5 or len(dst) != len(src)
                        or any(abs(p[1] - q[1]) > 0.06 for p, q in zip(src, dst))):
                    raise ValueError(f"display baselines {src} → {dst}")
                def rule(page):
                    rects = [r for r in page.get_drawings() if r["rect"].width > 400]
                    if len(rects) != 1:
                        raise ValueError("expected one horizontal rule")
                    rect = rects[0]["rect"]
                    return (rect.x0, (rect.y0 + rect.y1) / 2, rect.width,
                            rects[0]["width"] if rect.height == 0 else rect.height)

                if any(abs(u - v) > 0.02 for u, v in zip(rule(a), rule(b))):
                    raise ValueError(f"rule position or size {rule(a)} → {rule(b)}")
            if case.name.startswith("display-size-") or case.name in ("opening-alignment", "grouped-displays"):
                def math_runs(page, target):
                    return [(char["origin"][1], span["size"])
                            for block in page.get_text("rawdict")["blocks"]
                            for line in block.get("lines", []) for span in line["spans"]
                            for char in span["chars"] if char["c"] == target]

                counts = (("=", 2 if i == 1 else 1), ("(", 1 if i == 1 else 0))
                if case.name in ("opening-alignment", "grouped-displays"):
                    counts = (("=", 3),)
                for symbol, expected in counts:
                    src, dst = math_runs(a, symbol), math_runs(b, symbol)
                    if (len(src) != expected or len(dst) != expected
                            or any(abs(u-v) > 0.025 for p, q in zip(src, dst) for u, v in zip(p, q))):
                        raise ValueError(f"page {i} math size or baseline {symbol} {src} → {dst}")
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
            if case.name.startswith("steps-"):
                draft = (path / "out/main.yu").read_text(encoding="utf-8")
                if (draft.count(r"\proofstep:") != 3 or draft.count(r"\medskip()") != 3
                        or 'my proofstep = step_heading(ink=(0,0,128), "Step", "phase")' not in draft
                        or "（条件）]まず" not in draft or r"\number_ref:thm_p_a;" not in draft):
                    raise ValueError("the heading became a separate paragraph or lost its counter")

                def ink(page):
                    return [(unicodedata.normalize("NFKC", ch["c"]), span["color"])
                            for block in page.get_text("rawdict")["blocks"]
                            for line in block.get("lines", ()) for span in line["spans"]
                            for ch in span["chars"] if not ch["c"].isspace()
                            and ch["origin"][1] < page.rect.height * 0.8]

                if ink(a) != ink(b) or ("+", 0x000080) not in ink(a) or ("ま", 0) not in ink(a):
                    raise ValueError("step number, math, or heading/body ink changed")
                for ch in "S123x+y":
                    ref, out = (list(symbol_origins(page, ch)) for page in (a, b))
                    if not ref or len(ref) != len(out) or any(abs(u-v) > 0.05
                            for x, y in zip(sorted(ref), sorted(out)) for u, v in zip(x, y)):
                        raise ValueError(f"step number or formula displaced at {ch}")
            if case.name.startswith("point-size-"):
                draft = (path / "out/main.yu").read_text(encoding="utf-8")
                if (draft.count(r"\fontsize(8.5)") != 2 or r"\fontsize(9.2)" not in draft
                        or r"\fontsize(leading=13.5, 11.0)" not in draft or r"\literal(" in draft):
                    raise ValueError("point size, scoped registration or leading changed")
                for ch in "x+y":
                    src, dst = (list(symbol_origins(page, ch, 7)) for page in (a, b))
                    if len(src) != 1 or len(dst) != 1 or max(
                            abs(u-v) for u, v in zip(src[0], dst[0])) > 0.05:
                        raise ValueError(f"misplaced symbol {ch} in a sized phrase")
            if case.name == "formula-index":
                draft = (path / "out/main.yu").read_text(encoding="utf-8")
                if (draft.count(" = formula_entry(") != 2 or draft.count(r"\shortrow[") != 3
                        or draft.count(r"\symbolrow[") != 3 or r"\literal(" in draft):
                    raise ValueError("a formula index entry was flattened or duplicated")
                src, dst = (list(symbol_origins(p)) for p in (a, b))
                if len(src) != 6 or len(dst) != len(src) or any(
                        abs(x-y) > 0.25 for p, q in zip(src, dst) for x, y in zip(p, q)):
                    raise ValueError(f"formula locations {src} → {dst}")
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
    images = []
    if case.name == "plain-caption-numbered-11":
        (path / "figures.tex").write_text(case.body, encoding="utf8")
    if case.name.startswith("plain-caption-"):
        with pymupdf.open() as graphic:
            page = graphic.new_page(width=240, height=120)
            page.draw_rect(page.rect, color=None, fill=(0, 0, 0))
            graphic.save(path / "block.pdf")
        images.append("--images")
    for _ in range(2 if case.name in ("references", "picture", "page-points", "custom-tags", "label-aliases", "ja-line-end", "lecture-cover", "lecture-references") or case.name.startswith(("formula-", "typed-refs", "matter", "appendix-", "book-number-", "book-parts", "longtable-", "table-", "manual-refs-", "link-colors-", "book-explicit-toc", "outline-", "steps-")) else 1):
        run([case.engine, "-no-shell-escape", "-interaction=nonstopmode", "-halt-on-error",
             "main.tex"], path, env)
    if case.engine == "uplatex":
        run(["dvipdfmx", "-q", "main.dvi"], path, env)
    run([cli, main, "--out", path / "out", "--pdf", "--no-reference", *images], path, env)
    if case.name.startswith("plain-caption-"):
        yu = (path / "out/main.yu").read_text(encoding="utf8")
        expected = int(case.name.startswith("plain-caption-numbered-"))
        if yu.count('captions="colon"') != expected:
            raise ValueError(f"unexpected caption style in {yu[:600]}")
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
