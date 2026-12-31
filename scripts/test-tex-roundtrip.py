#!/usr/bin/env python3
"""Round-trip the built-in jsclasses fixtures through the actual v3 editor server.

Only fixed documents created below enter a TeX engine. User files and reference
PDFs are never inputs to the converter or the export operation. Requires the
same environment as test-jsclasses.py --extended, plus the v3 server.
"""
import argparse
from collections import Counter
import csv
import io
import json
import os
from pathlib import Path
import re
import runpy
import tempfile
import unicodedata
import zipfile

import pymupdf


HERE = Path(__file__).resolve().parent
JS = runpy.run_path(str(HERE / "test-jsclasses.py"))
V3 = runpy.run_path(str(HERE / "test-v3.py"))
TABLES = {"grid", "grid-array", "grid-resized", "grid-after-heading"}
MATRICES = {"commutative", "commutative-wide"}
FIGURES = MATRICES | {"picture", "xe-graph", "sloped", "stealth"}
FLOWS = JS["TABLE_LITERALS"] | {
    "running-11", "running-12", "running-default",
    "grid-after-heading",
    "standard-flow", "double-flow", "double11-flow", "nomag-flow",
    "standard-sections", "double-sections", "standard-summary", "early-summary",
    "double-wide", "double-summary", "jsbook-summary", "jsbook-summary-new",
    "ltjsbook-summary", "report-inline-title",
    "opening-alignment", "grouped-displays", "justified-inline", "inline-pass", "inline-norm", "inline-hyphenation",
    "manual-refs-jsbook", "manual-refs-jsreport",
    "link-colors-section", "link-colors-all", "link-colors-page", "link-colors-none",
    "manual-refs-jsarticle", "manual-refs-left",
}
SMOKE = TABLES | FIGURES | FLOWS | {
    "book-explicit-toc", "book-page-titles", "book-header-a4", "book-header-iso", "book-header-jis", "book-header-oneside",
    "runin-fonts", "runin-break", "custom-tags", "label-aliases", "formula-links", "formula-tags", "formula-branches",
    "formula-captions", "formula-folios", "formula-unlinked", "math-styles", "math-accents", "fence-scripts",
    "page-points", "matter", "jsreport", "book-parts-toc",
    "appendix-jsbook", "proof-flow-1", "display-size-large", "double-breaks", "theorem-title-spaces",
    "book-number-jsbook-section", "appendix-equations", "book-open-left",
    "counter-families", "list-numbering", "list-resume", "vertical-display", "lecture-cover",
    "longtable-c", "table-sections", "table-centers", "quotes", "quotes-columns", "lecture-references", "inline-operators", "math-alphabets", "text-spaces", "roman-quotes",
    "tight-display", "tight-groups", "inline-groups", "typed-refs", "typed-refs-linked", "typed-refs-many", "typed-refs-nosort",
}
# Edit only a disposable server document. Replacements have the same width
# so the original drawing coordinates still make a useful comparison.
EDITS = {"grid": ("札幌", "神戸"), "picture": ("座標と曲線", "図形と曲線"),
         "longtable-c": ("列名", "項目")}


