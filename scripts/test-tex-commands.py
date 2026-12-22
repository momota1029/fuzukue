#!/usr/bin/env python3
"""Check native math, author commands and language switches in editable output.

Only run synthetic examples, even when selecting commands from a local TeX
inventory. Never run TeX or copy inventoried declarations or manuscript text.
"""
import argparse
import json
from pathlib import Path
import re
import subprocess
from tempfile import TemporaryDirectory

SIMPLE = """
alpha beta gamma delta epsilon varepsilon zeta eta theta vartheta iota kappa lambda mu nu xi pi
rho sigma tau phi varphi chi psi omega Gamma Delta Theta Lambda Xi Pi Sigma Phi Psi Omega
infty ell aleph beth nabla partial Re Im flat sharp prime emptyset varnothing bot top
angle square triangle diamond llcorner lrcorner backslash complement
cup cap vee wedge lor land circ cdot star ast amalg times otimes oplus odot circledast rtimes
pm mp bullet setminus smallsetminus sqcup sum prod coprod intop int iint iiint oint
bigcup bigcap bigoplus bigotimes bigwedge bigvee bigsqcup
perp mid nmid nleq preccurlyeq le leq ge geq ll gg gtrsim in ni notin neq ne subset supset
subseteq supseteq subsetneq supsetneq Subset equiv sim simeq cong asymp approx propto doteq
coloneqq vdash models forall exists neg lnot dagger colon triangleleft trianglelefteq blacktriangleright
uparrow downarrow leftarrow rightarrow leftrightarrow Leftarrow Rightarrow Leftrightarrow implies iff
to mapsto hookrightarrow twoheadrightarrow restriction leadsto rightharpoonup rightsquigarrow
longmapsto longrightarrow longleftarrow longleftrightarrow Longrightarrow Longleftarrow Longleftrightarrow
dots ldots cdots vdots ddots dotsb dotsc quad qquad , ; !
log ln gcd sup inf liminf limsup lim varinjlim varprojlim varlimsup varliminf projlim ker dim
max min deg arg exp cos sin tan cot sec det arcsin arctan arccos sinh cosh tanh coth bmod mod
"""
UNARY = """
mathbb mathcal mathscr mathfrak mathrm mathsf mathtt mathit mathbf mathnormal boldsymbol bm
mathbin mathrel mathord mathop operatorname text textrm textnormal mbox textbf texttt textit
textup textsc hbox overline bar vec widetilde tilde widehat hat dot ddot check overrightarrow
overleftarrow cancel boxed sqrt pmod xrightarrow xleftarrow underline
"""


def examples():
    cases = {key: f"A \\{key} B" for key in SIMPLE.split()}
    for key in UNARY.split():
        cases[key] = f"\\{key}{{A}}"
    for key in "frac dfrac tfrac binom dbinom tbinom overset underset stackrel".split():
        cases[key] = f"\\{key}{{x}}{{y}}"
    for key in "vert Vert |".split():
        cases[key] = f"\\{key} x\\{key}"
    for key in "vert Vert angle floor ceil".split():
        cases["l" + key] = cases["r" + key] = f"\\l{key} x\\r{key}"
    for key in "big Big bigg Bigg".split():
        cases[key + "l"] = cases[key + "r"] = f"\\{key}l(x\\{key}r)"
        cases[key] = f"\\{key}(x\\{key})"
    for key in "displaystyle textstyle scriptstyle".split():
        cases[key] = "\\" + key + r" \frac{1}{2}"
    for key in "_#%&{}$":
        cases[key] = f"a\\{key}b"
    cases.update({
        "left": r"\left(x\right)", "right": r"\left[x\right]",
        "middle": r"\left\{x \middle| x>0\right\}", "not": r"a \not\in B",
        "substack": r"\sum_{\substack{x\\y}}", "nolimits": r"\sum\nolimits_{j=1}^n a_j",
        "xmapsto": r"x \xmapsto[i]{a} y", "underbrace": r"\underbrace{x}_{y}",
        "textcolor": r"\textcolor{red}{Text}", "hspace": r"A\hspace{1em} B", "S": r"\S 1",
        "notag": r"a=b \notag", "nonumber": r"a=b \nonumber",
    })
    return cases


