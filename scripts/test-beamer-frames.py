#!/usr/bin/env python3
"""Check measured and forced Beamer continuations after a real v3 edit.

The TeX inputs are fixed test fixtures. No user path or remote document is
compiled. Each pass has an empty working directory and shell escape disabled.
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

v3 = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
PREAMBLE = r"""\documentclass[aspectratio=169,11pt]{beamer}
\usetheme{Boadilla}
\usecolortheme{seagull}
\usefonttheme[onlymath]{serif}
\setbeamertemplate{footline}[frame number]
\usepackage{appendixnumberbeamer}
\usepackage{booktabs}
\setbeamertemplate{frametitle continuation}[from second]
\setbeamerfont{frametitle}{series=\bfseries}
\setbeamertemplate{itemize item}{$\bullet$}
\setbeamertemplate{bibliography item}[text]
\setlength{\jot}{2pt}
\begin{document}
"""
COVER = PREAMBLE.replace(r"\begin{document}", r"""\title[Study]{A Durable Study}
\subtitle{Second line\\[1ex]Small example}
\author[Name]{An Author}
\institute[Uni]{A University}
\date{Spring 2026}
\AtBeginSection[]{\begin{frame}\centering\Large\insertsectionhead\end{frame}}
\begin{document}""") + r"""\begin{frame}
\titlepage
\end{frame}
\section[Intro]{Introduction}
\begin{frame}{Results}
Some text.
\end{frame}
\end{document}
"""
AUTHOR_YEAR = PREAMBLE.replace(r"\begin{document}", r"""\usepackage[round]{natbib}
\bibpunct{[}{]}{,}{a}{}{,}
\newcommand{\bookcite}[1]{[\citeauthor{#1}]}
\begin{document}""") + r"""\begin{frame}{Proof \bookcite{b}}
First \cite{a}. Then \cite{a,b,c}.

See \citep{a,b}. Other \citeyear{b} by \citeauthor{a}.
\begin{description}\setlength{\itemsep}{0.3mm}
  \item[{[Note]}] A \textit{short} note.
  \item[Proof] One argument.
\end{description}
\end{frame}
\begin{frame}[allowframebreaks]{References}
\footnotesize
\begin{thebibliography}{Test(2021a)}
\bibitem[Test(2021a)]{a} T. Writer. Book A.
\bibitem[Test(2021b)]{b} T. Writer. Book B.
\bibitem[Test(2022)]{c} T. Writer. Book C.
\end{thebibliography}
\end{frame}
\end{document}
"""
EXPLICIT = PREAMBLE + r"""\begin{frame}{Two columns}
\begin{columns}[T,onlytextwidth]
  \begin{column}{0.47\textwidth}
    Left paragraph is
       continued here.
    \begin{itemize}\setlength\itemsep{0.8ex}
      \item[(i)] Initial claim.
      \item[(ii)] Second claim.
    \end{itemize}
  \end{column}
  \begin{column}{0.47\textwidth}
    Right paragraph.
    \begin{enumerate}
      \setcounter{enumi}{4}
      \item Five.
      \item[(*)] Note.
      \item Six.
    \end{enumerate}
  \end{column}
\end{columns}
\end{frame}
\begin{frame}[t,allowframebreaks=0.86]{Data}
  \begin{center}
    \begin{tabular}{@{}p{0.25\linewidth}p{0.62\linewidth}@{}}
      \toprule
       & Header\\
      \midrule
      Key & Value\\
      \bottomrule
    \end{tabular}
  \end{center}
  \begin{block}{Observation}
    First result.
  \end{block}
  \framebreak
  A consequence of \cite{abc}.
  \[
    x=3 \qquad \text{\cite[Sec. 2]{abc}}.
  \]
  \begin{exampleblock}{Test}
    An example.
  \end{exampleblock}
\end{frame}
\appendix
\begin{frame}[allowframebreaks]{References}
  \footnotesize
  \begin{thebibliography}{AB; 2026}
    \setlength{\itemsep}{0.4ex}
    \bibitem[AB; 2026]{abc} One source.
  \end{thebibliography}
\end{frame}
\end{document}
"""
AUTOMATIC = PREAMBLE + r"""\begin{frame}[allowframebreaks]{Measured}
\small
Two lines:
\[
  \begin{aligned}
    a &= b \\
    c &= d
  \end{aligned}
\]
""" + " ".join(f"W{i:04d}" for i in range(720)) + r"""
\end{frame}
\begin{frame}{End}
Done.
\end{frame}
\end{document}
"""


MIXED_COLUMNS = PREAMBLE.replace(r"\begin{document}", r"""\usepackage{tikz}
\begin{document}""") + r"""\begin{frame}{Overview}
Before both pictures.
\begin{columns}[c]
  \begin{column}{0.46\textwidth}
    \centering
    \begin{tikzpicture}
      \draw[thick] (0,0) circle (1);
      \fill (-.2,.2) circle (.04);
      \node at (0,-1.4) {Uniform};
    \end{tikzpicture}
  \end{column}
  \begin{column}{0.46\textwidth}
    \centering
    \begin{tikzpicture}
      \draw[thick] (0,0) circle (1);
      \fill (.25,.2) circle (.04);
      \node at (0,-1.4) {Cluster};
    \end{tikzpicture}
  \end{column}
\end{columns}
After both pictures.
\end{frame}
\begin{frame}{Outside margins}
\begin{columns}[t]
  \column{.4\textwidth}
  Left entry
  \column{.4\textwidth}
  Right entry
\end{columns}
\end{frame}
\begin{frame}{Between margins}
\begin{columns}[t,onlytextwidth]
  \column{.4\textwidth}
  Left entry
  \column{.4\textwidth}
  Right entry
\end{columns}
\end{frame}
\begin{frame}{Physical dimensions}
  \centering
  \begin{tikzpicture}
    \draw (0,0) rectangle (8,5);
    \node at (4,2.5) {Extent};
  \end{tikzpicture}
\end{frame}
\end{document}
"""


def compile_tex(folder, tex):
    folder.mkdir()
    (folder / "main.tex").write_text(tex, encoding="utf-8")
    for _ in range(2):
        proc = subprocess.run(
            ["pdflatex", "-no-shell-escape", "-halt-on-error", "-interaction=nonstopmode", "main.tex"],
            cwd=folder, stdout=subprocess.PIPE, timeout=90,
            env={**os.environ, "openin_any": "p", "openout_any": "p"},
        )
        if proc.returncode:
            raise ValueError(proc.stdout[-1200:].decode(errors="replace"))
    log = (folder / "main.log").read_text(encoding="utf-8", errors="replace")
    for warning in ("Overfull", "Missing character", "undefined references", "multiply defined"):
        if warning in log:
            raise ValueError(f"{folder.name}: {warning}")
    return folder / "main.pdf"


def pages(path):
    with pymupdf.open(path) as doc:
        words = [re.sub(r"\s+", " ", p.get_text()).strip() for p in doc]
        links = [[link.get("page") for link in p.get_links()] for p in doc]
        return words, links


def check(name, ok, detail):
    if not ok:
        raise ValueError(f"{name}: {detail}")


def import_tex(root, api, converter, name, source):
    folder = root / name
    folder.mkdir()
    original = folder / "input.tex"
    original.write_text(source, encoding="utf-8")
    subprocess.run([converter, original.name, "--no-reference", "--out", "draft"],
                   cwd=folder, check=True, timeout=150, stdout=subprocess.DEVNULL)
    draft = folder / "draft"
    main = (draft / "main.yu").read_text(encoding="utf-8")
    info = json.loads((draft / "main.yu.map.json").read_text(encoding="utf-8"))
    check(name, not (info.get("reference_pdf") or info.get("unresolved_references") or
                     info.get("project", {}).get("pending") or
                     any(f.get("reason") for f in info["math"]["formulas"])), "incomplete import")
    file = name + ".yu"
    api("create", "saved", file=file, source=main)
    return folder, main


def export(folder, api, source, label):
    file = folder.name + ".yu"
    base = api("sync", "snapshot", file=file)
    if source != base["source"]:
        api("save", "saved", file=file, source=source, base=base["known"]["source"])
    current = api("sync", "snapshot", file=file)
    check(file, current["source"] == source, "lost source edit")
    pdf = folder / f"{label}.pdf"
    pdf.write_bytes(v3["export"](api, file, current["known"], "pdf"))
    tex = v3["export"](api, file, current["known"], "tex")
    check(file, r"\yuAt" not in tex and r"\yuPlace" not in tex, "flattened frame")
    return tex, pages(pdf), pages(compile_tex(folder / label, tex))


def highlights(root, api, converter):
    source = PREAMBLE.replace(r"\begin{document}", r"""
\definecolor{warm}{HTML}{F4E7CC}
\begin{document}""") + r"""
\begin{frame}{Color boxes}
Mark \colorbox{warm}{\strut Maximum} at \colorbox{warm}{$x=1$}.
\begin{tabular}{lc}
Left & \colorbox{warm}{Right}\\
\addlinespace[2mm]
After & End\\
\end{tabular}
\end{frame}
\end{document}"""
    folder, draft = import_tex(root, api, converter, "highlights", source)
    check("highlights", draft.count(r"\colorbox(") == 3 and
          "my warm_fill = (244, 231, 204)" in draft and
          r"\colorbox(strut=true, warm_fill)[Maximum]" in draft and
          "space_after=2" in draft, draft)
    edited = draft.replace("244, 231, 204", "182, 224, 173").replace("Maximum", "Minimum")
    tex, native, printed = export(folder, api, edited, "changed")
    check("highlights", tex.count(r"\colorbox[RGB]{182,224,173}") == 3 and
          r"\strut" in tex and r"\addlinespace[" in tex, tex)
    for path in [folder / "changed.pdf", folder / "changed" / "main.pdf"]:
        with pymupdf.open(path) as pdf:
            check("highlights", len(pdf) == 1, len(pdf))
            p = pdf[0]
            marks = [d["rect"] for d in p.get_drawings() if d.get("fill") and
                     tuple(round(c*255) for c in d["fill"]) == (182, 224, 173)]
            check("highlights", len(marks) == 3, (path.name, marks))
            for word in ("Minimum", "Right"):
                hits = p.search_for(word)
                check(word, len(hits) == 1 and any(m.contains((hits[0].tl + hits[0].br) / 2)
                                                   for m in marks), (hits, marks))
    for words, _ in (native, printed):
        check("highlights", "Maximum" not in words[0] and "After" in words[0], words)
    print("Beamer: one palette edit preserves three highlights, a strut and inter-row space")


def cover_metrics(path):
    """First glyph origin and type size per line, excluding the footer."""
    with pymupdf.open(path) as doc:
        result = []
        for n, count in enumerate((6, 1)):
            page = doc[n]
            rows = []
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", ()):
                    for span in line["spans"]:
                        x, y = span["origin"]
                        if y > page.rect.height - 18 or not span["text"].strip():
                            continue
                        if all(abs(row[1] - y) >= 0.9 for row in rows):
                            rows.append((x, y, span["size"]))
            check(path, len(rows) == count, (n, rows))
            result.extend(sorted(rows, key=lambda row: row[1]))
        return result


def cover(root, api, converter):
    name = "cover"
    folder, main = import_tex(root, api, converter, name, COVER)
    for text in (r"\titlepage:", r'\title(short = "Study")[A Durable Study]',
                 r"\subtitle(gap = 1.0)[Small example]", r"\sectionpage()",
                 'section = "Introduction"', 'short = "Intro"'):
        check(name, text in main, f"lost {text}")
    source = main.replace("Durable", "Revised").replace("Introduction", "Background")
    source = source.replace('short = "Intro"', 'short = "Basics"')
    tex, native, printed = export(folder, api, source, "edited")
    for text in (r"\title[Study]{A Revised Study}", r"\author[Name]{An Author}",
                 r"\institute[Uni]{A University}", r"\date{Spring 2026}",
                 r"\titlepage", r"\section[Basics]{Background}", r"\insertsectionhead",
                 r"\\[1ex]"):
        check(name, text in tex, f"lost {text}")
    check(name, tex.index(r"\title[") < tex.index(r"\begin{document}"), "title inside body")
    for words, _ in (native, printed):
        check(name, len(words) == 3, len(words))
        for text in ("Revised", "Second line", "Small example", "An Author", "A University", "Spring 2026"):
            check(name, text in words[0], words[0])
        check(name, "Basics" in words[1] and "Some text." in words[2], words)
    reference = COVER.replace("Durable", "Revised").replace("[Intro]{Introduction}", "[Basics]{Background}")
    expected = cover_metrics(compile_tex(folder / "reference", reference))
    for output, tolerance in ((folder / "edited.pdf", 0.1), (folder / "edited/main.pdf", 0.3)):
        for row, (a, b) in enumerate(zip(expected, cover_metrics(output))):
            check(name, max(abs(x - y) for x, y in zip(a, b)) < tolerance, (output, row, a, b))
    print("Beamer: cover fields, positions, type sizes and section headings follow edits in both outputs")


def explicit(root, api, converter):
    name = "breaks"
    folder, main = import_tex(root, api, converter, name, EXPLICIT)
    for text in ('theme = "Boadilla"', "jot = 2.0", r"\framebreak()", r"\item_label(",
                 r"\displayline[", r"\columns(", r"\table(", r"\item_at(5)", "First result.", "continued here."):
        check(name, text in main, f"lost {text}")
    check(name, "is       continued" not in main, "indentation leaked into the sentence")
    source = main.replace("AB; 2026", "YZ; 2026").replace("Initial claim", "Edited claim")
    tex, native, printed = export(folder, api, source, "edited")
    for text in (r"\usetheme{Boadilla}", r"\setlength{\jot}{2pt}", r"\framebreak",
                 r"\begin{frame}[allowframebreaks=0.86,t]{Data}",
                 r"\begin{column}{0.47\textwidth}", r"\item[(i)] Edited claim.",
                 r"\setcounter{enumi}{4}", r"\item[(*)] Note.",
                 r"\begin{tabular}{@{}p{0.25\linewidth}p{0.62\linewidth}@{}}",
                 r"\begin{block}{Observation}", r"\begin{exampleblock}{Test}",
                 r"\cite{abc}", r"\cite[Sec. 2]{abc}", r"\bibitem[YZ; 2026]{abc}"):
        check(name, text in tex, f"lost {text}")
    expected = pages(compile_tex(folder / "input", EXPLICIT))[0]
    check(name, len(expected) == 4, expected)
    for kind, (words, links) in [("native", native), ("printed", printed)]:
        check(kind, len(words) == len(expected), words)
        for num, (line, count) in enumerate(zip(words, ("1/3", "2/3", "3/3", "1/1"), strict=True)):
            check(kind, count in line.replace(" ", ""), (num, line))
        check(kind, "(i)" in words[0] and "Edited claim" in words[0], words[0])
        for item in ("5Five.", "(*)Note.", "6Six."):
            check(kind, item in words[0].replace(" ", "").replace(".F","F").replace(".S","S"),words[0])
        check(kind, "Header" in words[1] and "First result" in words[1], words[1])
        check(kind, "(cont.)" in words[2] and "example." in words[2], words[2])
        check(kind, words[2].count("YZ; 2026") == 2 and links[2].count(3) >= 2, (words[2], links[2]))
        check(kind, "YZ; 2026" in words[3], words[3])
    check(name, (folder / "input.tex").read_text(encoding="utf-8") == EXPLICIT, "changed input")
    print("Beamer: edited lists, columns, table, block, citations and four page labels verified")


def reference_metrics(path):
    with pymupdf.open(path) as doc:
        found = []
        for page, prefixes in zip(doc, [("[Note]", "short", "One"), ("T.",)]):
            for block in page.get_text("dict")["blocks"]:
                for line in block.get("lines", ()):
                    for span in line["spans"]:
                        if span["text"].startswith(prefixes):
                            found.append((*span["origin"], span["size"]))
        check(path, len(found) == 6, found)
        return found


def author_year(root, api, converter):
    for style, left, right, sep in (("author-year-square", "[", "]", " "), ("author-year", "(", ")", ", ")):
        src = AUTHOR_YEAR
        if left == "(":
            src = src.replace(r"\bibpunct{[}{]}{,}{a}{}{,}", "")
        folder, main = import_tex(root, api, converter, style, src)
        for value in (f'style = "{style}"', r'\cited_author(brackets = true, "b")',
                      r'\cited_year("b")', r'\parenthetical[', r'\description(itemsep_mm = 0.3):',
                      r'\item_label("[Note]")', r'\textit[short]'):
            check(style, value in main, f"lost {value}\n{main[:1200]}")
        edited = main.replace("Test(2021", "North(2025").replace("Test(2022", "North(2026")
        tex, native, printed = export(folder, api, edited, "changed")
        for value in (r"\usepackage[round]{natbib}", r"\cite{a,b,c}", r"\citep{a,b}", r"\citeauthor{b}",
                      r"\citeyear{b}", r"\begin{description}", r"\item[{[Note]}]",
                      r"\setlength{\itemsep}{0.3mm}", r"\textit{short}", r"\bibitem[North(2025b)]{b}"):
            check(style, value in tex, f"lost {value}")
        reference = compile_tex(folder / "reference", src.replace("Test(2021", "North(2025")
                                .replace("Test(2022", "North(2026"))
        for words, links in (pages(reference), native, printed):
            check(style, len(words) == 2, words)
            for value in ("Proof [North]", f"North {left}2025a,b, 2026{right}",
                          f"{left}North{sep}2025a,b{right}", "Other 2025b by North", "[Note]"):
                check(style, value in words[0], words[0])
            check(style, "•" not in words[0] and "North" not in words[1], words)
            check(style, links[0].count(1) >= 9 and words[1].count("Book") == 3, links)
        expected = reference_metrics(reference)
        for path in [folder / "changed.pdf", folder / "changed/main.pdf"]:
            for a, b in zip(expected, reference_metrics(path)):
                check(path, max(abs(x - y) for x, y in zip(a, b)) < 0.1, (a, b))
        fonts = Path(os.environ["YUMARK_FONTS"])
        if all((fonts / f"lmsans{n}-oblique.otf").is_file() for n in (8, 9, 10, 12, 17)):
            with pymupdf.open(folder / "changed.pdf") as doc:
                check(style, any("LMSans10-Oblique" in font[3] for font in doc[0].get_fonts()), "lost italics")
    print("Beamer: edited author, year, grouped citations, live links and description labels verified")


def automatic(root, api, converter):
    name = "measured"
    folder, main = import_tex(root, api, converter, name, AUTOMATIC)
    check(name, main.count(r"\frame(") == 1 and r"\framebreak()" not in main, "pre-split source")
    previous = [0, 0]
    extra = " ".join(f"W{i:04d}" for i in range(720, 1160))
    for label, source, size in [("before", main, 720), ("after", main.replace("W0719", "W0719 " + extra), 1160)]:
        tex, native, printed = export(folder, api, source, label)
        check(name, tex.count(r"\begin{frame}") == 2 and r"\begin{aligned}" in tex, "lost environment")
        for i, (words, _) in enumerate((native, printed)):
            tokens = re.findall(r"W(\d{4})", " ".join(words))
            check(name, list(map(int, tokens)) == list(range(size)), (label, i, len(tokens)))
            check(name, len(words) > max(2, previous[i]), (label, i, len(words)))
            previous[i] = len(words)
            for n, line in enumerate(words, 1):
                check(name, f"{n}/{len(words)}" in line.replace(" ", ""), line[:100])
                if 1 < n < len(words):
                    check(name, "(cont.)" in line, line[:100])
            check(name, "Done." in words[-1] and "W0" not in words[-1], words[-1])
    print("Beamer: editing one long paragraph repaginates both outputs without missing or repeated words")


def columns(root, api, converter):
    name = "columns"
    folder, main = import_tex(root, api, converter, name, MIXED_COLUMNS)
    check(name, main.count(r"\column(") == 6 and main.count(r"\drawing(") == 3, "lost columns or drawings")
    edited = main.replace("Left entry", "Left choice").replace("Uniform", "Regular")
    original = MIXED_COLUMNS.replace("Left entry", "Left choice").replace("Uniform", "Regular")
    tex, _, _ = export(folder, api, edited, "edited")
    check(name, tex.count(r"\begin{columns}") == 3 and tex.count(r"\begin{column}") == 6
          and tex.count("onlytextwidth") == 1, "lost paper or text measure")
    check(name, tex.count("Left choice") == 2 and "Regular" in tex, "lost edit")

    def positions(path):
        anchors = {}
        with pymupdf.open(path) as doc:
            check(name, len(doc) == 4, path)
            for i, page in enumerate(doc):
                for x, y, _, _, word, *_ in page.get_text("words"):
                    if word in ("Left", "Right", "Regular", "Cluster", "Extent"):
                        anchors[i, word] = (x, y)
                paths = sorted(tuple(p["rect"]) for p in page.get_drawings()
                               if p["color"] == (0., 0., 0.) and p["rect"].height > 40)
                check(name, len(paths) == [2, 0, 0, 1][i], (path, i, paths))
                for j, box in enumerate(paths):
                    anchors[i, j] = box
        check(name, len(anchors) == 10, anchors)
        return anchors

    expected = positions(compile_tex(folder / "input", original))
    for pdf in (folder / "edited.pdf", folder / "edited/main.pdf"):
        actual = positions(pdf)
        for key, a in actual.items():
            dx, dy, *rest = (abs(x - y) for x, y in zip(a, expected[key]))
            check(name, dx < 0.5 and dy < (0.5 if key[0] in (1, 2) else 2.5)
                  and (not rest or rest[0] < 0.5 and rest[1] < 2.5),
                  (pdf, key, a, expected[key]))
    print("mixed-width columns and physical TikZ figures OK")


def frame_references(root, api, converter):
    name = "frame-references"
    folder, main = import_tex(root, api, converter, name, r"""\documentclass{beamer}
\begin{document}
\begin{frame}{First}
Next \ref{end} on \pageref{end}.
Plain \ref*{end} on \pageref*{end}.
\pause
More text.
\end{frame}
\begin{frame}[label=end]{Last}
Done.
\end{frame}
\end{document}
""")
    check(name, main.count(r"\pause()") == 1, main)
    for label, draft, target in [("paused", main, 3), ("joined", main.replace(r"\pause()", ""), 2)]:
        tex, native, printed = export(folder, api, draft, label)
        check(name, tex.count(r"\hyperref[") == 1 and tex.count(r"\pageref*{") == 2, tex)
        for words, links in (native, printed):
            check(name, len(words) == target, words)
            # Each overlay has two live numbers and two deliberately unlinked ones.
            for line, destinations in zip(words[:-1], links[:-1], strict=True):
                expected = f"Next 2 on {target}. Plain 2 on {target}."
                check(name, expected in line, (label, line))
                check(name, destinations == [target - 1, target - 1], (label, destinations))
    print("Beamer: frame numbers, page links and starred numbers follow pause edits in both PDFs")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="beamer-flow-") as tmp:
        root = Path(tmp)
        docs = root / "docs"
        docs.mkdir()
        with v3["server"](args.server.resolve(), docs, root / "state") as addr, v3["client"](addr) as api:
            frame_references(root, api, args.converter.resolve())
            highlights(root, api, args.converter.resolve())
            cover(root, api, args.converter.resolve())
            explicit(root, api, args.converter.resolve())
            author_year(root, api, args.converter.resolve())
            automatic(root, api, args.converter.resolve())
            columns(root, api, args.converter.resolve())


if __name__ == "__main__":
    main()