def export_case(api, file, name, directory, documents):
    source = (directory / "out/main.yu").read_text(encoding="utf-8")
    figures = {}
    if name.startswith("plain-caption-"):
        pdf = (directory / "out/figure-1.pdf").read_bytes()
        figures["figure-1.pdf"] = pdf
        (documents / "figure-1.pdf").write_bytes(pdf)
        (documents / "private.pdf").write_bytes(pdf)
    api("create", "saved", file=file, source=source)
    sidecar = json.loads((directory / "out/main.yu.map.json").read_bytes())
    sidecar["draft"]["path"] = file
    (documents / (file + ".map.json")).write_text(json.dumps(sidecar), encoding="utf-8")
    snapshot = api("sync", "snapshot", file=file)
    if source != snapshot["source"]:
        raise ValueError("server did not load the migrated source")
    if name in EDITS:
        before, after = EDITS[name]
        if source.count(before) != 1 or after in source:
            raise ValueError("ambiguous fixture edit")
        source = source.replace(before, after)
        api("save", "saved", file=file, base=snapshot["known"]["source"], source=source)
        snapshot = api("sync", "snapshot", file=file)
    tex = V3["export"](api, file, snapshot["known"], "tex")
    package = V3["export"](api, file, snapshot["known"], "zip")
    if source != snapshot["source"] or not tex.rstrip().endswith(r"\end{document}"):
        raise ValueError("incomplete source or document")
    if re.search(r"\\(?:write|input|include|read|openout|openin|catcode|immediate)\b", tex):
        raise ValueError("unexpected file command in generated fixture")
    required = {
        "custom-tags": [r"\tag*{特例A}", r"\tag{通常B}"],
        "formula-links": [r"\eqref{eq:first}", r"\eqref{eq:later}", r"\ref{sec:intro}"],
        "formula-captions": [r"\hyperref[sec:two]{比較}", r"\pageref*{sec:two}",
                             r"\hyperref[sec:three]{次の例}", r"\pageref*{sec:three}"],
        "formula-unlinked": [r"\ref*{sec:last}", r"\pageref*{sec:last}", r"\ref*{sec:first}",
                             r"\hyperref[sec:last]{第", r"\hyperref[sec:last]{比較 $"],
        "formula-folios": [r"\hyperref[sec:last]{比較}", r"\pageref*{sec:last}"],
        "formula-tags": [r"\eqref{eq:a}", r"\ref{eq:s}", r"\tag*{特例A}", r"\tag{通常B}"],
        "formula-branches": [r"\begin{subequations}", r"\label{eq:pair}", r"\begin{align}",
                             r"\label{eq:a}", r"\label{eq:b}", r"\end{subequations}",
                             r"\eqref{eq:b}", r"\eqref{eq:pair}", r"\ref*{eq:a}"],
        "table-literals": [r"\subsection*{\texttt{notes/short-table.tex}}", r"{\small \texttt{sec:long-result-id}}"],
        "math-styles": [r"\scriptstyle", r"\scriptscriptstyle"],
        "math-accents": [r"\partial_{b}^{j} h = \partial_{b}^{j} h",
                         r"\check{V}", r"\dot{p}", r"\ddot{x}", r"\dddot{y}", r"\ddddot{z}",
                         r"\breve{t}", r"\acute{a}", r"\grave{b}", r"\mathring{B}"],
        "label-aliases": [r"\label{sec:one}\label{sec:also}", r"\label{eq:a}\alsoLabel{eq:other}",
                          r"\tag{LD}\label{eq:x}\alsoLabel{eq/part=2}"],
        "picture": [r"\begin{figure}", r"\caption{図形と曲線}\label{fig:curve}",
                    r"\end{figure}", "controls"],
        "matter": [r"\frontmatter", r"\mainmatter", r"\backmatter", r"\chapter{基本}"],
        "appendix-jsbook": [r"\appendix", r"\chapter{証明}"],
        "counter-families": [r"\newtheorem*", "[section]"],
        "list-numbering": [r"label=\textup{(\alph*)}", "start=3",
                           r"label=\textup{\arabic*)}", "start=7"],
        "list-resume": [r"label=\textup{(\alph*)},start=4", "start=4,leftmargin=2em",
                        "topsep=0.4em,itemsep=0.2em"],
        "runin-fonts": [r"\paragraph{Metric と距離}", r"\subparagraph{Measure と測度}",
                        r"\paragraph*{mm 空間と集中．}"],
        "runin-break": [r"\paragraph{距離と集中}"],
        "text-spaces": [r"a\,b\:c\;d\enspace e\quad f\qquad g"],
        "roman-quotes": ["``one word,''", "``two words.''", "Page 2--5.", "A---B.",
                         r"\textquoteleft{}single\textquoteright{}"],
        "theorem-title-spaces": [r"{Auxiliary Lemma}", r"\begin{lemma}[A bound for Sets~I--III]",
                                 r"\begin{proof}[Proof of Lemma~I]"],
        "math-alphabets": [r"\mathcal{X}", r"\mathscr{X}", r"\mathfrak{X}",
                           r"\mathscr{A}_{i}", r"\mathfrak{X}_{\mathcal{G}_{X, M}}"],
        "vertical-display": [r"\hrule width "],
        "lecture-cover": [r"\begin{center}", r"{\LARGE\bfseries\gtfamily", r"\end{center}",
                          "\\begin{quote}\n  \\small\n  ", r"\textbf{概要}\quad ", r"\end{quote}",
                          r"\section{初めに}\label{sec:first}", r"\parthead*{記号と式}\label{sec:index}",
                          r"\markboth{記号と式・索引}{}", r"\newcommand{\breakline}"],
        "lecture-references": [r"\begin{thebibliography}", r"\end{thebibliography}",
                               r"\label{sec:bib}", r"\setlength{\itemsep}{2pt}",
                               r"\cite[系1，$ p = 1 $]{a}", r"\cite{b}", r"\bibitem{a}", r"\bibitem{b}"],
        "book-open-left": [r",openleft]{jsbook}"],
        "book-explicit-toc": [r"\phantomsection\addcontentsline{toc}{chapter}{参考文献}",
                              r"\addcontentsline{toc}{chapter}{序章}", r"\markboth{序章}{}"],
        "book-page-titles": [r"\chapter*{序章}", r"\markboth{序章}{序章}",
                             r"\markboth{左の柱}{右の柱}", r"\markright{改めた柱}"],
        "display-size-large": [r"\large", r"\normalsize", r"\newpage",
                               r"\begin{equation}", r"\begin{equation*}"],
        "double-breaks": [r"\newpage", r"\clearpage"],
        "limits-inline": [r"\setlength{\emergencystretch}{1.5em}", r"\{x \mid \inf_", r"\left\{"],
    }.get(name, [])
    if name.startswith("manual-refs-"):
        # The author supplied a sample label. Keep it even when there
        # are only ten entries and {10} would have the same width.
        required.extend([r"\begin{thebibliography}{99}", r"\bibitem{j}", r"\end{thebibliography}"])
        if name == "manual-refs-left":
            required.append(r"\raggedright")
        else:
            required.extend([r"\cite{a}", r"\cite{j}"])
    if name == "book-explicit-toc" and tex.count(r"\addcontentsline") != 2:
        raise ValueError("an independent contents line was lost or a paired entry was repeated")
    if name == "book-page-titles" and tex.count(r"\markboth{") != 2:
        raise ValueError("a running title was repeated")
    if name.startswith("typed-refs"):
        options = {"typed-refs-linked": "[nameinlink,noabbrev]", "typed-refs-nosort": "[nosort]"}.get(name, "")
        if name.endswith(("-many", "-nosort")):
            required.extend([r"\Cref{thm:main,lem:aux}", r"\Cref{thm:main,lem:aux,thm:last}",
                             r"\Cref{thm:main,sec:first,eq:test,lem:aux}", r"\cref{thm:last,lem:aux,eq:test}",
                             r"\Cref{eq:test,eq:second,eq:last}"])
        required.extend([r"\usepackage" + options + "{cleveref}",
                         r"\Crefname{theorem}{定理}{定理}", r"\Crefname{section}{節}{節}",
                         r"\Crefname{equation}{式}{式}", r"\Cref{lem:aux}",
                         r"\Cref{thm:main}", r"\Cref{sec:first}", r"\Cref{eq:test}", r"\eqref{eq:test}"])
    if name in ("quotes", "quotes-columns"):
        required.extend([r"\begin{quote}", r"\end{quote}", r"\begin{quotation}", r"\end{quotation}"])
        for env in ("quote", "quotation"):
            if tex.count(r"\begin{" + env + "}") != 1:
                raise ValueError(f"one {env} must span both paragraphs")
    if name == "lecture-cover":
        if re.search(r"\\(?:titleformat|titlespacing|renewcommand)\*?\{\\section\}", tex):
            raise ValueError("a lecture heading changed the class section format")
        if not re.search(r"\\begin\{center\}\s*\{\\LARGE.*?著者名.*?改訂版.*?\\end\{center\}", tex, re.S):
            raise ValueError("the lecture title escaped its center environment")
    if name in ("book-header-iso", "book-header-jis", "book-header-override"):
        geometry = {"book-header-iso": "margin=22mm", "book-header-jis": "b5j,margin=22mm",
                    "book-header-override": "a4paper,margin=22mm"}[name]
        required.extend(["b5paper", rf"\usepackage[{geometry}]{{geometry}}"])
    if name.startswith("link-colors-"):
        required.extend([r"\definecolor{DocumentLink}{HTML}{000059}", "citecolor=CitationLink",
                         "urlcolor=WebsiteLink", r"\cite{guide}", r"\url{https://example.org/item}"])
    if name == "limits-inline" and (tex.count(r"\left\{") != 1 or tex.count(r"\right\}") != 1):
        raise ValueError("only the explicitly sized set should be unbreakable")
    if name == "grid-after-heading" and r"\emergencystretch" in tex:
        raise ValueError("a default jsarticle should retain the class line-breaking settings")
    if name.startswith("running-"):
        required.extend([r"\usepackage{fancyhdr}", r"\fancyhead[L]", r"\fancyhead[R]"])
        heads = {
            "running-normal": ("点群から地図へ", "資料 第三版"),
            "running-mixed": (r"\small 小さな見出し", "分類の方法"),
            "running-opposite": ("分類の方法", r"\small 小さな見出し"),
        }
        if name in heads:
            left, right = heads[name]
            required.extend([r"\usepackage[margin=24mm]{geometry}",
                             rf"\fancyhead[L]{{{left}}}", rf"\fancyhead[R]{{{right}}}"])
        elif name != "running-default":
            required.extend([r",papersize]", r"\setlength{\headheight}{14pt}"])
        if name == "running-12":
            required.extend([r"\setlength{\headsep}{15pt}", r"\setlength{\footskip}{24pt}",
                             r"\renewcommand{\headrulewidth}{0.6pt}"])
        if name not in heads and "{geometry}" in tex:
            raise ValueError("a running head reset the class text grid")
    if name in {"jsbook-summary", "jsbook-summary-new", "ltjsbook-summary"}:
        required.extend([r"\begin{abstract}", r"\end{abstract}", "次の段落も考える。"])
        if r"\newenvironment{abstract}" in tex or r"\abstractname" in tex:
            raise ValueError("jsbook owns the untitled abstract list")
    if name in {"standard-summary", "early-summary", "double-wide", "double-summary",
                "nomag-summary", "double11-wide", "double11-summary"}:
        if tex.count(r"\begin{abstract}") != 1 or tex.count(r"\end{abstract}") != 1:
            raise ValueError("abstract lost its environment")
        early = name == "early-summary" or name.endswith("-wide")
        if (tex.index(r"\end{abstract}") < tex.index(r"\maketitle")) != early:
            raise ValueError("abstract moved across the title")
        required.append("次の段落も考える。")
    if name in {"standard-sections", "double-sections", "standard-summary"}:
        required.extend([r"\paragraph{段落の見出し}", r"\subparagraph{追記の見出し}",
                         r"\paragraph*{別の見出し}"])
    if name == "custom-tags" and tex.count(r"\begin{equation}") != 2:
        raise ValueError("a custom tag consumed an automatic equation number")
    if name.startswith("proof-flow-"):
        required.extend([r"\qedhere", r"\begin{proof}[]", r"\begin{enumerate}", r"\end{enumerate}"])
        # The first item shares a rendered line with the proof title.
        # Both remain real list entries in the standalone TeX.
        if not re.search(r"\\begin\{proof\}(?:\[[^\]]*\])?\s*\\begin\{enumerate\}"
                         r"(?:\[[^\]]*\])?\s*\\item\s+前半の文章。\s*"
                         r"\\item\s+後半の文章。\s*\\end\{enumerate\}\s*\\end\{proof\}", tex):
            raise ValueError("proof lost a real list item")
    if name == "table-centers":
        pair = (r"\\begin\{center\}\s*\\footnotesize\s*"
                r"(?:(?!\\end\{center\}).)*?\\begin\{tabular\}"
                r".*?\\end\{tabular\}\s*\\end\{center\}")
        if len(re.findall(pair, tex, re.S)) != 2 or r"\noindent 次の段落。" not in tex:
            raise ValueError("centered tables must keep their local size and paragraph continuation")
    if name == "lecture-references":
        for size in (r"\small", r"\normalsize"):
            if tex.count(size) != 1 or size + "\\par\n\\setlength{\\parskip}" not in tex:
                raise ValueError("size at the paragraph boundary should be set exactly once")
    if name in FIGURES:
        required.append(r"\begin{tikzpicture}")
    if name in TABLES:
        required.extend([r"\begin{tabular}", r"\hline"])
    if name == "grid-after-heading":
        required.extend([r"\paragraph{表の見出し}", r"\begin{center}", r"\end{center}"])
    if name.startswith("longtable-"):
        required.extend([r"\begin{longtable}[" + name[-1] + "]", r"\caption{測定値}",
                         r"\endfirsthead", r"\endhead", r"\end{longtable}"])
    if name in EDITS:
        before, after = EDITS[name]
        required.append(after)
        if before in tex:
            raise ValueError("exported the original content after saving an edit")
    for token in required:
        if token not in tex:
            raise ValueError(f"missing {token!r} in LaTeX")
    # Compile only the public package, without the workspace, map or source figures.
    folder = directory / "export"
    folder.mkdir()
    expected = {"main.tex": tex.encode(), **figures}
    with zipfile.ZipFile(io.BytesIO(package)) as archive:
        if archive.namelist() != list(expected):
            raise ValueError(f"unexpected export members: {archive.namelist()}")
        for path, content in expected.items():
            data = archive.read(path)
            if data != content:
                raise ValueError(f"wrong file in exported archive: {path}")
            (folder / path).write_bytes(data)
    return tex