def convert(tool, tex, yulang):
    with TemporaryDirectory() as tmp:
        folder = Path(tmp)
        entry, out = folder / "main.tex", folder / "import"
        entry.write_text(tex, encoding="utf-8")
        subprocess.run([tool, entry, "--root", folder, "--out", out, "--no-reference", "--pdf"],
                       capture_output=True, timeout=180, check=True)
        assert (out / "main.pdf").read_bytes().startswith(b"%PDF-")
        draft = (out / "main.yu").read_text(encoding="utf-8")
        if yulang:
            # The editable source must work alone. Do not let the CLI
            # pick up the converter's symbol-expanded copy or prior PDF.
            (out / "native.yu").unlink()
            (out / "main.pdf").unlink()
            pdf = out / "independent.pdf"
            subprocess.run([yulang, out / "main.yu", "-o", pdf], cwd=out,
                           timeout=180, check=True)
            assert pdf.read_bytes().startswith(b"%PDF-")
            assert (out / "main.yu").read_text(encoding="utf-8") == draft
        mapping = json.loads((out / "main.yu.map.json").read_bytes())
        unexpected = [row for row in draft.splitlines()
                      if any(word in row for word in (r"\tex_literal(", r"\literal(", "tex_role", "texmR"))]
        assert not unexpected, unexpected
        return draft, mapping["math"]["formulas"]


def check_examples(tool, cases, yulang):
    doc = r"\documentclass{jsarticle}\usepackage{amsmath,amssymb}\begin{document}" + "\n\n"
    doc += "\n\n".join("$" + expression + "$" for expression in cases.values())
    _, formulas = convert(tool, doc + "\n" + r"\end{document}", yulang)
    assert len(cases) == len(formulas), (len(cases), len(formulas))
    failed = [(key, row["reason"]) for key, row in zip(cases, formulas) if row.get("reason")]
    assert not failed, failed


def check_author(tool, yulang):
    for lang, family, expected in [("true", "mathcal", "cal(N)"), ("false", "mathbb", "bb(N)")]:
        doc = r"""\documentclass{article}
\newif\ifjp
\jpLANG
\newcommand{\T}[2]{\ifjp#2\else#1\fi}
\newcommand{\N}{\FAMILY N}
\newcommand{\R}{\mathbb{R}}
\newcommand{\bs}[1]{\boldsymbol{#1}}
\DeclareMathOperator{\rank}{rank}
\begin{document}
\T{First}{Second} $\N \subset \R$.
$\rank(\bs{X}) \leq k$. $\mathbf{X}\in\R,\boldsymbol{x}\in\R,\boldsymbol{\vartheta}$.
\begin{figure}\caption{First plot}\label{fig:graph}\end{figure}
\begin{table}\caption{Small sample\label{tab:tiny}}\end{table}
\end{document}""".replace("LANG", lang).replace("FAMILY", family)
        draft, formulas = convert(tool, doc, yulang)
        assert all(not row.get("reason") for row in formulas) and len(formulas) == 3
        body = draft.split("\n...\n")[-1]
        word = "Second" if lang == "true" else "First"
        assert body.lstrip().startswith(word) and r"\else" not in body, body
        assert all(s in body for s in (expected, "bb(R)", "bold(X)", "bold(italic(X))", "bold(italic(x)) in", "bold(theta.alt)")), body
        assert re.search(r"Figure 1: First plot|\\figcaption.*First plot", body), body
        assert re.search(r"Table 1: Small sample|\\tablecaption.*Small sample", body), body