def marks(page):
    # Exclude the short strokes of arrowheads. Keep rules and shafts.
    return [tuple(i["rect"]) for i in page.get_drawings()
            if max(i["rect"].width, i["rect"].height) > 13]


def check_marks(original, result):
    source, target = marks(original), marks(result)
    if not source or len(source) != len(target):
        raise ValueError(f"rule or shaft count {len(source)} → {len(target)}")
    worst = 0
    for rect in source:
        def delta(candidate):
            return max(abs(a - b) for a, b in zip(rect, candidate))

        other = min(target, key=delta)
        worst = max(worst, delta(other))
        target.remove(other)
    if worst > 0.05:
        raise ValueError(f"rule or shaft moved by {worst:.5f} PDF pt")
    return round(worst, 5)


def check_flow(original, result, edit=None):
    # Compare ordered glyphs across all columns, including the title,
    # author tabular, date and the final paragraph on each page.
    def letters(page):
        # TeX may draw the run-in heading marker using a math symbol font.
        return (ch for ch in JS["glyphs"](page) if ch[0] != "■")

    worst = 0
    for p, q in zip(original, result, strict=True):
        source, target = list(letters(p)), list(letters(q))
        text = "".join(a[0] for a in source)
        if edit:
            text = text.replace(*edit)
        if text != "".join(b[0] for b in target):
            raise ValueError(f"page {p.number + 1} changed paragraph order")
        for a, b in zip(source, target, strict=True):
            worst = max(worst, *(abs(x - y) for x, y in zip(a[1:], b[1:])))
    if worst > 0.1:
        raise ValueError(f"title or body moved by {worst:.5f} PDF pt")
    return round(worst, 5)


def links(doc):
    result = []
    for page in doc:
        for entry in page.get_links():
            if entry["kind"] == pymupdf.LINK_URI and entry.get("uri", "").startswith(("http://", "https://")):
                result.append((page.number, -1, entry["uri"]))
                continue
            target = entry.get("page", -1)
            if target not in range(len(doc)):
                raise ValueError(f"unresolved link on page {page.number + 1}")
            result.append((page.number, target))
    return sorted(result)


def check_formula_links(original, result, *, branches=False):
    # Compare both notes and their bases, including the shaft of the
    # arrow. Align by x rather than the PDF painting order.
    for before, after in zip(original, result, strict=True):
        def areas(page):
            return sorted((entry["from"] for entry in page.get_links()), key=lambda r: r.x0)

        boxes = areas(before)
        other = areas(after)
        if any(left.intersects(right) for i, left in enumerate(other) for right in other[i+1:]):
            raise ValueError(f"overlapping math links {other}")
        for a, b in zip(boxes, other, strict=True):
            if max(abs(x - y) for x, y in zip(a, b)) > .05:
                raise ValueError(f"displaced hit area {a} → {b}")
        top = min(b.y0 for b in boxes) - 2
        bottom = max(b.y1 for b in boxes) + 10

        def row(page):
            points = [(x, y, unicodedata.normalize("NFKC", chr(c)))
                      for run in page.get_texttrace()
                      for c, _, (x, y), _ in run["chars"]
                      if top <= y <= bottom and not chr(c).isspace()]
            if branches:
                # Include the numbers at the margin and the annotated
                # operators above and below the subequations group.
                return sorted((p for p in points if p[2] in ("a", "b", "A", "1", "2")),
                              key=lambda p: (round(p[1]), p[0]))
            return sorted(points)

        a, b = row(before), row(after)
        if not a or any(l != r or max(abs(x - u), abs(y - v)) > .05
                        for (x, y, l), (u, v, r) in zip(a, b, strict=True)):
            raise ValueError(f"displaced annotated operator {a} → {b}")