def check_grouped_commands(tool, yulang):
    text = r"""\documentclass{ltjsarticle}
\usepackage{amsmath,amsthm,amssymb,hyperref}
\newcommand{\setface}[3]{\expandafter\def\csname face@#1\endcsname{\fontsize{#2}{#3}\selectfont}}
\newcommand{\faceof}[1]{\csname face@#1\endcsname}
\setface{note}{8}{10}
\def\includeit{yes}
\newcommand{\pick}[1]{\def\mode{#1}\ifx\mode\includeit First\else Second\fi}
\newcommand{\countword}[1]{\ifnum#1>1 Many\else One\fi}
\newcommand{\settag}[1]{\renewcommand{\theequation}{#1}}
\newcommand{\declarecode}[2]{\begingroup\renewcommand{\theartifact}{#2}\refstepcounter{artifact}\label[artifact]{cd:#1}\endgroup}
\newcommand{\stage}[2]{\par\refstepcounter{phase}\label{#1}\noindent\textbf{Stage \thephase: #2}\quad}
\newcommand{\division}[2]{\clearpage\refstepcounter{section}\label{#1}\pdfbookmark[1]{#2}{nav-#1}\textbf{\thesection\quad #2}}
\newcounter{phase}
\newcounter{artifact}
\renewcommand{\epsilon}{\varepsilon}
\renewcommand{\phi}{\varphi}
\newcommand{\setparam}{\epsilon}
\newcommand{\bbold}[1]{\boldsymbol{#1}}
\let\savedpreceq\preceq
\let\savedsucceq\succeq
\renewcommand{\preceq}{\mathrel{\BeginAccSupp{unicode,method=hex,ActualText=227C}\savedpreceq\EndAccSupp{}}}
\renewcommand{\succeq}{\mathrel{\special{pdf:code /Span << /ActualText <FEFF227D> >> BDC}\savedsucceq\special{pdf:code EMC}}}
\begin{document}
\division{start}{Overview}
{\faceof{note} A note.} \pick{yes}, \pick{no}. \countword{1}, \countword{2}.
\stage{p:test}{Baseline} Compare $a\preceq b \succeq c$ and $\epsilon=\phi$.
$\boldsymbol{\epsilon}=\bbold{\setparam},\bm{\phi}$ and $\alpha\beta\in\mathbb{R}$.

\settag{S.2}
\begin{equation}\label{eq:two}x=y\end{equation}
Equation \eqref{eq:two}. Code \ref{cd:pair} on p.\pageref{cd:pair}.
\declarecode{pair}{B.5}
See \ref{p:test} and \ref{start}.

Go to \hyperlink{first}{a note} and \href{https://example.org/p\_q?x=1\&y=2\#ref}{see \textbf{part} $x$}.
\hypertarget{first}{Here}. Read \url{https://example.org/link}.
\href{file:///example.pdf}{Local file}. \href{run:example.exe}{Tool}.
\end{document}"""
    draft, formulas = convert(tool, text, yulang)
    assert all(not row.get("reason") for row in formulas)
    for expected in (r"\footnotesize[A note.]", "First, Second. One, Many.", 'newstep("Stage"',
                     "prec.curly.eq", "succ.curly.eq", "epsilon=phi", "bold(epsilon)", "bold(phi)", "alpha beta in bb(R)", r'\tag("S.2")',
                     r'\anchor(number = "B.5", "cd:pair")', r'\anchor_ref("cd:pair")',
                     r'\anchor_page("cd:pair")', r'\jump("first")[a note]',
                     r'\link("https://example.org/p_q?x=1&y=2#ref")', r'\url("https://example.org/link")',
                     "Local file", "Tool"):
        assert expected in draft, (expected, draft)
    for forbidden in ("my epsilon", "my phi", r"\missing(", "file://", "run:", "pdf:code"):
        assert forbidden not in draft, draft


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("--inventory", type=Path, help="Optional local JSON, commands[*].occurrences only")
    parser.add_argument("--yulang", type=Path, help="Also compile each editable .yu with the Yulang CLI")
    args = parser.parse_args()
    yulang = args.yulang.resolve(strict=True) if args.yulang else None
    tool = args.converter.resolve(strict=True)
    cases = examples()
    if args.inventory:
        commands = json.loads(args.inventory.read_bytes())["commands"]
        counts = {key: sum(commands.get("\\" + key, {}).get("occurrences", {}).get(scope, 0)
                           for scope in ("workspace", "lecture", "style")) for key in cases}
        cases = {key: value for key, value in cases.items() if counts[key]}
        if not cases:
            parser.error("No matching math examples in the inventory")
        print(f"{sum(counts.values())} static occurrences of selected names, not individual conversions")
    check_examples(tool, cases, yulang)
    check_author(tool, yulang)
    check_grouped_commands(tool, yulang)
    print(f"{len(cases)} synthetic math examples, local definitions, labels, links and PDF export passed")


if __name__ == "__main__":
    main()