def check_text(name, migrated, exported):
    def compact(page):
        return "".join(unicodedata.normalize("NFKC", page.get_text()).split())

    expected = compact(migrated)
    actual = compact(exported)
    if name in EDITS:
        expected = expected.replace(*EDITS[name])
    # Header, body and folio can be stored in a different drawing order.
    # Count Japanese text on each page, including repeated running heads.
    japanese = re.compile("[一-龥ぁ-んァ-ヴー]")
    if Counter(japanese.findall(expected)) != Counter(japanese.findall(actual)):
        raise ValueError(f"page {migrated.number + 1} changed Japanese text")
    if name.startswith("longtable-"):
        title = EDITS[name][1] if name in EDITS else "列名"
        if actual.count(title) != 1 or ("測定値" in actual) != (migrated.number == 0):
            raise ValueError(f"page {migrated.number + 1} lost the edited header or repeated a caption")
    if name.startswith(("book-number-", "appendix-")):
        numbers = re.compile(r"\((?:付録)?(?:[A-Z]\.)?\d+(?:\.\d+)*\)")
        if Counter(numbers.findall(expected)) != Counter(numbers.findall(actual)):
            raise ValueError(f"page {migrated.number + 1} changed equation numbers")
    if name == "counter-families":
        for text in ("補題1.", "補題2.", "定理1.1.", "注.補足", "定理1.2."):
            if text not in actual:
                raise ValueError(f"incorrect theorem counter or punctuation: {text}")
    labels = ()
    if name == "list-numbering":
        labels = ("(c)最初の項目", "(d)次の項目", "7)最初の数字", "8)次の数字")
    elif name == "list-resume":
        labels = ("3.最後の仮定", "4.追加の条件", "(c)補足の前半", "1.独立の項目", "(d)補足の後半")
    elif name.startswith("proof-flow-") and "後半の文章" in expected:
        labels = ("1.前半の文章", "2.後半の文章")
    if labels:
        # Native PDF writes markers separately. Check the association on
        # each rendered line instead of assuming a PDF drawing order.
        for page in (migrated, exported):
            lines = unicodedata.normalize("NFKC", page.get_text(sort=True)).splitlines()
            joined = ["".join(line.split()) for line in lines]
            for text in labels:
                if sum(text in line for line in joined) != 1:
                    raise ValueError(f"incorrect list label or start: {text}")


def label_numbers(folder):
    aux = (folder / "main.aux").read_text(encoding="utf-8", errors="replace")
    return {k: (n, page) for k, n, page in re.findall(
        r"^\\newlabel\{([^}]+)\}\{\{(.*?)\}\{([^}]+)\}", aux, re.M)}


def compile_and_check(name, directory, tex, env):
    folder = directory / "export"
    # Native jsclasses exports need upLaTeX and a separate DVI step.
    # Only the editor's fixed set of engines can be selected here.
    program = re.fullmatch(r"% !TeX program = (pdflatex|xelatex|lualatex|uplatex)", tex.splitlines()[0])
    if not program:
        raise ValueError("missing or unsupported TeX engine in standalone export")
    engine = program[1]
    flags = ["-kanji=utf8"] if engine == "uplatex" else []
    if engine == "lualatex":
        env = dict(env, openin_any="r")
    for _ in range(3):
        JS["run"]([engine, *flags, "-no-shell-escape", "-interaction=nonstopmode",
                   "-halt-on-error", "main.tex"], folder, env)
        log = (folder / "main.log").read_text(encoding="utf-8", errors="replace")
        if "Rerun" not in log and "undefined" not in log:
            break
    if engine == "uplatex":
        JS["run"](["dvipdfmx", "-q", "main.dvi"], folder, env)
    for warning in ("Missing character", "undefined references", "multiply defined", "Overfull "):
        if warning in log:
            raise ValueError(f"{engine}: {warning.strip()}")
    expected, actual = label_numbers(directory), label_numbers(folder)
    if expected != actual:
        raise ValueError(f"label numbers and pages changed: {expected} vs. {actual}")
    with (
        pymupdf.open(directory / "main.pdf") as original,
        pymupdf.open(directory / "out/main.pdf") as migrated,
        pymupdf.open(folder / "main.pdf") as exported,
    ):
        if len(original) != len(migrated) or len(original) != len(exported):
            raise ValueError(f"pages {len(original)} → {len(migrated)} → {len(exported)}")
        for x, y, z in zip(original, migrated, exported, strict=True):
            if name.startswith("plain-caption-"):
                boxes = [[item["rect"] for item in page.get_drawings() if item["fill"] is not None]
                         for page in (x, z)]
                if len(boxes[0]) != len(boxes[1]) or any(
                    abs(a - b) > .04 for src, dst in zip(*boxes) for a, b in zip(src, dst)
                ):
                    raise ValueError(f"exported figure moved: {boxes}")
            # Dvipdfmx writes hundredths of a point. At 595 pt the PDF
            # reader's float32 subtraction gives 0.0200195 for 595.28-595.26.
            source_delta = max(abs(a - b) for a, b in zip(x.rect, z.rect))
            output_delta = max(abs(a - b) for a, b in zip(y.rect, z.rect))
            # With magnified jsbook geometry dvipdfmx can report 595.26
            # for A4. An exact reproduction of the source MediaBox is
            # valid even when the native PDF uses the unrounded mm size.
            if round(source_delta, 3) > 0.02 or (source_delta != 0 and output_delta > 0.0051):
                raise ValueError(f"page {x.number + 1} sizes {x.rect} → {y.rect} → {z.rect}")
            check_text(name, y, z)
            if name in ("formula-captions", "formula-folios", "formula-unlinked"):
                # Check the clickable ink as well as the destination. The page
                # suffix outside the caption must not expand the hit area.
                boxes = [[link["from"] for link in page.get_links()] for page in (x, y, z)]
                for src, native, tex in zip(*boxes, strict=True):
                    if any(abs(a - b) > .06 or abs(a - c) > .02
                           for a, b, c in zip(src, native, tex, strict=True)):
                        raise ValueError(f"page {x.number + 1} link bounds {src} → {native} → {tex}")
            if name in ("lecture-cover", "quotes", "quotes-columns", "lecture-references"):
                original_letters = list(JS["glyphs"](x))
                exported_letters = list(JS["glyphs"](z))
                if any(a[0] != b[0] or max(abs(v - w) for v, w in zip(a[1:], b[1:])) > .02
                       for a, b in zip(original_letters, exported_letters, strict=True)):
                    raise ValueError("lecture title, quote or ordinary section moved")
            if name.startswith("book-header-"):
                JS["check_book_headers"](x, z)
            if name == "runin-fonts":
                JS["check_runin_fonts"](z)
            if name.startswith("link-colors-"):
                JS["check_link_colors"](x, z)
            if name == "roman-quotes":
                JS["check_roman_marks"](x, z, .01)
            if name == "inline-norm":
                JS["check_norm_break"](x, z, .01)
            if name == "inline-hyphenation":
                JS["check_word_break"](x, z)
            if name in JS["TABLE_LITERALS"]:
                JS["check_table_literals"](x, z)
        targets = links(migrated)
        if name == "formula-links":
            if targets != [(0, 1), (1, 0), (1, 0)] or links(original) != targets:
                raise ValueError(f"missing or displaced math links {targets}")
            check_formula_links(original, migrated)
            check_formula_links(original, exported)
        if name == "formula-branches":
            if targets != [(0, 0)] * 2 or targets != links(original):
                raise ValueError(f"branch links or unlinked star reference changed {targets}")
            for doc in (migrated, exported):
                check_formula_links(original, doc, branches=True)
            for doc in (original, migrated, exported):
                row = unicodedata.normalize("NFKC", "".join(doc[0].get_text().split()))
                if row.count("1a") != 2 or row.count("(1b)") != 2 or "(1)" not in row or "(2)" not in row:
                    raise ValueError(f"wrong parent, branch or following number {row}")
        if name == "formula-captions":
            if targets != [(0, 1), (0, 2), (1, 2)] or targets != links(original):
                raise ValueError(f"wrong destinations for captions {targets}")
            for doc in (original, migrated, exported):
                for sheet, caption, suffix in ((0, "比較", "p.2"), (1, "例へ", "p.3")):
                    content = "".join(doc[sheet].get_text().split())
                    if content.count(suffix) != 1 or caption not in content:
                        raise ValueError(f"missing caption or page number {content}")
        if name == "formula-folios":
            if targets != [(0, 9)] or targets != links(original):
                raise ValueError(f"wrong two-digit folio link {targets}")
            for doc in (original, migrated, exported):
                if "p.10" not in "".join(doc[0].get_text().split()):
                    raise ValueError("wrong two-digit folio")
                sizes = [run["size"] for run in doc[0].get_texttrace()
                         if any(c == ord("p") for c, *_ in run["chars"])]
                if len(sizes) != 1 or abs(sizes[0] - 6.974) > 0.02:
                    raise ValueError(f"wrong page suffix size {sizes}")
        if name == "formula-unlinked":
            if targets != [(0, 1), (0, 1)] or targets != links(original):
                raise ValueError(f"split or nested manual hyperlink {targets}")
        if name == "formula-tags":
            if targets != [(0, 0)] * 3 or targets != links(original):
                raise ValueError(f"lost literal tags in math {targets}")
            for doc in (migrated, exported):
                # Math italic A in a bare reference is extracted as U+1D434
                # by Latin Modern Math and as an ASCII A by CMMI7.
                row = unicodedata.normalize("NFKC", "".join(doc[0].get_text().split()))
                if row.count("特例A") != 2 or row.count("通常B") != 3:
                    raise ValueError(f"wrong equation tags {row}")
        if name.startswith("link-colors-") and links(original) != targets:
            raise ValueError(f"original link destinations {links(original)} → {targets}")
        if links(exported) != targets:
            raise ValueError(f"link destinations {targets} → {links(exported)}")
        if name in EDITS:
            text = "".join(page.get_text() for page in exported)
            if EDITS[name][1] not in "".join(text.split()):
                raise ValueError("saved text is missing in the new PDF")
        if name.startswith("longtable-"):
            delta = max(check_marks(p, q) for p, q in zip(original, exported, strict=True))
            flow = check_flow(original, exported, EDITS.get(name))
        elif name.startswith("running-"):
            delta = max(JS["head_rule"](p, q) for p, q in zip(original, exported, strict=True))
            flow = check_flow(original, exported)
        else:
            delta = check_marks(original[0], exported[0]) if name in TABLES | MATRICES else ""
            flow = check_flow(original, exported) if name in FLOWS else ""
        if name in ("opening-alignment", "grouped-displays"):
            for p, q in zip(original, exported, strict=True):
                src, dst = (list(JS["symbol_origins"](page, "=", 0)) for page in (p, q))
                if len(src) != 3 or len(dst) != 3 or any(
                    abs(x - y) > 0.025 for a, b in zip(src, dst) for x, y in zip(a, b)
                ):
                    raise ValueError(f"exported equation positions {src} → {dst}")
        return [name, len(original), len(targets), delta, flow, log.count("Underfull ")]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("server", type=Path)
    cases = {case.name: case for case in JS["cases"](True)}
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--only", nargs="+", choices=cases, metavar="CASE")
    group.add_argument("--all", action="store_true", help="include every extended jsclasses fixture")
    parser.add_argument("--out", type=Path, help="new folder to keep the fixtures, exports and report")
    args = parser.parse_args()
    chosen = cases if args.all else set(args.only or SMOKE)
    with tempfile.TemporaryDirectory(prefix="roundtrip-") as tmp:
        root = Path(tmp).resolve()
        folder = args.out.resolve() if args.out else root / "fixtures"
        folder.mkdir(parents=True)
        cache = root / "tex-cache"
        cache.mkdir()
        env = dict(os.environ, TEXMFVAR=str(cache), TEXMFCACHE=str(cache),
                   openin_any="p", openout_any="p")
        positions, results, failures = [], [], []
        for i, name in enumerate(sorted(chosen)):
            case = cases[name]
            documents = root / f"documents-{i}"
            documents.mkdir()
            try:
                # Luaotfload opens its installed font database by absolute
                # path. Allow this only for our fixed LuaLaTeX inputs.
                source_env = dict(env, openin_any="a") if case.engine == "lualatex" else env
                positions.append(JS["test"](case, folder, args.converter.resolve(), source_env))
                directory = folder / name
                # A font-cache rebuild can outlast the server's idle timeout.
                # Own a fresh session just for the edit and export.
                with (
                    V3["server"](args.server.resolve(), documents, root / f"state-{i}") as address,
                    V3["client"](address) as api,
                ):
                    tex = export_case(api, f"paper{i}.yu", name, directory, documents)
                results.append(compile_and_check(name, directory, tex, env))
            except Exception as exc:
                if not args.all:
                    raise RuntimeError(f"{name}: {exc}") from exc
                failures.append(name)
                print(f"{name} failed: {exc}", flush=True)
                continue
            print(f"{name} passed", flush=True)
        with (folder / "positions.csv").open("x", encoding="utf-8", newline="") as file:
            report = csv.writer(file)
            report.writerow(["case", "pages", "ja_glyphs", "max_dx_pt", "max_dy_pt", "max_size_pt"])
            report.writerows(positions)
        with (folder / "roundtrip.csv").open("x", encoding="utf-8", newline="") as file:
            report = csv.writer(file)
            report.writerow(["case", "pages", "links", "max_rule_or_shaft_error_pt",
                             "max_flow_error_pt", "underfull"])
            report.writerows(results)
        print(f"{len(results)} passed, {sum(row[1] for row in results)} pages, "
              f"{sum(row[2] for row in results)} links")
        if failures:
            raise SystemExit(f"{len(failures)} failed: {', '.join(failures)}")


if __name__ == "__main__":
    main()
