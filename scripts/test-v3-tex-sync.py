#!/usr/bin/env python3
"""Exercise the editor protocol with the real importer, printer and filesystem."""
import base64
import hashlib
import json
import os
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

SERVER = Path(sys.argv[1]).resolve()
ENTRY = "原稿/main.tex"
PART = "原稿/sections/proof.tex"
DRAFT = "原稿/main.yu"
MAP = DRAFT + ".map.json"
DOCUMENT = r"""% Keep my formatting
\documentclass[11pt]{amsart}
\usepackage{amsmath,amssymb}
\newcommand{\R}{\mathbb{R}}
\newtheorem{theorem}{Theorem}[section]
\title{A simple result}
\author{Ada}
\begin{document}
\maketitle
\section{First section}\label{sec:a}
This is a short paragraph with $x+y=7$ in $\R$.
% Keep tabs 12
\input{sections/proof}
\end{document}
"""
PROOF = r"""% This comment stays with the proof.
\begin{theorem}[Basic]\label{thm:one}
Let $x=2$. Then $x^2=4$.
\end{theorem}
\begin{proof}
By \eqref{eq:one} the answer follows.
\begin{equation}\label{eq:one}
x^2 = 2 \cdot 2.
\end{equation}
\end{proof}

Last paragraph.
"""


def request(root, expected, path=ENTRY, action="plan", *, env=None, **options):
    data = dict(root=str(root), path=path, action=action, **options)
    reply = subprocess.run(
        [SERVER, "--tex-sync", "--json"], input=json.dumps(data).encode(),
        capture_output=True, check=True, timeout=120, env=env,
    )
    result = json.loads(reply.stdout)
    assert result["status"] == expected, (expected, result.get("error"), result["status"])
    return result


def apply(root, status, plan, path=ENTRY, **options):
    return request(root, status, path, "apply", plan=plan["plan"],
                   ticket=plan["ticket"], **options)


def change(file, old, new):
    before = file.read_bytes()
    assert old.encode() in before, old
    file.write_bytes(before.replace(old.encode(), new.encode(), 1))


def fixture(root):
    (root / PART).parent.mkdir(parents=True)
    (root / PART).write_bytes(PROOF.encode())
    (root / ENTRY).write_bytes(DOCUMENT.replace("\n", "\r\n").encode())


def snapshot(root):
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def creation(root):
    fixture(root)
    originals = snapshot(root)
    request(root, "unpaired", action="status")
    request(root, "clean", paired_only=True)
    plan = request(root, "ready")
    assert set([ENTRY, PART]) <= set(plan["inputs"])
    assert snapshot(root) == originals
    check = [SERVER, "--tex-sync", "--check", "--root", root, root / ENTRY]
    assert DRAFT.encode() in subprocess.check_output(check)
    assert snapshot(root) == originals
    bad = dict(plan, plan="wrong plan")
    apply(root, "error", bad)
    assert snapshot(root) == originals
    apply(root, "applied", plan)
    for path, data in originals.items():
        assert (root / path).read_bytes() == data
    data = json.loads((root / MAP).read_bytes())
    assert data["sync"]["version"] == 1
    assert [p["path"] for p in data["sync"]["leaves"]] == [ENTRY, PART, ENTRY]
    assert data["draft"]["source"] == (root / DRAFT).read_text(encoding="utf8")
    request(root, "clean", DRAFT)
    request(root, "clean", PART)
    assert not request(root, "tracked", MAP, "status")["local"]


def first_sync_reference(root):
    # Preview and ordinary sync have different jobs. Preview works from
    # the TeX alone. Creating a pair can use an existing matching PDF.
    root.mkdir()
    source = root / "topic.tex"
    source.write_bytes(r"""\documentclass{jsarticle}
\begin{document}
\section{共同執筆}
編集できる原稿を共有する。共同研究では式の中の記号と文献の両方が大切である。
この原稿の横に印刷用の文書を保存して、文字の位置を照合する。

ここで $\mathcal{F} * x$ の変数を一つ変更しても前の文を保つ。
\end{document}
""".encode())
    result = subprocess.run(
        [SERVER, "--tex-preview", "--root", root, source],
        capture_output=True, check=True, timeout=120,
    )
    assert result.stdout.startswith(b"%PDF-")
    pdf = root / "output/topic.pdf"
    pdf.parent.mkdir()
    pdf.write_bytes(result.stdout)
    draft = root / "topic.yu"
    sidecar = root / "topic.yu.map.json"
    before = snapshot(root)
    # The initial measurement and validation of the guide share one
    # canvas process. The resulting guide must still be accepted below.
    if os.name == "posix":
        canvas = root.with_name("count-measurements")
        canvas.write_text("""#!/bin/sh
if [ "$1" = "--measure-layout" ]; then echo start >> "$0.log"; fi
exec "$REAL_CANVAS" "$@"
""", encoding="utf-8")
        canvas.chmod(0o700)
        env = dict(os.environ, REAL_CANVAS=os.environ["FUZUKUE_YUMARK_CANVAS"],
                   FUZUKUE_YUMARK_CANVAS=str(canvas))
        plan = request(root, "ready", source.name, env=env)
        assert canvas.with_suffix(".log").read_text() == "start\n"
    else:
        plan = request(root, "ready", source.name)
    assert snapshot(root) == before
    pdf.write_bytes(result.stdout + b"\n")
    apply(root, "error", plan, source.name)
    assert not draft.exists() and not sidecar.exists()
    pdf.write_bytes(result.stdout)
    apply(root, "applied", plan, source.name)
    saved = json.loads(sidecar.read_bytes())
    assert saved["reference_pdf"]["status"] == "applied"
    assert saved["reference_pdf"]["path"] == "output/topic.pdf"
    assert saved["layout_guide"] and saved["layout_guide"] not in draft.read_text(encoding="utf8")
    assert saved["reference_pdf"]["layout_version"] >= 32

    # An older engine can have a different line digest for exactly the
    # same manuscript. Refresh only the guide in the shared map. Never
    # silently select another PDF, even a byte-identical one nearer the TeX.
    old = json.loads(sidecar.read_bytes())
    old["reference_pdf"]["layout_version"] = 31
    old["layout_guide"] = "g1." + "0" * 32 + old["layout_guide"][35:]
    sidecar.write_bytes(json.dumps(old, ensure_ascii=False).encode())
    (root / "topic.pdf").write_bytes(result.stdout)
    pdf.unlink()
    before = snapshot(root)
    request(root, "clean", source.name, "sync")
    assert snapshot(root) == before
    pdf.write_bytes(result.stdout + b"\n")
    request(root, "clean", source.name, "sync")
    pdf.write_bytes(result.stdout)
    before = snapshot(root)
    plan = request(root, "ready", draft.name)
    assert [f["path"] for f in plan["files"]] == [sidecar.name]
    assert snapshot(root) == before
    pdf.write_bytes(result.stdout + b"\n")
    apply(root, "error", plan, draft.name)
    pdf.write_bytes(result.stdout)
    assert snapshot(root) == before
    apply(root, "applied", plan, draft.name)
    assert json.loads(sidecar.read_bytes()) == saved
    request(root, "clean", source.name)
    (root / "topic.pdf").unlink()

    # Maps from before explicit layout versions are also renewable. An
    # update must keep both manuscripts and the selected PDF byte-identical.
    del old["reference_pdf"]["layout_version"]
    sidecar.write_bytes(json.dumps(old, ensure_ascii=False).encode())
    unchanged = [p.read_bytes() for p in (source, draft, pdf)]
    request(root, "applied", source.name, "sync")
    assert json.loads(sidecar.read_bytes()) == saved
    assert [p.read_bytes() for p in (source, draft, pdf)] == unchanged
    request(root, "clean", source.name)

    # Old readers rejected some guides purely because of a deferred
    # float. Retry against that edition only, without touching the text.
    rejected = json.loads(sidecar.read_bytes())
    rejected.pop("layout_guide")
    candidate = rejected["reference_pdf"]
    candidate["status"] = "mismatch"
    candidate.pop("layout_version")
    candidate.pop("layout")
    sidecar.write_bytes(json.dumps(rejected, ensure_ascii=False).encode())
    pdf.write_bytes(result.stdout + b"\n")
    before = snapshot(root)
    request(root, "clean", draft.name, "sync")
    assert snapshot(root) == before
    pdf.write_bytes(result.stdout)
    plan = request(root, "ready", source.name)
    assert [f["path"] for f in plan["files"]] == [sidecar.name]
    apply(root, "applied", plan, source.name)
    assert json.loads(sidecar.read_bytes()) == saved
    assert [p.read_bytes() for p in (source, draft, pdf)] == unchanged
    request(root, "clean", draft.name, "sync")

    # A map from chat can use pretty printing. A no-op must not change
    # the file, even after a new PDF has appeared under the same name.
    sidecar.write_bytes(json.dumps(saved, indent=2, ensure_ascii=False).encode() + b"\n")
    pdf.write_bytes(b"%PDF-not-the-old-reference")
    before = snapshot(root)
    request(root, "clean", draft.name, "sync")
    assert snapshot(root) == before
    change(source, "共同研究", "共同の研究")
    request(root, "applied", source.name, "sync")
    assert "layout_guide" not in json.loads(sidecar.read_bytes())
    assert "共同の研究" in draft.read_text(encoding="utf8")
    request(root, "clean", source.name)


def split_roundtrip(root):
    creation(root)
    main, part, draft = (root / p for p in (ENTRY, PART, DRAFT))
    change(draft, "the answer", "a convenient answer")
    change(draft, "x+y=7", "x/y=7")
    change(main, "short paragraph", "new paragraph")
    before, old_part = main.read_bytes(), part.read_bytes()
    plan = request(root, "ready", PART)
    assert plan["entry"] == ENTRY
    assert {f["path"] for f in plan["files"]} >= {ENTRY, PART, DRAFT, MAP}
    result = apply(root, "applied", plan, PART)
    backup = Path(result["backup"])
    assert (backup / ENTRY).read_bytes() == before
    assert (backup / PART).read_bytes() == old_part
    assert main.read_bytes() == before.replace(b"x+y", br"\frac{x}{y}")
    assert part.read_bytes() == old_part.replace(b"the answer", b"a convenient answer")
    assert b"new paragraph" in draft.read_bytes() and b"x/y=7" in draft.read_bytes()
    request(root, "clean", DRAFT)
    change(draft, "Last paragraph.", "A test of $ cal(X) subset bb(R) $.")
    request(root, "applied", DRAFT, "sync")
    assert br"\mathcal{X} \subset \mathbb{R}" in part.read_bytes()
    request(root, "clean")
    before, old_part = main.read_bytes(), part.read_bytes()
    change(draft, "First section", "First section\n\n// editor note")
    change(main, "simple result", "simple result -- revised")
    request(root, "applied", action="sync")
    assert b"// editor note" in draft.read_bytes()
    assert "– revised" in draft.read_text(encoding="utf8")
    assert main.read_bytes() == before.replace(b"simple result", b"simple result -- revised")
    assert part.read_bytes() == old_part
    request(root, "clean")


def editor_root(root):
    part = "parts/intro.tex"
    master = "editions/draft.tex"
    old = "parts/old.tex"
    for folder in ("parts", "editions"):
        (root / folder).mkdir(parents=True)
    intro = "% !TeX root = ../editions/draft.tex\nA short introduction.\n"
    (root / part).write_text(intro, encoding="utf8")
    (root / old).write_text(r"\documentclass{article}\begin{document}Old.\input{intro}\end{document}", encoding="utf8")
    request(root, "applied", part, "sync")
    draft = (root / part).with_suffix(".yu")
    sidecar = draft.with_suffix(".yu.map.json")
    info = json.loads(sidecar.read_bytes())["project"]
    assert info["awaiting_inputs"] == [master] and old not in info["inputs"]
    source = r"""\documentclass{article}
\begin{document}
\section{First}
\input{../parts/intro}
\end{document}"""
    (root / master).write_text(source, encoding="utf8")
    status = request(root, "tracked", part, "status")
    assert status["changed"] == [master], status
    automatic = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", part, **automatic)
    apply(root, "applied", plan, part, **automatic)
    info = json.loads(sidecar.read_bytes())["project"]
    assert info["parent"] == master and old not in info["inputs"]
    preview = request(root, "preview", part, "preview",
                      buffers={part: intro.replace("short", "long")})
    assert preview["entry"] == master and "long introduction" in preview["files"]["draft.yu"]
    change(draft, "short introduction", "new introduction")
    request(root, "applied", part, "sync")
    assert (root / part).read_text(encoding="utf8") == intro.replace("short", "new")
    assert (root / master).read_text(encoding="utf8") == source
    request(root, "clean", part)


def chapter_page_retry(root):
    # Let only the first parent lookup fail. Verifying a partial draft
    # must not attempt a second layout or invent a change to its inputs.
    if os.name != "posix":
        return
    project = root / "project"
    project.mkdir(parents=True)
    main = project / "main.tex"
    part = project / "chapter.tex"
    main.write_text(r"""\documentclass{article}
\begin{document}
\section{One}\label{a}
Introduction.
\section{Two}\label{b}
\input{chapter}
\end{document}
""", encoding="utf-8")
    part.write_text(r"\section{Three} See \pageref{a} and \pageref{b}.", encoding="utf-8")
    files = [part.with_suffix(ext) for ext in (".yu", ".yu.map.json", ".yu.tex.snapshot")]
    isolated = dict(os.environ, XDG_CACHE_HOME=str(root / "cache"))
    if sys.platform == "darwin":
        isolated["HOME"] = str(root)

    def probe(name, expected):
        canvas = root / name
        canvas.write_text("""#!/bin/sh
if [ "$1" = "--reference-index" ]; then
  echo attempt >> "$0.log"
  if [ "$FAIL" = "always" ] || { [ "$FAIL" = "once" ] && mkdir "$0.seen"; }; then exit 1; fi
fi
exec "$REAL_CANVAS" "$@"
""", encoding="utf-8")
        canvas.chmod(0o700)
        env = dict(isolated, REAL_CANVAS=os.environ["FUZUKUE_YUMARK_CANVAS"],
                   FUZUKUE_YUMARK_CANVAS=str(canvas), FAIL=name)
        result = request(project, expected, part.name, "sync", env=env)
        assert canvas.with_suffix(".log").read_text() == "attempt\n"
        return result

    probe("once", "applied")
    assert files[0].read_text(encoding="utf-8").count('"??"') == 2
    probe("never", "applied")
    assert files[0].read_text(encoding="utf-8").count(',"1")') == 2
    before = [f.read_bytes() for f in files + [part, main]]
    assert "親原稿" in probe("always", "error")["error"]
    assert [f.read_bytes() for f in files + [part, main]] == before
    request(project, "clean", part.name, env=isolated)


def indented_roundtrip(root):
    fixture(root)
    main, part, draft, mapping = (root / p for p in (ENTRY, PART, DRAFT, MAP))
    source = r"""% 共著者のコメント  x=2
\begin{theorem}[Basic]\label{thm:one}
    Let $x=2$. Then $x^2=4$.
\end{theorem}
\begin{proof}
    The argument has two parts.
    \begin{enumerate}
        \item Fix an integer $n$.
        \item Use the formula $z=1$ over $\R$.
    \end{enumerate}
    \begin{equation}\label{eq:one}
       x^2 = 2 \cdot 2.
    \end{equation}
\end{proof}
After the proof.
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    part.write_bytes(source)
    request(root, "applied", action="sync")
    original = draft.read_bytes()
    assert part.read_bytes() == source
    assert r"""\proof:
    The argument has two parts.

    \enumerate:
        1. Fix an integer $ n $.

        2. Use the formula $ z=1 $ over $ bb(R) $.

    $$:eq_one
        x^2=2 dot 2.
    $$

After the proof.""".encode() in original
    data = json.loads(mapping.read_bytes())
    assert data["draft"]["source"].encode() == original
    for f in data["math"]["formulas"]:
        item = data["items"][f["item"]]
        assert item["yu_start"] <= f["yu_start"] < f["yu_end"] <= item["yu_end"]
        assert original[f["yu_start"]:f["yu_end"]].startswith(b"$")
        for call in f["uses"]:
            assert original[call["yu_start"]:call["yu_end"]] == b"bb(R)"
    change(draft, "an integer", "a positive integer")
    change(draft, "z=1", "w=1")
    change(main, "short paragraph", "revised paragraph")
    before = main.read_bytes()
    request(root, "applied", PART, "sync")
    assert main.read_bytes() == before
    assert part.read_bytes() == source.replace(
        b"an integer", b"a positive integer").replace(b"z=1", b"w=1")
    assert b"revised paragraph" in draft.read_bytes()
    assert b"        2. Use the formula $ w=1 $" in draft.read_bytes()
    request(root, "clean", DRAFT)

    # This occurrence of x is in a labelled display. Its TeX source uses
    # literal tabs, CRLF and spaces which the importer has normalized.
    before_part = part.read_bytes()
    change(draft, "x^2=2 dot 2.", "t^2=2 dot 2.")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == before
    assert part.read_bytes() == before_part.replace(b"x^2 = 2 ", b"t^2 = 2 ")
    assert b"        t^2=2 dot 2." in draft.read_bytes()
    request(root, "clean", DRAFT)

    # In a list a continuation needs an extra level. It is local spelling,
    # so the coauthor's TeX should stay byte-identical even on the next sync.
    source_pair = main.read_bytes(), part.read_bytes()
    change(draft, "Fix a positive", "Fix\n        a positive")
    unchanged = snapshot(root)
    line = draft.read_text(encoding="utf-8").split("Fix\n", 1)[0].count("\n") + 2
    assert f"{line} 行目" in request(root, "error", DRAFT, "sync")["error"]
    assert snapshot(root) == unchanged
    change(draft, "Fix\n        a positive", "Fix\n            a positive")
    request(root, "applied", DRAFT, "sync")
    request(root, "clean", DRAFT)
    assert source_pair == (main.read_bytes(), part.read_bytes())
    assert b"Fix\n            a positive" in draft.read_bytes()

    # A hard break, a soft TeX endline and a blank line are three different
    # author choices. Keep them distinct, including a simultaneous edit.
    hard = r"""First line.\\
Other $x=4$.\newline
Quoted \emph{word}.\linebreak[4]
Final line.

A soft
wrap.\linebreak[2] Continue.
""".replace("\n", "\r\n").encode()
    part.write_bytes(part.read_bytes().replace(b"After the proof.", hard))
    request(root, "applied", action="sync")
    assert draft.read_text().count(r"\newline()") == 3
    assert "A soft wrap. Continue." in draft.read_text()
    change(draft, "Other", "Second")
    change(main, "revised paragraph", "edited paragraph")
    request(root, "applied", DRAFT, "sync")
    assert hard.replace(b"Other", b"Second") in part.read_bytes()
    assert "edited paragraph" in draft.read_text()
    change(draft, "Final line.", r"Final\newline()line.")
    request(root, "applied", DRAFT, "sync")
    assert draft.read_text().count(r"\newline()") == 4
    assert b"\\newline\r\nline." in part.read_bytes()
    request(root, "clean", DRAFT)


def display_continuation(root):
    fixture(root)
    main, part, draft, mapping = (root / p for p in (ENTRY, PART, DRAFT, MAP))
    src = r"""\documentclass[11pt]{amsart}
\usepackage{amsmath,amssymb}
\newcommand{\R}{\mathbb{R}}
\begin{document}
\section{First estimate}
\input{sections/proof}
\end{document}
""".replace("\n", "\r\n").encode()
    section = r"""% Preserve comments, tabs and line endings.
We compute a distance.
    \[
        x+y=1.
    \]
    Then take $z=2$ in $\R$.

\begin{proof}
    We have
        \[
            z=2.
        \]
        By substitution we obtain the result.
\end{proof}

After this proof.

Labeled \[ a \]~Keep this tie.

Explicit \[ b \]\ Keep this space.

The tilde is \textasciitilde{} and the accent is \~n.
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(src)
    part.write_bytes(section)
    request(root, "applied", action="sync")
    yu = draft.read_bytes()
    assert b"$$ x+y=1. $$\n\nThen take $ z=2 $ in $ bb(R) $." in yu, yu
    assert b"    $$ z=2. $$\n\n    By substitution" in yu, yu
    assert b"\n\nAfter this proof." in yu
    assert "$$ a $$\n\n\u00a0Keep this tie.".encode() in yu, yu
    assert "$$ b $$\n\n\u00a0Keep this space.".encode() in yu, yu
    assert 'The tilde is \\chars("~") and the accent is ñ.'.encode() in yu
    m = json.loads(mapping.read_bytes())
    f = m["math"]["formulas"][2]
    assert yu[f["yu_start"]:f["yu_end"]] == b"$ bb(R) $"
    assert main.read_bytes() == src and part.read_bytes() == section
    change(draft, "Then take", "Then fix")
    change(main, "First estimate", "Next estimate")
    request(root, "applied", DRAFT, "sync")
    assert part.read_bytes() == section.replace(b"Then take", b"Then fix")
    assert main.read_bytes() == src.replace(b"First estimate", b"Next estimate")
    assert b"\n\nThen fix" in draft.read_bytes() and b"# Next estimate" in draft.read_bytes()
    request(root, "clean", DRAFT)


def sans_expressions(root):
    fixture(root)
    main, yu = root / ENTRY, root / DRAFT
    source = r"""\documentclass{amsart}
\newcommand{\Kw}[1]{\mathsf{#1}}
\begin{document}
Compare $\mathsf{x_i+y+\mathcal{P}}$ with $\mathsf{Cov}$. % Preserve this.

Next use $\Kw{z_k+\mathbb{R}}$ and $u$.
\end{document}
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    draft = yu.read_text(encoding="utf8")
    for part in ["sans(x_i+y+cal(P))", "sans(Cov)", "Kw(z_k+bb(R))"]:
        assert part in draft, draft
    change(yu, "x_i+y+cal(P)", "x_j+y+cal(Q)")
    change(main, "z_k", "z_h")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"x_i", b"x_j").replace(b"{P}", b"{Q}").replace(b"z_k", b"z_h")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "Kw(z_h+bb(R))" in yu.read_text(encoding="utf8")
    change(yu, "Kw(z_h+bb(R))", "Kw(z_b+bb(R))")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected.replace(b"z_h", b"z_b"), main.read_bytes()
    request(root, "clean", DRAFT, "sync")


def mathematical_tags(root):
    fixture(root)
    main, yu = root / ENTRY, root / DRAFT
    source = r"""\documentclass{amsart}
\begin{document}
See $\eqref{eq:star}$ and \eqref{eq:sub}.
\begin{equation}a=1\label{eq:one}\end{equation}
\[b=2\tag{$*$}\label{eq:star}\]
\begin{equation*}c=3\tag{BI$_1$}\label{eq:sub}\end{equation*}
\begin{equation*}d=4\tag*{\(*\)}\end{equation*}
\begin{equation}e=5\label{eq:two}\end{equation}
Compare \eqref{eq:one} and \eqref{eq:two}. % Keep this.
\end{document}
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    draft = yu.read_text(encoding="utf8")
    for part in [r'\tag("∗")', r'\tag_plain("∗")', r'\tag("BI₁")',
                 r'\eqnum("eq_star")', r"\paren_ref:eq_sub;", "$$:eq_two"]:
        assert part in draft, draft
    change(yu, "b=2", "b=17")
    change(main, "BI$_1$", "BI$_{12}$")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"b=2", b"b=17").replace(b"BI$_1$", b"BI$_{12}$")
    assert main.read_bytes() == expected
    change(yu, "BI₁₂", "BI₂")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected.replace(b"BI$_{12}$", b"BI$_2$")
    request(root, "clean", DRAFT, "sync")


def colored_equation_sync(root):
    fixture(root)
    main, yu = root / ENTRY, root / DRAFT
    source = r"""\documentclass{amsart}
\usepackage{xcolor}
\begin{document}
An identity follows.
\begin{equation*}
  \textcolor[RGB]{255,0,0}{a=3}\tag{H1}\label{eq:red}
\end{equation*}
Next we have
\begin{equation}
  \textcolor{blue}{b=4}\label{eq:blue}
\end{equation}
Compare \eqref{eq:red} and \eqref{eq:blue}. % Keep this.
\end{document}
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    draft = yu.read_text(encoding="utf8")
    for part in [r'\textcolor(255,0,0):', r'\tag("H1")', r'\label("eq_red")',
                 r'\textcolor(0,0,255):', "$$:eq_blue", r"\paren_ref:eq_red;"]:
        assert part in draft, draft
    change(yu, "a=3", "a=17")
    change(main, "H1", "H2")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"a=3", b"a=17").replace(b"H1", b"H2")
    assert main.read_bytes() == expected, main.read_bytes()
    change(yu, "b=4", "b=22")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected.replace(b"b=4", b"b=22"), main.read_bytes()
    request(root, "clean", DRAFT, "sync")


def upright_words(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\usepackage{amsmath}
\begin{document}
Compare $t\mathrm{Sep}(X)$ with $\text{Sep}$ and $\operatorname{Sep}(x)$. % author

Other $\mathrm{F}_i$.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    for word in ("upright(Sep)", '"Sep"', 'op("Sep")', "upright(F)_i"):
        assert word in yu, yu
    change(draft, "upright(Sep)", "upright(Diam)")
    change(main, r"\mathrm{F}", r"\mathrm{G}")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(br"\mathrm{Sep}", br"\mathrm{Diam}").replace(b"{F}", b"{G}")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "upright(G)_i" in draft.read_text(encoding="utf8")
    request(root, "clean", DRAFT, "sync")


def proof_titles(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
\begin{proof}[\textup{[First case]}] % author
Left unchanged.
\end{proof}

\begin{proof}[Another proof]
Right unchanged.
\end{proof}

Another paragraph.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    assert r'\proof(title="[First case]", upright=true):' in yu, yu
    change(draft, "[First case]", "[Second case]")
    change(main, "Another paragraph.", "Revised paragraph.")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"First case", b"Second case").replace(b"Another paragraph", b"Revised paragraph")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "Revised paragraph." in draft.read_text(encoding="utf8")
    change(main, "[Second case]", "[Third case]")
    request(root, "applied", DRAFT, "sync")
    revised = draft.read_text(encoding="utf8")
    assert r'\proof(title="[Third case]", upright=true):' in revised, revised
    assert r'\proof(title="Another proof"):' in revised, revised
    assert revised.count("upright=true") == 1, revised
    request(root, "clean", DRAFT, "sync")


def implication_arrows(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
First $P\iff Q$, then $A\implies B$ and $C\impliedby D$. % author

Compare $P\Longleftrightarrow Q$ and $A\Longrightarrow B$.

Finally $\frac{x,y}{z}$ and $\textstyle a,b$.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    for word in ("P iff Q", "A implies B", "C impliedby D", "arrow.l.r.double.long",
                 "arrow.r.double.long", "frac(x comma y,z)", "inline(a comma b)"):
        assert word in yu, (word, yu)
    change(draft, "P iff Q", "P implies Q")
    change(draft, "x comma y", "x comma t")
    change(main, r"C\impliedby D", r"C\iff D")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(br"P\iff Q", br"P\implies Q").replace(b"x,y", b"x,t")
    expected = expected.replace(br"C\impliedby D", br"C\iff D")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "C iff D" in draft.read_text(encoding="utf8")
    request(root, "clean", DRAFT, "sync")


def ellipses_and_counts(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
Count $\#T$ and $1,2,\dots$. % author

Sum $a+\dots+b$ and compare $1,\ldots,n$ or $x+\cdots+y$.

Another count $\#U$.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    for word in ("hash T", "1,2,dots $", "a+dots+b", "1,dots.h,n", "x+dots.h.c+y"):
        assert word in yu, (word, yu)
    change(draft, "hash T", "hash V")
    change(draft, "a+dots+b", "a+dots+c")
    change(main, r"\#U", r"\#W")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(br"\#T", br"\#V").replace(br"a+\dots+b", br"a+\dots+c")
    expected = expected.replace(br"\#U", br"\#W")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "hash W" in draft.read_text(encoding="utf8")
    change(draft, "1,2,dots $", "1,2,dots.h $")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected.replace(br"1,2,\dots", br"1,2,\ldots"), main.read_bytes()
    request(root, "clean", DRAFT, "sync")


def binary_modulus(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
Reduce $x\bmod n$ and $(x+1)\bmod(n+1)$. % author

Compare $a\equiv b\mod{p}$ with $c\equiv d\pmod{p}$ or $a\operatorname{mod} n$.

Another residue $y\bmod m$.

Square ${\genfrac{[}{]}{0pt}{}{n}{k}}_{q}$. % keep the style and script
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    for word in ("x bmod n", "(x+1) bmod (n+1)", "modulo(p)", "pmod(p)", 'op("mod")'):
        assert word in yu, (word, yu)
    change(draft, "x bmod n", "x bmod q")
    change(draft, "brack(n,k)_(q)", "brack(n,j)_(q)")
    change(main, r"y\bmod m", r"z\bmod m")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(br"x\bmod n", br"x\bmod q").replace(br"y\bmod m", br"z\bmod m")
    expected = expected.replace(br"{}{n}{k}", br"{}{n}{j}")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "z bmod m" in draft.read_text(encoding="utf8")
    request(root, "clean", DRAFT, "sync")


def sized_operator_gaps(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
First $\min_l% operator note
  \big\{P_l+R_l\big\}$. % boundary

Second $\max_j\bigl[Q_j\bigr]$. % author
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    first = draft.read_text(encoding="utf8")
    assert "thin big(brace.l)" in first and "thin big(bracket.l)" not in first
    change(draft, "P_l", "C_l")
    change(main, r"\bigl[", r"\big[")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(br"\bigl[", br"\big[").replace(b"P_l", b"C_l")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "thin big(bracket.l)" in draft.read_text(encoding="utf8")
    change(draft, "thin big(brace.l)", "big(brace.l)")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected.replace(br"\big\{", br"\bigl\{"), main.read_bytes()
    change(draft, "big(brace.l)", "thin big(brace.l)")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected, main.read_bytes()
    request(root, "clean", DRAFT, "sync")


def middle_delimiters(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
Set $\left\{x\middle|P(x)\right\}$. % author

Pair $\left(a\middle \vert b\right)_i$. % keep delimiter spelling

Relation $x\mid y$ and $x\Bigm|y$.

\[\left\{z\ \middle|\ \begin{array}{l}f(z)>0\\g(z)>0\end{array}\right\}\]
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    for word in ("lr(brace.l x middle(bar) P(x) brace.r)", "lr((a middle(bar) b))_i",
                 "x mid y", "Big(mid)", 'middle(bar) " " array('):
        assert word in yu, (word, yu)
    assert yu.count("middle(bar)") == 3, yu
    change(draft, "P(x)", "Q(x)")
    change(draft, "middle(bar) b", "middle(bar) c")
    change(main, "g(z)>0", "g(z)>1")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"P(x)", b"Q(x)").replace(br"\vert b", br"\vert c")
    expected = expected.replace(b"g(z)>0", b"g(z)>1")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "g(z)>1" in draft.read_text(encoding="utf8")
    request(root, "clean", DRAFT, "sync")
    change(draft, "x middle(bar) Q(x)", "x mid Q(x)")
    request(root, "applied", DRAFT, "sync")
    changed = main.read_bytes()
    assert br"\mid Q(x)" in changed and changed.count(br"\middle") == 2, changed
    change(draft, "x mid Q(x)", "x middle(bar) Q(x)")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected, main.read_bytes()
    request(root, "clean", DRAFT, "sync")


def norm_delimiters(root):
    fixture(root)
    main, draft = root / ENTRY, root / DRAFT
    source = br"""\documentclass{amsart}
\begin{document}
Fixed $\lVert A\rVert_p$ and ordinary $\|X\|_q$. % author

Scaled $\left\|B\right\|_{(d)}$. % editor

Groups $(\binom{n}{k})$ and $\{\underline{d}\}$. % plain outer delimiters
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf8")
    for word in ("fixed(|| A ||)_p", "|| X ||_q", "lr(|| B ||)_((d))",
                 "fixed((binom(n,k)))", "fixed(brace.l underline(d) brace.r)"):
        assert word in yu, (word, yu)
    change(draft, "lr(|| B ||)", "lr(|| C ||)")
    change(main, r"\lVert A", r"\lVert Y")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(br"\lVert A", br"\lVert Y").replace(br"\|B", br"\|C")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "fixed(|| Y ||)_p" in draft.read_text(encoding="utf8")
    change(draft, "fixed(|| Y ||)", "fixed(|| Z ||)")
    change(draft, "binom(n,k)", "binom(n,j)")
    request(root, "applied", DRAFT, "sync")
    expected = expected.replace(br"\lVert Y", br"\lVert Z").replace(br"\binom{n}{k}", br"\binom{n}{j}")
    assert main.read_bytes() == expected, main.read_bytes()
    request(root, "clean", DRAFT, "sync")

    # Switching the delimiters twice must not leave a whitespace-only diff.
    change(draft, "fixed(|| Z ||)", "lr(|| Z ||)")
    change(draft, "lr(|| C ||)", "fixed(|| C ||)")
    change(main, r"\underline{d}", r"\underline{e}")
    request(root, "applied", DRAFT, "sync")
    expected = expected.replace(br"\underline{d}", br"\underline{e}")
    switched = expected.replace(br"\lVert Z\rVert", br"\left\|Z\right\|")
    switched = switched.replace(br"\left\|C\right\|", br"\lVert C\rVert")
    assert main.read_bytes() == switched, main.read_bytes()
    assert "underline(e)" in draft.read_text(encoding="utf8")
    change(draft, "lr(|| Z ||)", "fixed(|| Z ||)")
    change(draft, "fixed(|| C ||)", "lr(|| C ||)")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == expected, main.read_bytes()
    request(root, "clean", DRAFT, "sync")


def perpendicular_symbols(root):
    fixture(root)
    main, draft = (root / p for p in (ENTRY, DRAFT))
    source = br"""\documentclass{amsart}
\begin{document}
Compare $X\perp Y$ with $X\bot Y$. % author
Next $A^\perp$ and $\bot\perp\top$.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text()
    for spelling in ("X perp Y", "X bot Y", "A^perp", "bot perp top"):
        assert spelling in yu, yu
    assert main.read_bytes() == source
    change(draft, "X perp Y", "X bot Y")
    change(main, "Next", "Finally")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(br"X\perp Y", br"X\bot Y").replace(b"Next", b"Finally")
    assert main.read_bytes() == source, main.read_bytes()
    change(main, r"\bot\perp\top", r"\top\perp\bot")
    request(root, "applied", DRAFT, "sync")
    assert "top perp bot" in draft.read_text(), draft.read_text()
    request(root, "clean", DRAFT, "sync")


def formula_row_gaps(root):
    fixture(root)
    main, draft, mapping = (root / p for p in (ENTRY, DRAFT, MAP))
    source = r"""\documentclass[11pt]{article}
\usepackage{amsmath}
\begin{document}
First paragraph.
\[
   f(x)=\begin{cases}
       a & x > 0 \\[.4em]
       b & x \le 0
   \end{cases}
\]
\begin{equation}\label{eq:one}
   \begin{split}
       x &= a \\[-2pt]
         &= b
   \end{split}
\end{equation}
See \eqref{eq:one}. % coauthor
\[\begin{aligned}u&=v\\[-1mm]&=w\end{aligned}\]
\[\begin{gathered}g\\[0.5em]h\end{gathered}\]
\end{document}
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    raw = draft.read_bytes()
    formulas = json.loads(mapping.read_bytes())["math"]["formulas"]
    assert len(formulas) == 4, raw
    for part, option in zip(formulas, (b"0.4em", b"-2", b"-1mm", b"0.5em")):
        assert b"rowgap(" + option + b")" in raw[part["yu_start"]:part["yu_end"]], raw
    change(draft, "rowgap(-2)", "rowgap(-3)")
    change(main, "First paragraph", "New paragraph")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"[-2pt]", b"[-3pt]").replace(b"First paragraph", b"New paragraph")
    assert main.read_bytes() == expected, main.read_bytes()
    change(main, "[.4em]", "[.6em]")
    request(root, "applied", action="sync")
    assert b"rowgap(0.6em)" in draft.read_bytes() and b"rowgap(-3)" in draft.read_bytes()
    request(root, "clean", DRAFT, "sync")


def split_equations(root):
    fixture(root)
    main, draft, mapping = (root / p for p in (ENTRY, DRAFT, MAP))
    source = r"""\documentclass[uplatex]{jsarticle}
\usepackage{amsmath}
\begin{document}
First line.
\begin{equation}\label{eq:pair}
    \begin{split}
        x&= k + 1 \\
        &= z - 2
    \end{split}
\end{equation}
See \eqref{eq:pair}. % coauthor
\[\begin{aligned}y&=v\\&=w\end{aligned}\tag{QM}\]
\end{document}
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    original = draft.read_bytes()
    assert main.read_bytes() == source
    assert b"$$:eq_pair\n    split(\n        x & =k+1;\n        & =z-2\n    )\n$$" in original, original
    assert b'    aligned(\n        y & =v;\n        & =w\n    ) \\tag("QM")' in original, original
    data = json.loads(mapping.read_bytes())["math"]["formulas"]
    assert len(data) == 2
    for formula, name in zip(data, (b"split(", b"aligned(")):
        assert name in original[formula["yu_start"]:formula["yu_end"]]
    change(draft, "z-2", "q-2")
    change(main, "First line.", "Opening line.")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"z - 2", b"q - 2").replace(b"First line.", b"Opening line.")
    assert main.read_bytes() == source, main.read_bytes()
    change(draft, "split(", "aligned(")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"{split}", b"{aligned}")
    assert main.read_bytes() == source, main.read_bytes()
    change(main, "k + 1", "r + 5")
    request(root, "applied", DRAFT, "sync")
    assert b"x & =r+5;" in draft.read_bytes()
    assert main.read_bytes() == source.replace(b"k + 1", b"r + 5")
    request(root, "clean", DRAFT, "sync")


def equation_rows(root):
    fixture(root)
    main, draft, mapping = (root / p for p in (ENTRY, DRAFT, MAP))
    source = r"""\documentclass[uplatex]{jsarticle}
\usepackage{amsmath,amsthm}
\begin{document}
\section{Open}
\begin{proof}
    We start here.
    \begin{equation}\label{eq:pair}
        \begin{aligned}
            x&= k + 1 \\
            y&= z - 2
        \end{aligned}
    \end{equation}
    Done.
\end{proof}

\begin{multline}\label{eq:long}
    p+q+r\\
    =h+j\\
    -g
\end{multline}
See \eqref{eq:pair} and \eqref{eq:long}. % coauthor
\end{document}
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    original = draft.read_bytes()
    assert main.read_bytes() == source
    assert r"""\proof:
    We start here.

    $$:eq_pair
        aligned(
            x & =k+1;
            y & =z-2
        )
    $$

    Done.""".encode() in original, original
    assert r"""$$:eq_long
    multline(p+q+r,
      =h+j,
      -g)
$$""".encode() in original
    assert b"\n\n\n\n" not in original
    data = json.loads(mapping.read_bytes())
    assert len(data["math"]["formulas"]) == 2
    for f in data["math"]["formulas"]:
        span = original[f["yu_start"]:f["yu_end"]]
        assert span.startswith(b"$$:eq_") and span.endswith(b"$$")
    # Change one variable in the second row while a coauthor edits the proof.
    change(draft, "z-2", "v-2")
    change(main, "We start", "We begin")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"We start", b"We begin").replace(b"z - 2", b"v - 2")
    assert main.read_bytes() == source
    assert b"    We begin here." in draft.read_bytes()
    change(draft, "h+j", "h+m")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == source.replace(b"h+j", b"h+m")
    assert json.loads(mapping.read_bytes())["draft"]["source"].encode() == draft.read_bytes()
    request(root, "clean", DRAFT)


def paragraph_counters(root):
    """Independent heading edits, anonymous equations and a manual tag."""
    for cls in ("{amsart}", "[uplatex]{jsarticle}", "{article}", "[11pt]{article}"):
        work = root / cls
        fixture(work)
        tex, yu, mapping = (work / p for p in (ENTRY, DRAFT, MAP))
        source = (r"\documentclass" + cls + r"""
\usepackage{amsmath,amsthm}
\begin{document}
\section{Main}
\paragraph[Short]{Bound} This is the first step.
\begin{equation}
    x = 13 % \notag
\end{equation}
\begin{align}
    a &= b - 2\\
    c &= d + 3\notag\\
    y &= z + 4\tag{A}\\
    m &= n - 5\label{eq:last}
\end{align}
\subparagraph*{Next} See \eqref{eq:last}.
\end{document}
""").replace("    ", "\t").replace("\n", "\r\n").encode()
        tex.write_bytes(source)
        request(work, "applied", action="sync")
        original = yu.read_text(encoding="utf-8")
        assert r'\paragraph_title(toc_title="Short")[Bound] This' in original
        assert r"\subparagraph_title(numbered=false)[Next] See" in original
        assert original.count(r"\numbered") == 2
        assert r"""    $$
        a & =b-2 \numbered
    $$

    $$
        c & =d+3
    $$

    $$
        y & =z+4 \tag("A")
    $$

    $$:eq_last
        m & =n-5
    $$""" in original
        change(yu, "[Bound]", "[Estimate]")
        change(yu, "[Next]", "[Finally]")
        change(yu, "x=13", "x=17")
        change(yu, "b-2", "b-9")
        change(tex, r"\section{Main}", r"\section{Introduction}")
        request(work, "applied", DRAFT, "sync")
        expected = (source.replace(b"{Main}", b"{Introduction}")
                    .replace(b"{Bound}", b"{Estimate}").replace(b"{Next}", b"{Finally}")
                    .replace(b"x = 13", b"x = 17").replace(b"b - 2", b"b - 9"))
        assert tex.read_bytes() == expected
        change(tex, r"\begin{align}", "\\begin{equation}p=q\\end{equation}\r\n\\begin{align}")
        request(work, "applied", DRAFT, "sync")
        assert yu.read_bytes().count(rb"\numbered") == 3
        assert json.loads(mapping.read_bytes())["draft"]["source"].encode() == yu.read_bytes()
        request(work, "clean", DRAFT)


def floating_captions(root):
    fixture(root)
    main, draft, mapping = (root / p for p in (ENTRY, DRAFT, MAP))
    source = r"""\documentclass{amsart}
\begin{document}
Before.
\begin{figure}[!htbp]\centering
    A diagram.
    \caption{Example.}\label{fig:point}
\end{figure}
\begin{table*}[t]
    \caption{Data.}\label{tab:data}
    \begin{tabular}{ll} A & B\\ C & D \end{tabular}
\end{table*}
See \ref{fig:point} and \ref{tab:data}.
\end{document}
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf-8")
    assert r'\figure_block(place="!htbp"):' in yu
    assert r'\table_block(place="t", centered=false, wide=true):' in yu
    assert '    \\figcaption(ref="fig_point"):\n        Example.' in yu
    assert '    \\tablecaption(ref="tab_data"):\n        Data.' in yu
    change(draft, "Example.", "A first example.")
    change(main, "Before.", "Start here.")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"Before.", b"Start here.").replace(b"Example.", b"A first example.")
    assert main.read_bytes() == source
    change(draft, "Data.", "Table of data.")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"Data.", b"Table of data.")
    assert main.read_bytes() == source
    change(draft, "!htbp", "t")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"[!htbp]", b"[t]")
    assert main.read_bytes() == source
    # The structured exporter pairs both environment delimiters.
    change(draft, ", wide=true", "")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == source.replace(b"{table*}", b"{table}")
    change(draft, "centered=false):", "centered=false, wide=true):")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == source
    assert json.loads(mapping.read_bytes())["draft"]["source"].encode() == draft.read_bytes()
    request(root, "clean")


def cases_and_matrices(root):
    fixture(root)
    main, draft, mapping = (root / p for p in (ENTRY, DRAFT, MAP))
    source = r"""\documentclass{amsart}
\usepackage{amsmath,amssymb}
\newcommand{\R}{\mathbb R}
\begin{document}
\section{Notes}
\begin{proof}
    Fix a variable.
    \begin{equation}\label{eq:pair}
        h(x) = \begin{cases}
          \frac{1}{2} & x < 0,\\
          x + y & x \in \R.
        \end{cases}
    \end{equation}
    A matrix
    \[
        A = \begin{pmatrix} x & y \\ z & w \end{pmatrix}.
    \]
\end{proof}
See \eqref{eq:pair}.
\end{document}
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    yu = draft.read_text(encoding="utf-8")
    assert r"""        h(x)= cases(
            frac(1,2) & x<0 comma ,
            x+y & x in bb(R).
        )""" in yu
    assert """        A= mat(
            x, y;
            z, w
        ) .""" in yu
    formulas = json.loads(mapping.read_bytes())["math"]["formulas"]
    calls = [u for f in formulas for u in f["uses"]]
    assert len(calls) == 1
    use = calls[0]
    assert yu.encode()[use["yu_start"]:use["yu_end"]] == b"bb(R)"
    change(draft, "x+y", "x+r")
    change(main, "Fix a variable", "Select a variable")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"Fix a variable", b"Select a variable").replace(b"x + y", b"x + r")
    assert main.read_bytes() == source
    change(draft, "z, w", "q, w")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == source.replace(b"z & w", b"q & w")
    request(root, "clean", DRAFT)


def table_literals(root):
    main, draft = root / ENTRY, root / DRAFT
    main.parent.mkdir(parents=True)
    original = br"""\documentclass[11pt]{jsbook}
\usepackage{booktabs,longtable}
\begin{document}
\subsection*{\texttt{notes/results.tex}}
\begin{longtable}{@{}p{.5\linewidth}p{.25\linewidth}@{}}
  Key & Type\\\midrule\endhead
  \texttt{\small tag:a\_1} & Statement\\ % keep the comment
  \texttt{\small tag:b} & Lemma\\
\end{longtable}
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(original)
    apply(root, "applied", request(root, "ready"))
    assert br'\small[\code("tag:a_1")]' in draft.read_bytes(), draft.read_text()
    change(draft, "tag:a_1", "tag:a_2")
    change(draft, "50%,25%", "46%,28%")
    apply(root, "applied", request(root, "ready"))
    expected = original.replace(br"tag:a\_1", br"tag:a\_2")
    expected = expected.replace(br".5\linewidth", br".46\linewidth").replace(br".25\linewidth", br".28\linewidth")
    assert main.read_bytes() == expected, main.read_text()
    request(root, "clean")
    change(main, "tag:b", "tag:c")
    apply(root, "applied", request(root, "ready"))
    assert br'\small[\code("tag:c")]' in draft.read_bytes()
    request(root, "clean")
    changed = br"tag:c\_\{id\}\$\%\&"
    main.write_bytes(main.read_bytes().replace(b"tag:c", changed))
    apply(root, "applied", request(root, "ready"))
    assert br'\code("tag:c_{id}\u{24}\u{25}&")' in draft.read_bytes(), draft.read_text()
    change(draft, "tag:c_{id}", "tag:d_{id}")
    apply(root, "applied", request(root, "ready"))
    assert changed.replace(b"tag:c", b"tag:d") in main.read_bytes(), main.read_text()
    request(root, "clean")


def quotation_marks(root):
    main, draft = root / ENTRY, root / DRAFT
    main.parent.mkdir(parents=True)
    original = br"""\documentclass{amsart}
\begin{document}
He said ``some words,'' on pages 2--5.  % retain spacing

Check $f''(x)$ and \verb|``raw''|.

A plain title remains.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(original)
    request(root, "applied", action="sync")
    source = draft.read_text()
    assert "He said “some words,” on pages 2–5." in source
    assert r'''\code("``raw''")''' in source
    change(main, "some words", "their words")
    change(draft, "plain title", "“quoted title”")
    request(root, "applied", action="sync")
    expected = original.replace(b"some words", b"their words").replace(b"plain title", b"``quoted title''")
    assert main.read_bytes() == expected
    assert "“their words,”" in draft.read_text() and "“quoted title”" in draft.read_text()
    request(root, "clean")
    change(draft, "their words", "new words")
    request(root, "applied", action="sync")
    assert main.read_bytes() == expected.replace(b"their words", b"new words")
    request(root, "clean")

    # Two writers edit different paragraphs. Removing the text inside the
    # brackets should include its one separating space, but no surrounding
    # line breaks, tabs or comments.
    before = main.read_bytes().replace(
        b"Check $", "訳語「Alpha の模型」を見る。\r\n\r\nCheck $".encode())
    main.write_bytes(before)
    request(root, "applied", action="sync")
    change(main, "new words", "revised words")
    change(draft, "「Alpha の模型」", "「Alpha」")
    request(root, "applied", action="sync")
    assert main.read_bytes() == before.replace(b"new words", b"revised words").replace(
        " の模型".encode(), b"")
    request(root, "clean")


def accent_commands(root):
    # Preserve the author's braces, control-word spacing, comment and
    # line endings. A dot before a group is still a product.
    main, draft = root / ENTRY, root / DRAFT
    main.parent.mkdir(parents=True)
    original = br"""\documentclass{amsart}
\usepackage{amsmath,amssymb}
\begin{document}
Check $\dot x + a\cdot(b+c)$.  % keep the product
Let $\mathcal{X}\subset\mathbb R$.
\end{document}
""".replace(b"\n", b"\r\n")
    main.write_bytes(original)
    apply(root, "applied", request(root, "ready"))
    assert b"dot (b+c)" in draft.read_bytes()
    change(draft, "dot(x)", "ddot(x)")
    change(draft, "cal(X)", "bb(X)")
    apply(root, "applied", request(root, "ready"))
    expected = original.replace(br"\dot x", br"\ddot x").replace(br"\mathcal{X}", br"\mathbb{X}")
    assert main.read_bytes() == expected
    request(root, "clean")
    change(main, r"\ddot x", r"\check x")
    apply(root, "applied", request(root, "ready"))
    current = draft.read_bytes()
    assert b"check(x)" in current and b"dot (b+c)" in current and b"bb(X)" in current
    request(root, "clean")


def commands(root):
    fixture(root)
    main, part, draft = (root / p for p in (ENTRY, PART, DRAFT))
    change(part, "Last paragraph.", r"Last paragraph in $\R$.")
    request(root, "applied", action="sync")
    before, original = main.read_bytes(), part.read_bytes()
    preview = request(root, "preview", PART, "preview")
    yu = preview["files"]["main.yu"].encode()
    expected_calls = {
        ENTRY: [(br"\R", b"bb(R)")],
        PART: [(br"\eqref{eq:one}", br"\paren_ref:eq_one;"), (br"\R", b"bb(R)")],
    }
    for name, src in [(ENTRY, before), (PART, original)]:
        calls = [(src[a:b], yu[c:d]) for a, b, c, d in preview["commands"][name]]
        assert calls == expected_calls[name], (name, calls)
    change(draft, "First section", "一つめの節")
    change(draft, "bb(R)", "cal(C)")
    request(root, "applied", action="sync")
    expected = before.replace(b"First section", "一つめの節".encode()).replace(br"$\R$", br"$\mathcal{C}$")
    assert main.read_bytes() == expected and part.read_bytes() == original
    request(root, "clean")
    change(draft, "Last paragraph", "\\theorem{A second claim.}\n\nLast paragraph")
    request(root, "applied", action="sync")
    assert br"\begin{theorem}" in part.read_bytes() and b"A second claim." in part.read_bytes()
    assert main.read_bytes() == expected and br"$\R$" in part.read_bytes()
    request(root, "clean")
    # The projected PDF and the source sent to a collaborator must both
    # preserve emphasis. A clean status alone cannot detect a lost style.
    previous_part = part.read_bytes()
    change(draft, "a short paragraph", "a *short* **paragraph**")
    change(draft, "Ada", "Ada\n\n\\author: Alan\n\n\\author: Grace")
    request(root, "applied", action="sync")
    updated = main.read_bytes()
    assert br"a \emph{short} \textbf{paragraph}" in updated, updated
    assert all(br"\author{" + name + b"}" in updated for name in (b"Ada", b"Alan", b"Grace"))
    assert updated.count(br"\author{") == 3
    assert br"\input{sections/proof}" in updated and b"% Keep tabs 12" in updated
    assert part.read_bytes() == previous_part
    request(root, "clean")
    change(draft, "x+y=7", "x*y=7")
    request(root, "applied", action="sync")
    assert br"$x\ast y=7$" in main.read_bytes()
    request(root, "clean")
    change(draft, "eq_one", "eq_missing")
    before = snapshot(root)
    request(root, "error", action="sync")
    assert snapshot(root) == before


def conflicting(root):
    creation(root)
    main, part, draft = (root / p for p in (ENTRY, PART, DRAFT))
    change(main, "short", "tiny")
    change(draft, "short", "long")
    change(part, "answer", "proof")
    change(draft, "answer", "claim")
    before = snapshot(root)
    conflict = request(root, "conflict", action="sync")
    assert [(c["tex"], c["yumark"]) for c in conflict["conflicts"]] == [
        ("tiny", "long"), ("proof", "claim"),
    ]
    assert snapshot(root) == before
    choices = ["tex", "yumark"]
    request(root, "error", choices=choices)
    plan = request(root, "ready", ticket=conflict["ticket"], choices=choices)
    change(part, "Last", "Final")
    fresh = snapshot(root)
    apply(root, "error", plan, choices=choices)
    assert snapshot(root) == fresh
    conflict = request(root, "conflict")
    plan = request(root, "ready", ticket=conflict["ticket"], choices=choices)
    apply(root, "applied", plan, choices=choices)
    assert b"tiny" in main.read_bytes() and b"tiny" in draft.read_bytes()
    assert b"claim" in part.read_bytes() and b"claim" in draft.read_bytes()
    assert b"Final paragraph" in draft.read_bytes()
    request(root, "clean")


def follow(root):
    creation(root)
    part, draft = root / PART, root / DRAFT
    # Replacement, not an in-place write, as in an external checkout.
    temporary = part.with_suffix(".new")
    temporary.write_bytes(part.read_bytes().replace(b"answer", b"claim"))
    temporary.replace(part)
    status = request(root, "tracked", DRAFT, "status")
    assert status["changed"] == [PART] and not status["local"]
    automatic = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", DRAFT, **automatic)
    assert not any(f["path"].endswith(".tex") for f in plan["files"])
    change(part, "claim", "argument")
    before = snapshot(root)
    apply(root, "error", plan, DRAFT, **automatic)
    assert snapshot(root) == before
    status = request(root, "tracked", DRAFT, "status")
    automatic["follow"] = status["version"]
    plan = request(root, "ready", DRAFT, **automatic)
    original = part.read_bytes()
    apply(root, "applied", plan, DRAFT, **automatic)
    assert part.read_bytes() == original and b"argument" in draft.read_bytes()
    request(root, "clean")
    change(draft, "paragraph", "observation")
    change(part, "argument", "assertion")
    status = request(root, "tracked", DRAFT, "status")
    assert status["local"]
    main = root / ENTRY
    tex = main.read_bytes()
    for old, new in [("assertion", "assertion"), ("assertion", "conclusion")]:
        if old != new:
            change(part, old, new)
        incoming = part.read_bytes()
        status = request(root, "tracked", DRAFT, "status")
        automatic = dict(paired_only=True, follow=status["version"])
        plan = request(root, "ready", DRAFT, **automatic)
        assert plan["outgoing"]
        apply(root, "applied", plan, DRAFT, **automatic)
        assert part.read_bytes() == incoming and main.read_bytes() == tex
        assert new.encode() in draft.read_bytes() and b"observation" in draft.read_bytes()
        assert request(root, "tracked", DRAFT, "status")["local"]
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == tex.replace(b"paragraph", b"observation")
    request(root, "clean", DRAFT)
    change(draft, "conclusion", "lemma")
    change(part, "conclusion", "remark")
    status = request(root, "tracked", DRAFT, "status")
    before = snapshot(root)
    request(root, "conflict", DRAFT, follow=status["version"], paired_only=True)
    assert snapshot(root) == before
    part.unlink()
    status = request(root, "tracked", DRAFT, "status")
    assert status["missing"] == [PART]
    before = snapshot(root)
    request(root, "error", DRAFT, "sync")
    assert snapshot(root) == before


def ownership(root):
    fixture(root)
    draft = root / DRAFT
    draft.write_bytes(b"unrelated")
    before = snapshot(root)
    request(root, "error", action="sync")
    assert snapshot(root) == before
    draft.unlink()
    request(root, "applied", action="sync")
    second = "原稿/another.tex"
    (root / second).write_bytes((root / ENTRY).read_bytes())
    request(root, "applied", second, "sync")
    before = snapshot(root)
    assert "複数" in request(root, "error", PART, "sync")["error"]
    assert snapshot(root) == before
    # An older version of the v1 map has no "sync" member.
    path = root / MAP
    data = json.loads(path.read_bytes())
    del data["sync"]
    path.write_bytes(json.dumps(data).encode())
    relocated = root / DRAFT.split("/")[0]
    status = request(relocated, "tracked", draft.name, "status")
    assert not status["changed"] and not status["missing"]
    assert "sections/proof.tex" in status["inputs"]
    request(relocated, "applied", draft.name, "sync")
    request(relocated, "clean", draft.name)


def skill_styles(root):
    package = root / ".agents/skills/slides/assets/tex/notation.sty"
    package.parent.mkdir(parents=True)
    package.write_bytes(br"\newcommand{\Meas}{\mathbb{R}^{+}}" + b"\n")
    main, draft = root / "main.tex", root / "main.yu"
    source = br"""\documentclass{amsart}
\usepackage{.agents/skills/slides/assets/tex/notation}
\begin{document}
Here is $\Meas$ and $\Meas$.
\end{document}
"""
    main.write_bytes(source)
    request(root, "applied", main.name, "sync")
    assert b"bb(R)" in draft.read_bytes()
    request(root, "tracked", draft.name, "status")
    change(package, "mathbb{R}^{+}", "mathbb{Q}^{+}")
    status = request(root, "tracked", draft.name, "status")
    assert set(status["changed"]) == {package.relative_to(root).as_posix()}
    automatic = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", main.name, **automatic)
    apply(root, "applied", plan, main.name, **automatic)
    assert b"bb(Q)" in draft.read_bytes()
    request(root, "clean", main.name)
    assert main.read_bytes() == source
    change(draft, "Here is", "Take")
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == source.replace(b"Here is", b"Take")
    request(root, "clean", draft.name)
    # A shared skill can be read by sync, never patched through a definition.
    assert b"my Meas =" in draft.read_bytes()
    change(draft, "bb(Q)", "cal(M)")
    before = snapshot(root)
    request(root, "error", draft.name, "sync")
    assert snapshot(root) == before


def auxiliary(root):
    folder = (root / ENTRY).parent
    folder.mkdir(parents=True)
    sty, bib = folder / "localstyle.sty", folder / "refs.bib"
    sty.write_bytes(br"\newcommand{\spaceA}{\mathbb{R}}" + b"\n")
    bib.write_bytes(b"@book{key, author={Ada}, title={First Book}, year={2020}}\n")
    (root / ENTRY).write_bytes(br"""\documentclass{amsart}
\usepackage{localstyle}
\begin{document}
Here is $\spaceA$ and \cite{key}.
\bibliography{refs}
\end{document}
""")
    request(root, "applied", action="sync")
    change(sty, "mathbb{R}", "mathbb{Q}")
    change(bib, "First Book", "Second Book")
    status = request(root, "tracked", DRAFT, "status")
    assert {Path(key).name for key in status["changed"]} == {sty.name, bib.name}
    automatic = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", **automatic)
    apply(root, "applied", plan, **automatic)
    assert b"bb(Q)" in (root / DRAFT).read_bytes()
    exported = root / (DRAFT + ".bib")
    assert b"Second Book" in exported.read_bytes()
    change(exported, "Second Book", "Personal Book")
    change(bib, "Second Book", "Third Book")
    before = snapshot(root)
    request(root, "error", action="sync")
    assert snapshot(root) == before


def plot_changes(root):
    entry, part = root / ENTRY, root / PART
    part.parent.mkdir(parents=True)
    entry.write_bytes(br"""\documentclass{amsart}
\usepackage{pgfplots}
\begin{document}
Introduction by Ada.

\input{sections/proof}
\end{document}
""")
    source = r"""% Changes to a curve must not flatten the figure.
\begin{figure}[htbp]
\begin{tikzpicture}
\begin{axis}[width=.85\textwidth,height=6cm,domain=-2:2,samples=50,
  ymin=0,ymax=2,xtick={-2,0,2},grid=major]
  \addplot[blue,thick] {exp(-20*(1-cos(deg(x-0.5)))^2/4)};
  \addlegendentry{first series}
  \addplot[red,dashed] {exp(-20*(1-cos(deg(x)))^2/4)};
  \addlegendentry{other series}
\end{axis}
\end{tikzpicture}
\caption{Curves.}
\end{figure}
""".replace("\n", "\r\n").encode()
    part.write_bytes(source)
    request(root, "applied", action="sync")
    draft = root / DRAFT
    change(draft, "exponential(-20.0", "exponential(-21.0")
    change(draft, "cos_rad(x - 0.5)", "cos_rad(x - 0.25)")
    change(draft, '"first series"', '"earlier blue series"')
    change(entry, "Introduction by Ada.", "A longer introduction by Ada.")
    incoming = entry.read_bytes()
    status = request(root, "tracked", DRAFT, "status")
    assert status["local"] and status["changed"] == [ENTRY]
    opts = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", DRAFT, **opts)
    assert plan["outgoing"]
    apply(root, "applied", plan, DRAFT, **opts)
    assert part.read_bytes() == source and entry.read_bytes() == incoming
    assert b"A longer introduction" in draft.read_bytes() and b"earlier blue series" in draft.read_bytes()
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"-20*", b"-21*", 1).replace(b"x-0.5", b"x-0.25")
    expected = expected.replace(b"first series", b"earlier blue series")
    assert part.read_bytes() == expected and entry.read_bytes() == incoming
    request(root, "clean")
    # A point outside the declared frame would turn the plot into a review item.
    change(draft, "exponential(-21.0", "exponential(21.0")
    before = snapshot(root)
    request(root, "error", DRAFT, "sync")
    assert before == snapshot(root)


def plot_coordinates(root):
    entry, draft = root / ENTRY, root / DRAFT
    entry.parent.mkdir(parents=True)
    original = r"""\documentclass{amsart}
\usepackage{pgfplots}
\begin{document}
First paragraph.

\begin{tikzpicture}
  \begin{axis}[width=10cm, height=6cm, domain=-2:2, ymin=0, ymax=2,
    xlabel={$x$}, ylabel=Density, xtick={-1,0,1}, xticklabels={Left,Here,Right}]
    \addplot[blue,thick] coordinates {(-1,0.2) (0,0.95) (1,+0.200)};
    \addlegendentry{Line}
    \addplot[only marks,mark=*,red] coordinates {
      (-1.00,.5) (0,1.00) % duplicate (-1,0.5) in a comment
      (-1, 0.5) (1,0.25)
    };
    \addlegendentry{Results}
  \end{axis}
\end{tikzpicture}
\end{document}
""".replace("\n", "\r\n").encode()
    entry.write_bytes(original)
    request(root, "applied", action="sync")
    assert "pt(-1, 0.5), pt(0, 1), pt(-1, 0.5),\n" in draft.read_text()
    for old, new in [
        ("First paragraph.", "New paragraph."),
        ('label = "x"', 'label = "t"'),
        ('label = "Density"', 'label = "Mean, density"'),
        ("pt(0, 0.95)", "pt(0, 0.9)"),
        ("pt(0, 1), pt(-1, 0.5)", "pt(0, 1), pt(-1, 0.625)"),
        ("pt(1, 0.25)", "pt(1.25, 0.125)"),
        ('"Results"', '"Measurements"'),
    ]:
        change(draft, old, new)
    request(root, "applied", DRAFT, "sync")
    expected = original.replace(b"First", b"New").replace(b"{$x$}", b"{$t$}")
    expected = expected.replace(b"=Density", b"={Mean, density}").replace(b"0.95", b"0.9")
    expected = expected.replace(b"(-1, 0.5) (1,0.25)", b"(-1, 0.625) (1.25,0.125)")
    assert entry.read_bytes() == expected.replace(b"{Results}", b"{Measurements}")
    request(root, "clean")
    change(draft, "pt(1.25, 0.125)", "pt(2.5, 0.125)")
    before = snapshot(root)
    request(root, "error", DRAFT, "sync")
    assert before == snapshot(root)


def example_plot(root):
    original = (Path(__file__).resolve().parents[1] / "examples/tex-sync-plot/main.tex").read_bytes()
    entry, draft = root / ENTRY, root / DRAFT
    entry.parent.mkdir(parents=True)
    entry.write_bytes(original)
    before = snapshot(root)
    request(root, "preview", ENTRY, "preview")
    assert before == snapshot(root)
    request(root, "applied", action="sync")
    assert (entry.parent / "main.yu.bib").is_file() and not (entry.parent / "curves.bib").exists()
    assert r"\proof:" in draft.read_text() and "$. Equality holds" in draft.read_text()
    assert 'label = "x", -2.4, 2.4,' in draft.read_text()
    assert r"graph_on(frame, -2, 2, 100, \x -> exponential(" in draft.read_text()
    change(draft, "-2.0 * square(x)", "-3.0 * square(x)")
    change(draft, '"Narrow"', '"Narrower"')
    change(draft, 'label = "Height"', 'label = "Value"')
    request(root, "applied", DRAFT, "sync")
    expected = original.replace(b"-2*x", b"-3*x").replace(b"{Narrow}", b"{Narrower}")
    assert entry.read_bytes() == expected.replace(b"ylabel={Height}", b"ylabel={Value}")
    request(root, "clean")


def self_contained_bib(root):
    entry = root / ENTRY
    entry.parent.mkdir(parents=True)
    source = br"""\begin{filecontents*}[overwrite]{\jobname-local.bib}
@book{key, author={Ada}, title={First Book}, year={2020}}
\end{filecontents*}
\documentclass{amsart}
\begin{document}
A short introduction.

Here is \cite{key}.
\bibliography{main-local}
\end{document}
"""
    entry.write_bytes(source)
    (root / "index.bib").write_bytes(b"@book{key, title={Unrelated}}\n")
    request(root, "applied", action="sync")
    bib = root / (DRAFT + ".bib")
    assert b"First Book" in bib.read_bytes() and b"Unrelated" not in bib.read_bytes()
    assert entry.read_bytes() == source
    change(root / DRAFT, "short introduction", "longer introduction")
    request(root, "applied", DRAFT, "sync")
    assert entry.read_bytes() == source.replace(b"short introduction", b"longer introduction")
    change(entry, "First Book", "New Edition")
    status = request(root, "tracked", DRAFT, "status")
    assert set(status["changed"]) == {ENTRY}
    automatic = dict(paired_only=True, follow=status["version"])
    apply(root, "applied", request(root, "ready", **automatic), **automatic)
    assert b"New Edition" in bib.read_bytes() and b"longer introduction" in (root / DRAFT).read_bytes()
    assert not (entry.parent / "main-local.bib").exists()
    request(root, "clean", DRAFT)


def preview(root):
    fixture(root)
    style, bib = "原稿/mylocal.sty", "原稿/refs.bib"
    (root / style).write_text(r"\newcommand{\A}{\mathbb{R}}", encoding="utf8")
    (root / bib).write_text("@book{a,title={Original}}\n", encoding="utf8")
    # The disk copy does not include the chapter yet.
    change(root / ENTRY, r"\input{sections/proof}", "Unused.")
    saved = snapshot(root)
    main = DOCUMENT.replace(r"\usepackage", r"\usepackage{mylocal}" + "\n" + r"\usepackage")
    main = main.replace(r"\end{document}", r"Here is $\A$ and \cite{a}.\bibliography{refs}\end{document}")
    dirty = {ENTRY: main, PART: PROOF.replace("Last", "Unsaved"),
             style: r"\newcommand{\A}{\mathbb{Q}}", bib: "@book{a,title={Updated}}\n"}
    def inspect(path=PART, **extra):
        return request(root, "preview", path, "preview", buffers=dirty, **extra)
    result = inspect()
    assert result["entry"] == ENTRY and result["draft"] == DRAFT
    assert set(dirty) <= set(result["inputs"])
    draft = result["files"]["main.yu"]
    assert "Unsaved paragraph" in draft and "bb(Q)" in draft
    assert "Updated" in result["files"]["main.yu.bib"]
    assert result["originals"][PART] == dirty[PART]
    pdf = inspect(format="pdf")
    assert pdf["entry"] == ENTRY and sorted(pdf["inputs"]) == sorted(result["inputs"])
    assert "files" not in pdf and base64.b64decode(pdf["pdf"], validate=True).startswith(b"%PDF-")
    assert result["spans"][PART] and result["spans"][ENTRY]
    for path, spans in result["spans"].items():
        for a, b, c, d in spans:
            assert dirty[path].encode()[a:b] == draft.encode()[c:d]
    assert result["literal_commands"] == pdf["literal_commands"] == 0
    dirty[PART] += "\n\n" + r"\LegacyIndicator{word} and \LegacyIndicator{test}."
    for form in (inspect(), inspect(format="pdf")):
        assert form["literal_commands"] == 2 and not form["raw"]
    assert snapshot(root) == saved
    dirty[ENTRY] = main.replace(r"\input{sections/proof}", "Separate.")
    assert inspect()["entry"] == PART
    dirty[PART] = DOCUMENT.replace(r"\input{sections/proof}", "Independent.")
    assert inspect()["entry"] == PART
    for name in ("../outside.tex", "原稿/../outside.tex", "原稿/missing.tex", MAP):
        request(root, "error", action="preview", buffers={name: "ignored"})
    request(root, "error", path="../outside.tex", action="preview")
    request(root, "error", action="preview", buffers={PART:"\x00"})
    request(root, "error", action="preview", format="write")
    # CLI previews may write a new PDF but cannot replace the author's PDF.
    target = root / "原稿/main.pdf"
    cmd = [SERVER, "--tex-preview", "--root", root, root / ENTRY]
    assert subprocess.check_output(cmd, timeout=120).startswith(b"%PDF-")
    # A command launched outside the project can use --root relative
    # paths, including when an unrelated directory has a namesake.
    relative = [SERVER, "--tex-preview", "--root", root, ENTRY]
    assert subprocess.check_output(relative, cwd=root.parent, timeout=120).startswith(b"%PDF-")
    cmd += ["--output", target]
    subprocess.run(cmd, check=True, timeout=120)
    assert target.read_bytes().startswith(b"%PDF-")
    target.write_bytes(b"Keep the author's original")
    assert subprocess.run(cmd, capture_output=True, timeout=120).returncode
    assert target.read_bytes() == b"Keep the author's original"
    target.unlink()
    assert snapshot(root) == saved


def included_targets(root):
    # Only active inputs supply forward search. The inverse anchors still
    # belong to the file containing the printed words. An intermediate
    # file may consist of a single input with no final newline.
    root.mkdir()
    main = "% 原稿\r\n" + r"""\documentclass{article}
\begin{document}
\IfFileExists{outer.tex}{%
  \input{outer.tex}%
}{%
  \input{fallback.tex}%
}
\end{document}
"""
    middle = r"\input{inner}"
    for path, text in [
        ("main.tex", main), ("outer.tex", middle), ("inner.tex", "Earlier wording."),
        ("fallback.tex", "Should not be printed."),
    ]:
        (root / path).write_bytes(text.encode())
    before = snapshot(root)
    result = request(root, "preview", "main.tex", "preview", buffers={"inner.tex": "Changed wording."})
    draft = result["files"]["main.yu"].encode()
    assert "fallback.tex" not in result["inputs"]
    assert result["originals"]["outer.tex"] == middle
    [parent] = result["includes"]["main.tex"]
    [child] = result["includes"]["outer.tex"]
    assert main.encode()[parent[0]:parent[1]] == br"\input{outer.tex}"
    assert child[:2] == [0, len(middle)] and child[2:] == parent[2:]
    assert draft[child[2]:child[3]].startswith(b"Changed")
    assert any(start == child[2] for _, _, start, _ in result["spans"]["inner.tex"])
    assert "outer.tex" not in result["commands"]
    assert before == snapshot(root)

    (root / "outer.tex").unlink()
    fallback = request(root, "preview", "main.tex", "preview")
    [site] = fallback["includes"]["main.tex"]
    assert main.encode()[site[0]:site[1]] == br"\input{fallback.tex}"
    assert "outer.tex" not in fallback["originals"]
    assert fallback["files"]["main.yu"].encode()[site[2]:site[3]].startswith(b"Should")

    # Include the very same bytes on two pages. Only the printed copies
    # receive destinations, even with a literal delimiter before a word.
    repeated = r"""\documentclass{article}
\begin{document}
\input{inner}
\newpage
\include{inner}
\input{silent}
\end{document}
"""
    (root / "silent.tex").write_text("% No printed text.\n")
    (root / "inner.tex").write_text("[A sentence.]\n")
    (root / "main.tex").write_bytes(repeated.encode())
    before = snapshot(root)
    both = request(root, "preview", "main.tex", "preview")
    first, second = both["includes"]["main.tex"]
    assert first[2] < second[2]
    for call, site in [(br"\input{inner}", first), (br"\include{inner}", second)]:
        assert repeated.encode()[site[0]:site[1]] == call
        assert both["files"]["main.yu"].encode()[site[2]:site[3]].startswith(b"A")
    assert before == snapshot(root)

    # A long book can print one source section in two parallel readings.
    # There are no unique words in the shared section. Both calls must
    # reach the corresponding printed copy and link back to the same bytes.
    chapter = "共通の節から読み進める。異なる順番で同じ段落を確認する。\n"
    (root / "inner.tex").write_text(chapter)
    tail = ("甲" * 17000 + "\n").encode()
    (root / "main.tex").write_bytes(repeated.encode().replace(br"\end{document}", tail + br"\end{document}"))
    before = snapshot(root)
    long = request(root, "preview", "inner.tex", "preview")
    assert before == snapshot(root)
    draft = long["files"]["main.yu"].encode()
    first, second = long["includes"]["main.tex"]
    assert first[2] < second[2]
    word = "同じ段落".encode()
    offset = chapter.encode().index(word)
    for site, start in [(first, draft.index(word)), (second, draft.rindex(word))]:
        assert site[2] + offset == start
        assert any(a <= offset < b and c + offset - a == start
                   for a, b, c, _ in long["spans"]["inner.tex"])

    # Only one physical source exists. Changing just the first rendering
    # would silently change the second too. Keep the author's files intact.
    request(root, "applied", "main.tex", "sync")
    original = (root / "main.yu").read_bytes()
    incoming = "読者が同じ段落".encode()
    (root / "inner.tex").write_bytes(chapter.encode().replace(word, incoming))
    request(root, "applied", "inner.tex", "sync")
    revised = (root / "main.yu").read_bytes()
    assert revised == original.replace(word, incoming)
    (root / "main.yu").write_bytes(revised.replace(incoming, word, 1))
    before = snapshot(root)
    rejected = request(root, "error", "main.yu", "sync")
    assert before == snapshot(root)
    assert "inner.tex" in rejected["error"] and "再掲" in rejected["error"]
    (root / "main.yu").write_bytes(original)
    request(root, "applied", "main.yu", "sync")
    assert (root / "inner.tex").read_bytes() == chapter.encode()
    request(root, "clean", "main.yu")


def relative_paths(root):
    fixture(root)
    outside = root.parent / "main.tex"
    outside.write_text("Unrelated", encoding="utf8")
    check = [SERVER, "--tex-sync", "--check", "--root", root, ENTRY]
    original = snapshot(root)
    assert DRAFT.encode() in subprocess.check_output(check, cwd=root.parent, timeout=120)
    assert DRAFT.encode() in subprocess.check_output(check[:-1] + [root.name + "/" + ENTRY],
                                                     cwd=root.parent, timeout=120)
    assert DRAFT.encode() in subprocess.check_output(check[:-1] + ["main.tex"],
                                                     cwd=root / "原稿", timeout=120)
    assert subprocess.run(check[:-1] + [outside], cwd=root.parent, capture_output=True,
                          timeout=120).returncode != 0
    assert snapshot(root) == original
    (root / "main.tex").write_bytes(DOCUMENT.encode())
    before = snapshot(root)
    # Both root/main.tex and root/原稿/main.tex now exist. Never choose
    # between two different manuscripts for a write.
    ambiguous = [SERVER, "--tex-sync", "--root", root, "main.tex"]
    result = subprocess.run(ambiguous, cwd=root / "原稿", capture_output=True, timeout=120)
    assert result.returncode != 0 and "絶対パス".encode() in result.stderr
    assert snapshot(root) == before and outside.read_bytes() == b"Unrelated"


def external_labels(root):
    """A comment can explain an unresolved xr key but cannot redefine it."""
    root.mkdir()
    entry, draft = "main.tex", "main.yu"
    sidecar = root / "main.yu.map.json"
    original = br"""\documentclass{amsart}
\externaldocument[P-]{other/paper}
\begin{document}
See \ref{P-sec:previous}.
\end{document}
"""
    (root / entry).write_bytes(original)
    other = root / "other"
    other.mkdir()
    (other / "paper.tex").write_bytes(br"""\documentclass{amsart}
\begin{document}\input{chapter}\end{document}
""")
    chapter = other / "chapter.tex"
    data = b"% v2: sec:previous\r\n" + br"\section{New title}\label{sec:current}"
    chapter.write_bytes(data)
    request(root, "applied", entry, "sync")
    project = json.loads(sidecar.read_bytes())["project"]
    assert project["external_reference_hints"] == {"P-sec:previous": [
        {"version": "v2", "line": 1, "path": "other/chapter.tex", "nearby_label": "sec:current"},
    ]}
    assert "外部参照: P-sec:previous" in project["pending"]
    assert br'\external_ref("P-sec:previous","??")' in (root / draft).read_bytes()
    request(root, "clean", draft)
    # A coauthor restores the old label. Following the change removes stale
    # hints without rewriting the external chapter or the referring source.
    revised = data.replace(b"sec:current", b"sec:previous")
    chapter.write_bytes(revised)
    status = request(root, "tracked", draft, "status")
    assert status["changed"] == ["other/chapter.tex"]
    automatic = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", draft, **automatic)
    assert not any(item["path"].endswith(".tex") for item in plan["files"])
    apply(root, "applied", plan, draft, **automatic)
    project = json.loads(sidecar.read_bytes())["project"]
    assert "external_reference_hints" not in project and not project["pending"]
    assert br'\external_ref("P-sec:previous","1")' in (root / draft).read_bytes()
    assert chapter.read_bytes() == revised and (root / entry).read_bytes() == original
    request(root, "clean", draft)


def long_listing_path(root):
    root.mkdir(parents=True)
    path = "examples/" + "abc123" * 18 + "/trial.py"
    tex, yu = root / "paper.tex", root / "paper.yu"
    original = rf"""\documentclass[11pt]{{ltjsarticle}}
\usepackage{{listings}}
\begin{{document}}
The source remains editable.

\lstinputlisting[language=Python,firstline=2,lastline=2]{{{path}}}
\end{{document}}
""".encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text(encoding="utf8")
    assert text.count("xurl=true") == 1 and path in text, text
    request(root, "clean", yu.name, "sync")
    code = root / path
    code.parent.mkdir(parents=True)
    code.write_bytes(b"skip this\nresult = 123\nskip this\n")
    status = request(root, "tracked", yu.name, "status")
    assert path in status["changed"]
    request(root, "applied", yu.name, "sync")
    restored = yu.read_text(encoding="utf8")
    assert "xurl=" not in restored and path not in restored, restored
    assert "result = 123" in restored and "skip this" not in restored, restored
    assert tex.read_bytes() == original
    assert not json.loads((root / "paper.yu.map.json").read_bytes())["project"]["pending"]
    request(root, "clean", tex.name, "sync")


def late_inputs(root):
    # The author moved writing/results to papers/results before sending
    # the data, local style and figure to the coauthor.
    entry = "papers/results/main.tex"
    draft, sidecar = entry[:-3] + "yu", entry[:-3] + "yu.map.json"
    values = "papers/results/generated/values.inc"
    image = "papers/results/generated/plot.png"
    style = "papers/results/styles/notation.sty"
    code = "papers/results/reference/demo.m"
    source = br"""\documentclass[11pt]{amsart}
\usepackage{graphicx}
\usepackage{styles/notation}
\input{writing/results/generated/values.inc}
\begin{document}
\section{Results}
This paragraph stays editable.

Release \BuildVersion, error \MaxError{} ppm.

\begin{table}[ht]
\centering
\small\resizebox{\textwidth}{!}{%
\begin{tabular}{lrr}
\hline
model & time & max\\
 & seconds & ppm\\
\hline
\GeneratedRows
\hline
\end{tabular}%
}
\end{table}
\includegraphics{writing/results/generated/plot}
\lstinputlisting[language=Matlab,firstline=2,lastline=2]{reference/demo.m}
\end{document}
"""
    data = br"""\newcommand{\BuildVersion}{3.12.3}
\newcommand{\MaxError}{2.50}
\newcommand{\GeneratedRows}{%
First $x$ & 1.2 & 0.50\\
Second & 3.4 & 2.50\\
}
"""
    png = base64.b64decode(runpy.run_path(str(Path(__file__).with_name("test-v3.py")))["PNG"])
    (root / entry).parent.mkdir(parents=True)
    (root / entry).write_bytes(source)
    request(root, "applied", entry, "sync")
    expected = {values, image, style, code}
    before = request(root, "tracked", draft, "status")
    assert not before["changed"] and not before["missing"]
    assert expected <= set(before["inputs"])
    assert expected <= set(request(root, "preview", entry, "preview")["inputs"])
    request(root, "clean", entry)
    saved = (root / sidecar).read_bytes()
    previous = json.loads(saved)
    assert expected <= set(previous["project"].pop("awaiting_inputs"))
    # An older map has only missing_inputs and the literal figure request.
    (root / sidecar).write_text(json.dumps(previous), encoding="utf8")
    legacy = request(root, "tracked", draft, "status")
    assert {values, image, code} <= set(legacy["inputs"]) and not legacy["changed"]
    assert "reference/demo.m" not in legacy["inputs"]
    (root / sidecar).write_bytes(saved)
    change(root / draft, "stays editable", "has local edits")
    for name, content in [(image, png), (values, data), (style, br"\newcommand{\XY}{Z}"),
                          (code, b"omitted\nlocaldata = 42\nomitted\n")]:
        path = root / name
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(content)
    status = request(root, "tracked", draft, "status")
    assert status["local"] and not status["missing"]
    assert set(status["changed"]) == expected
    automatic = dict(paired_only=True, follow=status["version"])
    plan = request(root, "ready", draft, **automatic)
    change(root / values, "3.12.3", "3.12.4")
    before = snapshot(root)
    apply(root, "error", plan, draft, **automatic)
    assert snapshot(root) == before
    automatic["follow"] = request(root, "tracked", draft, "status")["version"]
    plan = request(root, "ready", draft, **automatic)
    assert plan["outgoing"] and not any(f["path"] in expected | {entry} for f in plan["files"])
    apply(root, "applied", plan, draft, **automatic)
    assert (root / entry).read_bytes() == source
    text = (root / draft).read_text(encoding="utf8")
    assert "This paragraph has local edits." in text
    assert "Release 3.12.4, error 2.50 ppm." in text
    assert r"\table(width=100, size=9)[l,r,r]:" in text
    assert r"\row[ & seconds & ppm]" in text
    assert "First $ x $ & 1.2 & 0.50" in text and "Second & 3.4 & 2.50" in text
    assert "main-figure-1.png" in text and "GeneratedRows" not in text
    assert "localdata" in text and "omitted" not in text
    assert not json.loads((root / sidecar).read_bytes())["project"]["pending"]
    after = request(root, "tracked", draft, "status")
    assert after["local"] and not after["changed"] and not after["missing"]
    request(root, "applied", draft, "sync")
    assert (root / entry).read_bytes() == source.replace(b"stays editable", b"has local edits")
    request(root, "clean", entry)
    (root / values).unlink()
    lost = request(root, "tracked", draft, "status")
    assert lost["missing"] == [values]
    request(root, "error", draft, paired_only=True, follow=lost["version"])


def moved_figures(root):
    # Only the source and the files referenced by the project travel with
    # a coauthor. A formerly occupied filename may now be available.
    fixture(root)
    image = base64.b64decode(runpy.run_path(str(Path(__file__).with_name("test-v3.py")))["PNG"])
    folder = (root / ENTRY).parent
    (folder / "plot.png").write_bytes(image)
    original = root / ENTRY
    change(original, r"\begin{document}", "\\usepackage{graphicx}\n\\begin{document}")
    change(original, r"\input{sections/proof}", r"\includegraphics{plot.png}")
    other = folder / "main-figure-1.png"
    other.write_bytes(b"unrelated")
    exported = folder / "main-figure-2.png"
    request(root, "applied", action="sync")
    assert exported.read_bytes() == image and other.read_bytes() == b"unrelated"
    assert exported.name in (root / DRAFT).read_text(encoding="utf-8")
    other.unlink()
    before = snapshot(root)
    request(root, "clean")
    request(root, "clean", action="sync")
    assert snapshot(root) == before
    change(root / DRAFT, "short paragraph", "revised paragraph")
    request(root, "applied", DRAFT, "sync")
    assert b"revised paragraph" in original.read_bytes()
    assert not other.exists() and exported.read_bytes() == image
    request(root, "clean")


def sketch_coordinates(root):
    fixture(root)
    main, draft = (root / p for p in (ENTRY, DRAFT))
    source = r"""\documentclass[11pt]{amsart}
\usepackage{tikz}
\begin{document}
\begin{figure}[htbp]\centering
  \begin{tikzpicture}
    \draw (0,0) -- (4,0); % Retain a comment after the base.
    \draw (0,0) -- (0,3);
    \draw (0,3) -- (4,0);
  \end{tikzpicture}
  \caption{A triangle.}\label{fig:sides}
\end{figure}
\end{document}
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    text = draft.read_text(encoding="utf-8")
    assert r"\sketch:" in text and text.count(r"\segment(") == 3
    # Only move one of two coincident endpoints. Keep the other line
    # untouched and merge the coauthor's caption edit.
    change(draft, "(4, 0)", "(6, 0)")
    change(main, "A triangle.", "An open triangle.")
    request(root, "applied", DRAFT, "sync")
    expected = source.replace(b"(4,0)", b"(6,0)", 1).replace(b"A triangle.", b"An open triangle.")
    assert main.read_bytes() == expected, main.read_bytes()
    assert "An open triangle." in draft.read_text(encoding="utf-8")
    change(main, "(0,3)", "(0,2.5)")
    request(root, "applied", DRAFT, "sync")
    assert draft.read_text(encoding="utf-8").count("(0, 2.5)") == 1
    request(root, "clean", DRAFT)


def picture(root):
    # In a long document the text on a pin is shorter than a matching
    # phrase. The caption deliberately repeats it.
    fixture(root)
    source = r"""\documentclass{amsart}
\usepackage{tikz}
\begin{document}
\begin{figure}
\begin{tikzpicture}[scale=0.9]
  \coordinate (A) at (30:2);
  \node[below] at (90:1.6) {Arm~$1$};
  \node[below] at (180:1.6) {Arm~$2$};
  \draw[->,shorten >=3pt] (0,0) -- (A) node[pos=0.4,above,sloped] {$(s-\lambda/2)$};
  \fill (A) circle (1.4pt) node[right] {final point};
  \node[anchor=west,fill=white] at (0.1,-0.2) {base point}; % author's label
\end{tikzpicture}
\caption{The base point and the final point.}
\end{figure}
"""
    spokes = "".join(rf"  \draw (0,0) -- ({a}:1);" + "\n" for a in range(0, 360, 12))
    source = source.replace(r"  \coordinate", spokes + r"  \coordinate")
    source += "Paragraph. " * 8500 + "\n" + r"\end{document}" + "\n"
    original = root / ENTRY
    original.write_bytes(source.encode())
    data = request(root, "preview", action="preview")
    projected = data["files"]["main.yu"]
    assert r"\sketch(" in projected and "turn=-30" in projected
    for name in ("base point", "final point"):
        left = source.encode().index(("{" + name + "}").encode()) + 1
        right = projected.encode().index(("[" + name + "]").encode()) + 1
        assert any(a <= left and left + len(name) <= b and c + left - a == right
                   for a, b, c, _ in data["spans"][ENTRY]), name
    request(root, "applied", action="sync")
    draft = root / DRAFT
    change(draft, "[Arm\u00a0$ 2 $]", "[Ray\u00a0$ 2 $]")
    change(draft, "[base point]", "[starting point]")
    change(draft, "[final point]", "[end point]")
    change(draft, "(s-lambda slash 2)", "(t-lambda slash 2)")
    result = request(root, "applied", DRAFT, "sync")
    expected = source.replace("{Arm~$2$}", "{Ray~$2$}")
    expected = expected.replace("{base point}", "{starting point}").replace(
        "{final point}", "{end point}").replace(r"(s-\lambda", r"(t-\lambda")
    assert original.read_bytes() == expected.encode()
    assert (Path(result["backup"]) / ENTRY).read_bytes() == source.encode()
    request(root, "clean", DRAFT)


def fragments(root):
    # No driver remains, but one edition has the exact ordered label
    # inventory. Read its declarations only and keep edits in this part.
    a, b, master = "part-01.tex", "part-02.tex", "archive/full.tex"
    first = r"\section{One}\label{a}\subsection{B}\label{b}\subsection{C}\label{c} Current $\World$. See \ref{f}."
    last = r"\section{Two}\label{d}\subsection{E}\label{e}\subsection{F}\label{f}"
    edition = (r"\documentclass{article}\newcommand{\World}{\mathbb{R}}\begin{document}"
               + first.replace("Current", "Obsolete") + last + r"\end{document}")
    (root / "archive").mkdir(parents=True)
    for name, text in [(a, first), (b, last), (master, edition)]:
        (root / name).write_bytes(text.encode())
    baseline = snapshot(root)
    dirty = {a: first.replace("Current", "編集中"), master: edition.replace("{R}", "{Q}")}
    view = request(root, "preview", a, "preview", buffers=dirty)
    assert view["entry"] == a and set(view["inputs"]) == {a, b, master}
    assert view["originals"] == {a: dirty[a]} and view["spans"][a]
    draft = view["files"]["part-01.yu"]
    assert "編集中" in draft and "Obsolete" not in draft and "bb(Q)" in draft and not view["raw"]
    # A change in another open buffer can invalidate the match.
    dirty[b] = last.replace("{e}", "{a}")
    assert request(root, "preview", a, "preview", buffers=dirty)["inputs"] == [a]
    assert snapshot(root) == baseline
    apply(root, "applied", request(root, "ready", a), a)
    change(root / "part-01.yu", "Current", "Edited")
    apply(root, "applied", request(root, "ready", a), a)
    assert (root / a).read_bytes() == first.replace("Current", "Edited").encode()
    assert all((root / p).read_bytes() == baseline[p] for p in (b, master))
    request(root, "clean", a)


def chapter_insertions(root):
    # The chapter title and its label are not part of the following paragraph.
    root.mkdir()
    main, part = root / "main.tex", root / "part.tex"
    source = br"""\documentclass[uplatex,dvipdfmx,11pt,openany]{jsbook}
\begin{document}
Introduction.
\input{part}
\end{document}
"""
    chapter = r"""\chapter{Notation and examples}
\label{chap:notation}

  観測に使う記号をまとめる．
  具体例を一つ示す．
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    part.write_bytes(chapter)
    request(root, "applied", "main.tex", "sync")
    yu = root / "main.yu"
    before = yu.read_bytes()
    change(main, "Introduction.", "Short introduction.")
    change(yu, "観測に", "まず、観測に")
    change(yu, "具体例を", "次に、具体例を")

    def insert(data):
        return data.replace("観測に".encode(), "まず、観測に".encode()).replace(
            "具体例を".encode(), "次に、具体例を".encode())

    request(root, "applied", "main.yu", "sync")
    assert main.read_bytes() == source.replace(b"Introduction.", b"Short introduction.")
    assert part.read_bytes() == insert(chapter)
    assert yu.read_bytes() == insert(before).replace(b"Introduction.", b"Short introduction.")
    request(root, "clean", "main.tex")


def nested_chapters(root):
    # Importing a section uses the enclosing document's definitions. Text
    # may belong to a deeper input, even if this file starts with \input.
    root.mkdir()
    files = {
        "main.tex": (r"\documentclass{article}\begin{document}"
                     r"\input{appendix}\input{after}\end{document}"),
        "appendix.tex": "\\input{index}\r\n\\section{Sources}\r\nCollected works.\r\n",
        "index.tex": "\\section{Old names}\r\nAn original index. % stay\r\n",
        "after.tex": "\\section{Next}\nOne other chapter.\n",
    }
    for name, source in files.items():
        (root / name).write_bytes(source.encode())
    request(root, "applied", "appendix.tex", "sync")
    info = json.loads((root / "appendix.yu.map.json").read_bytes())
    assert info["project"]["parent"] == "main.tex"
    expected = {"appendix.tex", "index.tex"}
    assert {s["path"] for s in info["sync"]["leaves"]} == expected
    paired = request(root, "positions", "appendix.yu", "positions")
    assert set(paired["originals"]) == set(paired["spans"]) == expected
    change(root / "appendix.yu", "original index", "revised index")
    request(root, "applied", "appendix.yu", "sync")
    for name, source in files.items():
        assert (root / name).read_bytes() == source.replace("original index", "revised index").encode()
    request(root, "clean", "appendix.yu")
    request(root, "unpaired", "after.tex", "status")


def sibling_chapters(root):
    # A chapter's parent supplies macros, numbers and labels. This dependency
    # list also contains its siblings. None of them are included in that draft.
    folder = root / "papers"
    folder.mkdir(parents=True)
    master = "papers/master.tex"
    parts = ["papers/one.tex", "papers/two.tex", "papers/three.tex"]
    text = (r"\documentclass{amsart}\newcommand{\World}{\mathbb{R}}"
            r"\begin{document}\input{one}\input{two}\input{three}\end{document}")
    (root / master).write_bytes(text.encode())
    for i, path in enumerate(parts):
        paragraph = (r"\section{Chapter " + str(i + 1) + r"}\label{s" + str(i) + r"} "
                     + ["First", "Second", "Third"][i] + r" result in $\World$. See \ref{s2}.")
        (root / path).write_bytes(paragraph.encode())
    originals = snapshot(root)
    request(root, "applied", parts[0], "sync")
    first = folder / "one.yu"
    info = json.loads((folder / "one.yu.map.json").read_bytes())
    assert set(parts).issubset(info["project"]["inputs"])
    assert {s["path"] for s in info["sync"]["leaves"]} == {parts[0]}
    assert "bb(R)" in first.read_text(encoding="utf8")
    paired = request(root, "positions", "papers/one.yu", "positions")
    assert paired["entry"] == parts[0] and set(paired["spans"]) == {parts[0]}
    assert set(paired["originals"]) == {parts[0]} and not paired["includes"]
    before = snapshot(root)
    request(root, "unpaired", parts[1], "status")
    assert request(root, "clean", parts[1], paired_only=True)["entry"] == parts[1]
    assert snapshot(root) == before
    request(root, "applied", parts[1], "sync")
    assert first.read_bytes() == before["papers/one.yu"]
    assert "Second result" in (folder / "two.yu").read_text(encoding="utf8")
    # An actual parent still wins for the remaining unpaired chapter.
    request(root, "applied", master, "sync")
    plan = request(root, "clean", parts[2])
    assert plan["entry"] == master and not (folder / "three.yu").exists()
    assert request(root, "clean", parts[1])["entry"] == parts[1]
    assert all((root / path).read_bytes() == data for path, data in originals.items())


def saved_positions(root):
    fixture(root)
    request(root, "error", ENTRY, "positions")
    request(root, "applied", ENTRY, "sync")
    before = snapshot(root)
    # The route reads an existing pair. It must also work on a machine with
    # no typesetter installed, including after a move or a change to CRLF.
    env = dict(os.environ, FUZUKUE_YUMARK_CANVAS=str(root / "unused"))
    data = request(root, "positions", PART, "positions", env=env)
    assert data["entry"] == ENTRY and data["draft"] == DRAFT
    assert data["offsets"] == "utf8-bytes" and data["includes"][ENTRY]
    assert data["originals"] == {key: hashlib.sha256(before[key]).hexdigest()
                                 for key in (ENTRY, PART)}
    assert data["revision"] == hashlib.sha256(before[DRAFT]).hexdigest()
    command = [SERVER, "--tex-sync", "--positions", "--root", root, root / DRAFT]
    assert json.loads(subprocess.check_output(command, env=env)) == data
    assert subprocess.run(command + ["--check"], capture_output=True).returncode != 0
    for source, runs in data["spans"].items():
        for a, b, c, d in runs:
            assert before[source][a:b] == before[DRAFT][c:d]

    def locate(path, needle, encoding="utf-16"):
        text = (root / path).read_bytes().decode()
        prefix = text[:text.index(needle)]
        row = prefix.rsplit("\n", 1)[-1]
        column = len(row.encode()) if encoding == "utf-8" else len(row.encode("utf-16-le")) // 2
        return {"line": prefix.count("\n"), "character": column, "encoding": encoding}

    def jump(path, needle, encoding="utf-16"):
        cursor = locate(path, needle, encoding)
        result = request(root, "positions", path, "positions", position=cursor, env=env)
        assert "spans" not in result
        assert path in result["inputs"]
        assert result["opened_revision"] == hashlib.sha256((root / path).read_bytes()).hexdigest()
        return result["target"]

    def at(path, needle, encoding="utf-16"):
        p = locate(path, needle, encoding)
        return dict(line=p["line"], character=p["character"])

    # This is the invocation in the body, not the spelling in the preamble.
    tex = jump(DRAFT, "bb(R)")
    assert (tex["path"], tex["kind"], tex["start"]) == (ENTRY, "command", at(ENTRY, r"\R$"))
    assert jump(ENTRY, r"\R$")["start"] == at(DRAFT, "bb(R)")
    assert jump(ENTRY, "sections/proof")["kind"] == "include"
    body = jump(DRAFT, "answer")
    assert body["path"] == PART and body["start"] == at(PART, "answer")
    assert jump(PART, "answer", "utf-8")["start"] == at(DRAFT, "answer", "utf-8")
    assert jump(ENTRY, "Keep tabs") is None
    request(root, "error", ENTRY, "positions", position={"line": 900, "character": 0})
    request(root, "error", ENTRY, "sync", position={"line": 0, "character": 0})
    assert snapshot(root) == before

    draft = root / DRAFT
    draft.write_bytes(before[DRAFT].replace(b"\n", b"\r\n"))
    modified = snapshot(root)
    request(root, "error", ENTRY, "positions")
    assert snapshot(root) == modified
    request(root, "applied", DRAFT, "sync")
    x = request(root, "positions", DRAFT, "positions")
    a, b, c, d = x["commands"][ENTRY][0]
    assert before[ENTRY][a:b] == br"\R" and draft.read_bytes()[c:d] == b"bb(R)"
    assert jump(DRAFT, "bb(R)")["start"] == at(ENTRY, r"\R$")
    change(root / PART, "answer", "conclusion")
    modified = snapshot(root)
    request(root, "error", DRAFT, "positions")
    assert snapshot(root) == modified


def table_widths(root):
    root.mkdir()
    master, part = "main.tex", "frames.tex"
    (root / master).write_bytes(br"""\documentclass{beamer}
\usepackage{array,tabularx}
\begin{document}
\input{frames}
\end{document}
""")
    slide = r"""\begin{frame}{Widths}
% Sample \begin{tabularx}{\linewidth}{p{3.1cm}X}
\iffalse
\begin{tabularx}{\linewidth}{p{3.1cm}X}
Hidden & Leave alone
\end{tabularx}
\fi
\begin{tabularx}{\linewidth}{@{}>{\bfseries}p{1.25cm}X>{\raggedleft\arraybackslash}p{3.1cm}@{}}
Title & Content & Value\\
Units & Local & Sunset
\end{tabularx}

\begin{tabularx}{\linewidth}{p{3.1cm}X}
Duplicate & Another example
\end{tabularx}
\end{frame}
""".replace("\n", "\r\n").encode()
    (root / part).write_bytes(slide)
    request(root, "applied", master, "sync")
    saved = (root / master).read_bytes()
    draft = root / "main.yu"
    change(draft, "X,r:31mm]", "X,r:35.1mm]")
    change(draft, "Content", "Contents")
    change(root / part, "Another example", "Remote edit")
    plan = request(root, "ready", draft.name)
    assert (root / part).read_bytes() == slide.replace(b"Another example", b"Remote edit")
    apply(root, "applied", plan, draft.name)
    expected = slide.replace(b"Another example", b"Remote edit").replace(b"p{3.1cm}@{}", b"p{3.51cm}@{}")
    expected = expected.replace(b"Content", b"Contents")
    assert (root / part).read_bytes() == expected
    assert b"Remote edit" in draft.read_bytes() and b"X,r:35.1mm]" in draft.read_bytes()
    assert (root / master).read_bytes() == saved
    request(root, "clean", part)
    change(root / part, "{3.51cm}", "{3.25cm}")
    request(root, "applied", part, "sync")
    assert b"X,r:32.5mm]" in draft.read_bytes()
    request(root, "clean", master)
    change(draft, "X,r:32.5mm]", "X,r:25%]")
    unchanged = snapshot(root)
    error = request(root, "error", master, "sync")
    assert "列幅" in error["error"] and snapshot(root) == unchanged


def inference_rules(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = br"""\documentclass[11pt]{article}
\usepackage{amssymb,mathpartir}
\begin{document}
Compare $\emptyset$ with $\varnothing$. % keep this comment
\begin{mathpar}
\inferrule*[Right=Var]{P \\ Q}{R_{\varnothing}} \qquad
\inferrule*[Right=Lam]{A}{B}
\end{mathpar}
An observation.
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text()
    for value in ("emptyset", "emptyset.alt", "infer(premises(", '"Var") wide infer(', '"Lam")'):
        assert value in text, text
    assert tex.read_bytes() == source
    change(yu, '"Var")', '"Lookup")')
    change(yu, "P;", "X;")
    change(yu, "emptyset.alt", "emptyset")
    change(yu, "emptyset.alt", "emptyset")
    change(tex, "An observation.", "Two observations.")
    plan = request(root, "ready", yu.name)
    remote = source.replace(b"An observation.", b"Two observations.")
    assert tex.read_bytes() == remote
    apply(root, "applied", plan, yu.name)
    expected = remote.replace(br"Right=Var]{P", br"Right=Lookup]{X").replace(br"\varnothing", br"\emptyset")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert "Two observations." in yu.read_text()
    request(root, "clean", tex.name)
    change(tex, r"Right=Lam]{A}{B}", r"Right=Abs]{A}{\varnothing}")
    request(root, "applied", tex.name, "sync")
    assert '"Abs")' in yu.read_text() and "emptyset.alt" in yu.read_text()
    request(root, "clean", yu.name)


def empty_set_indices(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = br"""\documentclass{amsart}
\usepackage{amssymb}
\newcommand{\SepScale}{S}
\newcommand{\vL}{L}
\begin{document}
\begin{equation}\label{eq:scale}
\SepScale_{N,\varnothing}(X;\vL_\varnothing\mid Y) = S_\emptyset
\end{equation}
See \eqref{eq:scale}. % keep this comment
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text()
    assert text.count("emptyset.alt") == 2 and text.count("emptyset") == 3, text
    assert r"\literal" not in text and r"\paren_ref:eq_scale;" in text, text
    assert tex.read_bytes() == source
    change(yu, "emptyset.alt", "emptyset")
    change(yu, "emptyset.alt", "emptyset")
    request(root, "applied", yu.name, "sync")
    expected = source.replace(br"\varnothing", br"\emptyset")
    assert tex.read_bytes() == expected, tex.read_bytes()
    request(root, "clean", tex.name)
    change(tex, r"\vL_\emptyset", r"\vL_\varnothing")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text().count("emptyset.alt") == 1, yu.read_text()
    request(root, "clean", yu.name)


def section_signs(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = r"""\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
\section*{\S4. Examples}
See \S4. Keep §6. % sign
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    assert yu.read_text().count(r"\section_sign;4") == 2, yu.read_text()
    change(yu, r"See \section_sign;4", r"See \section_sign;8")
    change(tex, "Examples", "Methods")
    request(root, "applied", yu.name, "sync")
    expected = source.replace(br"See \S4", br"See \S8").replace(b"Examples", b"Methods")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert r"\section_sign;4. Methods" in yu.read_text()
    assert r"See \section_sign;8. Keep §6." in yu.read_text()
    request(root, "clean", tex.name, "sync")


def japanese_dashes(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = r"""\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
\section*{A–B}
See 1–2 and 3--4. % widths
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    assert r"A\ja_dash;B" in yu.read_text()
    assert r"1\ja_dash;2 and 3–4" in yu.read_text()
    change(yu, r"1\ja_dash;2", r"1\ja_dash;8")
    change(tex, "A–B", "A–C")
    request(root, "applied", yu.name, "sync")
    expected = source.decode().replace("A–B", "A–C").replace("1–2", "1–8")
    assert tex.read_bytes() == expected.encode(), tex.read_bytes()
    assert r"A\ja_dash;C" in yu.read_text()
    assert r"1\ja_dash;8 and 3–4" in yu.read_text()
    request(root, "clean", tex.name, "sync")


def spread_table(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = br"""\documentclass[uplatex,dvipdfmx]{jsarticle}
\begin{document}
\begin{center}
\begin{tabular*}{\linewidth}{@{}l@{\extracolsep{\fill}}ll@{}}
\hline
First & Second & Third \\ % preserve
Here & There & Elsewhere \\
\hline
\end{tabular*}
\end{center}
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    assert r"\table(spread=100, padding=6)[l,l,l]" in yu.read_text(), yu.read_text()
    change(yu, "spread=100", "spread=80")
    change(tex, "Second", "Edited")
    request(root, "applied", yu.name, "sync")
    expected = source.replace(br"\linewidth", br"0.8\linewidth").replace(b"Second", b"Edited")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert "Edited" in yu.read_text() and "spread=80" in yu.read_text()
    request(root, "clean", tex.name, "sync")
    change(tex, r"0.8\linewidth", r".95\linewidth")
    change(yu, "Elsewhere", "Last")
    request(root, "applied", tex.name, "sync")
    updated = expected.replace(b"0.8", b".95").replace(b"Elsewhere", b"Last")
    assert tex.read_bytes() == updated, tex.read_bytes()
    assert "spread=95" in yu.read_text() and "Last" in yu.read_text()
    request(root, "clean", yu.name, "sync")


def table_overhang(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = r"""\documentclass[uplatex,dvipdfmx,10pt,a4paper]{jsarticle}
\usepackage[margin=25mm]{geometry}
\usepackage{longtable,array,xcolor}
\definecolor{memo}{RGB}{20,90,200}
\newcolumntype{B}{>{\raggedright\arraybackslash}p{0.60\linewidth}}
\newcolumntype{M}{>{\raggedright\arraybackslash\leavevmode\color{memo}\small}p{0.35\linewidth}}
\begin{document}
\section*{\S4では}
\S4では節記号と数字が続く。和文の§4も残す。
\begin{longtable}{BM}
\hline
問題 & 右の列の注記 \\ % first
\hline
$A\perp B$ と $A^{\bot}$ & 関係記号と添字 \\
\multicolumn{2}{l}{補足} \\
\hline
\end{longtable}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    style = r'\column_style(2, size=9, color="#145AC8")'
    text = yu.read_text()
    assert style in text and "│" not in text
    assert text.count(r"\section_sign;4では") == 2 and "和文の§4" in text
    assert r'\multicolumn(2, "left")' in text
    assert "A perp B" in text and "A^(bot)" in text
    assert not json.loads((root / "main.yu.map.json").read_text())["project"]["pending"]
    change(yu, "右の列の注記", "編集後の注記")
    change(tex, "関係記号と添字", "関係記号と上付き")
    request(root, "applied", yu.name, "sync")
    expected = source.replace("右の列の注記".encode(), "編集後の注記".encode()).replace(
        "関係記号と添字".encode(), "関係記号と上付き".encode())
    assert tex.read_bytes() == expected, tex.read_bytes()
    change(tex, r"\hline" + "\r\n" + r"\end{longtable}",
           "追加行 & 新しい注記 " + r"\\" + "\r\n" + r"\hline" + "\r\n" + r"\end{longtable}")
    request(root, "applied", tex.name, "sync")
    assert "追加行 & 新しい注記" in yu.read_text() and yu.read_text().count(style) == 1
    request(root, "clean", yu.name, "sync")


def column_styles(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = br"""\documentclass[uplatex,dvipdfmx,11pt,a4paper,landscape]{jsarticle}
\usepackage[truedimen,a4paper,landscape,margin=14mm]{geometry}
\usepackage{longtable,array,xcolor}
\definecolor{memo}{RGB}{20,90,200}
\newcolumntype{B}{>{\raggedright\arraybackslash}p{0.60\linewidth}}
\newcolumntype{M}{>{\raggedright\arraybackslash\leavevmode\color{memo}\small}p{0.35\linewidth}}
\begin{document}
\begin{longtable}{BM}
One & Note \\ % first
Two & More \\
\end{longtable}
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    style = r'\column_style(2, size=9, color="#145AC8")'
    assert yu.read_text().count(style) == 1, yu.read_text()
    change(yu, "One & Note", "One & Local")
    change(tex, "Two & More", "Two & Remote")
    request(root, "applied", yu.name, "sync")
    expected = source.replace(b"One & Note", b"One & Local").replace(b"Two & More", b"Two & Remote")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert "Two & Remote" in yu.read_text() and yu.read_text().count(style) == 1
    request(root, "clean", tex.name)
    change(yu, style, r'\column_style(2, size=8, color="#2F5980")')
    request(root, "applied", yu.name, "sync")
    expected = expected.replace(b"{20,90,200}", b"{47,89,128}").replace(br"\small", br"\footnotesize")
    assert tex.read_bytes() == expected, tex.read_bytes()
    request(root, "clean", tex.name)
    change(tex, r"\footnotesize", r"\small")
    change(tex, "Two & Remote", "Three & Third")
    request(root, "applied", tex.name, "sync")
    assert r'\column_style(2, size=9, color="#2F5980")' in yu.read_text(), yu.read_text()
    assert "Three & Third" in yu.read_text()
    request(root, "clean", yu.name)


def macro_table_rows(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = br"""\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{longtable,array,xcolor}
\definecolor{fix}{RGB}{200,40,40}
\newcolumntype{B}{>{\raggedright\arraybackslash}p{0.6\linewidth}}
\newcommand{\entry}[2]{#1 & #2\\[4pt]}
\newcommand{\divider}{\hline\noalign{\vskip4pt}}
\begin{document}
\begin{longtable}{Bp{0.3\linewidth}}
\entry{One\\Two}{Note}
\divider
\entry{\color{fix}Three}{After} % preserve
\end{longtable}
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    initial = yu.read_text()
    for part in (r'\table(centered=false, long="c")', 'One & ', 'Two & Note', 'space_after=', 'Three'):
        assert part in initial, initial
    change(yu, "Two & Note", "Two & Edit")
    change(tex, "{After}", "{Later}")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == source.replace(b"{Note}", b"{Edit}").replace(b"{After}", b"{Later}"), tex.read_bytes()
    assert "Later" in yu.read_text()
    change(tex, r"One\\Two", r"First\\Second")
    request(root, "applied", yu.name, "sync")
    assert "First & " in yu.read_text() and "Second & Edit" in yu.read_text()
    request(root, "clean", tex.name)


def spanning_cells(root):
    root.mkdir()
    tex = root / "main.tex"
    yu = root / "main.yu"
    original = br"""\documentclass{amsart}
\usepackage{array}
\begin{document}
\begin{tabular}{|l|p{38mm}|p{34mm}|}
\hline
Head & Type & Result \\
\hline
\multicolumn{2}{|l|}{\emph{Groups}} & \raggedleft Status \tabularnewline
\hline
One & \multicolumn{2}{ r|}{First} \\
\hline
Two & old & data \\
\hline
\end{tabular}
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text()
    assert r'\multicolumn(2, "left")' in text and r'\multicolumn(2, "right")' in text, text
    assert r'\aligned_cell("right")' in text, text
    change(yu, 'multicolumn(2, "left")', 'multicolumn(2, "center")')
    change(yu, 'multicolumn(2, "right")', 'multicolumn(2, "left")')
    change(yu, 'aligned_cell("right")', 'aligned_cell("center")')
    change(yu, "Groups", "Families")
    change(tex, "old", "new")
    plan = request(root, "ready", yu.name)
    remote = original.replace(b"old", b"new")
    assert tex.read_bytes() == remote
    apply(root, "applied", plan, yu.name)
    expected = remote.replace(br"{|l|}{\emph{Groups}}", br"{|c|}{\emph{Families}}")
    expected = expected.replace(br"{ r|}{First}", br"{ l|}{First}")
    expected = expected.replace(br"\raggedleft Status", br"\centering Status")
    assert tex.read_bytes() == expected, tex.read_text()
    assert "new" in yu.read_text()
    request(root, "clean", tex.name)
    change(tex, r"{|c|}{\emph{Families}}", r"{|r|}{\emph{Families}}")
    request(root, "applied", tex.name, "sync")
    assert r'\multicolumn(2, "right")' in yu.read_text()
    request(root, "clean", yu.name)


def table_alignment(root):
    root.mkdir()
    tex = root / "main.tex"
    yu = root / "main.yu"
    original = br"""\documentclass{amsart}
\usepackage{array,booktabs}
\begin{document}
% \raggedright Item & \raggedright Result \tabularnewline
\begin{tabular}{@{}p{.4\textwidth}p{.35\textwidth}@{}}
\toprule
\raggedright Item & \raggedright\arraybackslash Result \tabularnewline
\midrule
Height & symmetric \\
\raggedleft Width & \centering directed \tabularnewline
\bottomrule
\end{tabular}
\end{document}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text()
    assert r'\row(above="top", align="left")[Item & Result]' in text, text
    assert r'\aligned_cell("right")' in text and r'\aligned_cell("center")' in text
    change(yu, 'align="left"', 'align="center"')
    change(yu, 'aligned_cell("right")', 'aligned_cell("left")')
    change(yu, "Result", "Outcome")
    change(tex, "symmetric", "unbounded")
    plan = request(root, "ready", yu.name)
    remote = original.replace(b"symmetric", b"unbounded")
    assert tex.read_bytes() == remote
    apply(root, "applied", plan, yu.name)
    expected = remote.replace(br"\raggedright Item & \raggedright\arraybackslash Result",
                              br"\centering Item & \centering\arraybackslash Outcome")
    expected = expected.replace(br"\raggedleft Width", br"\raggedright Width")
    assert tex.read_bytes() == expected, tex.read_text()
    assert "unbounded" in yu.read_text()
    request(root, "clean", tex.name)
    change(tex, r"\centering directed", r"\raggedleft directed")
    request(root, "applied", tex.name, "sync")
    assert r'\aligned_cell("right")' in yu.read_text(), yu.read_text()
    request(root, "clean", yu.name)


def hooks(root):
    root.mkdir()
    # The injected copy is not a source. The literal body before and
    # after a child include must still accept navigation and single edits.
    text = r"""\documentclass{amsart}
\title{Métrique}
\AtBeginDocument{\begin{abstract}Abstract.\end{abstract}}
\AtEndDocument{\input{refs}}
\begin{document}
\maketitle
First sentence.
\input{chapter}
Last sentence.
\end{document}
""".replace("\n", "\r\n")
    (root / "main.tex").write_bytes(text.encode())
    (root / "chapter.tex").write_bytes(b"Other words.")
    (root / "refs.tex").write_bytes(b"Additional notes.")
    saved = snapshot(root)
    result = request(root, "preview", "main.tex", "preview")
    spans = result["spans"]["main.tex"]
    for word in (b"First", b"Last"):
        pos = text.encode().index(word)
        assert any(a <= pos < b for a, b, _, _ in spans)
    assert snapshot(root) == saved
    apply(root, "applied", request(root, "ready", "main.tex"), "main.tex")
    change(root / "main.yu", "Last sentence", "Final sentence")
    apply(root, "applied", request(root, "ready", "main.tex"), "main.tex")
    assert (root / "main.tex").read_bytes() == text.replace("Last sentence", "Final sentence").encode()
    assert all((root / p).read_bytes() == saved[p] for p in ("chapter.tex", "refs.tex"))
    request(root, "clean", "main.tex")


def stock_slide_math(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = br"""\documentclass[aspectratio=169,11pt]{beamer}
\usepackage{amsmath}
\begin{document}
\begin{frame}{First}
  A letter $\mathrm{Q}$. % Keep this comment and indentation.
\end{frame}
\begin{frame}{Second}
  \[
    \left\| \frac{x}{n} \right\|_{(d)}
    \leq \lVert x \rVert_{p} \qquad x \bmod n
  \]
\end{frame}
\end{document}
"""
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    baseline = yu.read_bytes()
    assert b'font = slide_font(math = "sansmath")' in baseline
    assert b"lr(||" in baseline and b"fixed(||" in baseline and tex.read_bytes() == original
    change(tex, r"x \bmod n", r"x \bmod m")
    change(yu, "upright(Q)", "upright(R)")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original.replace(br"\mathrm{Q}", br"\mathrm{R}").replace(
        br"x \bmod n", br"x \bmod m")
    assert yu.read_bytes() == baseline.replace(b"upright(Q)", b"upright(R)").replace(b"x bmod n", b"x bmod m")
    request(root, "clean", tex.name)
    # The serif and stock printers can produce different frame structures.
    # A font change must touch only its preamble declaration and the
    # separately edited letter, including when the author switches back.
    switch = b'    font = slide_font(math = "sansmath"),\n'
    declaration = b"\\usefonttheme[onlymath]{serif}\n"
    saved = tex.read_bytes()
    sans = yu.read_bytes()
    serif = sans.replace(switch, b"").replace(b"upright(R)", b"upright(S)")
    yu.write_bytes(serif)
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == saved.replace(br"\begin{document}", declaration + br"\begin{document}").replace(
        br"\mathrm{R}", br"\mathrm{S}")
    assert yu.read_bytes() == serif
    request(root, "clean", tex.name)
    yu.write_bytes(sans)
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == saved and yu.read_bytes() == sans
    request(root, "clean", tex.name)
    change(tex, r"x \bmod m", r"x \bmod a")
    change(yu, "x bmod m", "x bmod b")
    before = snapshot(root)
    assert request(root, "conflict", tex.name, "sync")["conflicts"]
    assert snapshot(root) == before

    # Keep the Japanese family and a trailing comment, including CRLF.
    ja = root / "ja"
    ja.mkdir()
    tex, yu = ja / "main.tex", ja / "main.yu"
    commented = original.replace(b"11pt", b"11pt,dvipdfmx").replace(
        br"\begin{document}", declaration.rstrip() + b" % math only\n" + br"\begin{document}"
    ).replace(b"\n", b"\r\n")
    tex.write_bytes(commented)
    request(ja, "applied", tex.name, "sync")
    change(yu, 'japanese = "ptex"', 'japanese = "ptex", math = "sansmath"')
    request(ja, "applied", yu.name, "sync")
    assert tex.read_bytes() == commented.replace(declaration.rstrip(), b"")
    request(ja, "clean", tex.name)
    # The unqualified serif theme also affects text. Never delete it.
    tex.write_bytes(commented.replace(b"[onlymath]", b""))
    request(ja, "applied", tex.name, "sync")
    change(yu, 'japanese = "ptex"', 'japanese = "ptex", math = "sansmath"')
    before = snapshot(ja)
    assert "Beamer" in request(ja, "error", yu.name, "sync")["error"]
    assert snapshot(ja) == before

    # The numbered Boadilla layout uses the same stock math as default
    # Beamer. Preserve the outer theme when changing just its math face.
    numbered = root / "numbered"
    numbered.mkdir()
    tex, yu = numbered / "main.tex", numbered / "main.yu"
    deck = original.replace(b"11pt", b"11pt,dvipdfmx").replace(
        br"\usepackage{amsmath}", br"""\usetheme{Boadilla}
\usecolortheme{seagull}
\setbeamertemplate{footline}[frame number]
\usepackage{amsmath}""")
    tex.write_bytes(deck)
    request(numbered, "applied", tex.name, "sync")
    baseline = yu.read_bytes()
    assert b'theme = "Boadilla"' in baseline
    assert b'font = slide_font(japanese = "ptex", math = "sansmath")' in baseline
    change(yu, ', math = "sansmath"', '')
    request(numbered, "applied", yu.name, "sync")
    assert tex.read_bytes() == deck.replace(br"\begin{document}", declaration + br"\begin{document}")
    request(numbered, "clean", tex.name)
    yu.write_bytes(baseline)
    request(numbered, "applied", yu.name, "sync")
    assert tex.read_bytes() == deck
    request(numbered, "clean", tex.name)

    # Editing an overlay must not rewrite the surrounding list. In
    # particular keep the CRLFs, the comment and the next item's indent.
    steps = br"""\begin{frame}{Steps}
  \begin{enumerate}
    \setcounter{enumi}{8}
    \item First
    \item[(*)] Hold
    \item Last % keep this
    \pause
    \item Next
  \end{enumerate}
\end{frame}
"""
    listed = deck.replace(br"\end{document}", steps + br"\end{document}").replace(b"\n", b"\r\n")
    tex.write_bytes(listed)
    request(numbered, "applied", tex.name, "sync")
    baseline = yu.read_bytes()
    assert br'\item_label("(*)")Hold' in baseline and br"\item_at(9)First" in baseline
    pause = b"        \\pause()\n\n"
    assert baseline.count(pause) == 1
    yu.write_bytes(baseline.replace(pause, b""))
    request(numbered, "applied", yu.name, "sync")
    assert tex.read_bytes() == listed.replace(b"    \\pause\r\n", b"")
    request(numbered, "clean", tex.name)
    yu.write_bytes(baseline)
    request(numbered, "applied", yu.name, "sync")
    assert tex.read_bytes() == listed
    request(numbered, "clean", tex.name)

    # A missing token at a soft endline must not consume the line break
    # in the source when a coauthor edits the word that follows it.
    joined = listed.replace(br"\item Next", "\\item 比較で\r\n      normalized count".encode())
    tex.write_bytes(joined)
    request(numbered, "applied", tex.name, "sync")
    assert "比較でnormalized count" in yu.read_text(encoding="utf-8")
    change(yu, "normalized count", "weighted count")
    tex.write_bytes(joined.replace(br"\item First", br"\item Start"))
    request(numbered, "applied", yu.name, "sync")
    assert tex.read_bytes() == joined.replace(br"\item First", br"\item Start").replace(
        b"normalized count", b"weighted count")
    request(numbered, "clean", tex.name)


def slide_references(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass{beamer}
\begin{document}
\begin{frame}{From}
\label{one}
次は \ref{two}（\ref*{two}）、ページは \hyperref[two]{\pageref*{two}}（\pageref*{two}）。
\pause
Keep this line. % \pageref{one}
\end{frame}
\begin{frame}[label=two]{To}
Back to \ref{one} on \pageref{one}.
\end{frame}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    for a, b, i in [
        (r"\label{one}", r'\slide_label("frm_one")', 0),
        (r"\ref{two}", r"\ref:frm_two;", 0),
        (r"\ref*{two}", r"\plain_ref:frm_two;", 0),
        (r"\hyperref[two]{\pageref*{two}}", r"\page_ref:frm_two;", 0),
        (r"\pageref*{two}", r"\page_number:frm_two;", 1),
        (r"\pageref{one}", r"\page_ref:frm_one;", 1),
    ]:
        assert_command_pair(root, a, b, occurrence=i)
    # Both occurrences of a wrapped key belong to a single link.
    change(yu, r"\page_ref:frm_two;", r"\page_ref:frm_one;")
    request(root, "applied", yu.name, "sync")
    linked = original.replace(br"\hyperref[two]{\pageref*{two}}", br"\hyperref[one]{\pageref*{one}}")
    assert tex.read_bytes() == linked
    change(yu, r"\page_ref:frm_one;", r"\page_ref:frm_two;")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original
    # Only the selected occurrence changes. Keep comments and CRLF.
    change(tex, "Keep this line", "Edited line")
    change(yu, r"\page_ref:frm_two;", r"\page_number:frm_two;")
    change(yu, r"\plain_ref:frm_two;", r"\ref:frm_two;")
    change(yu, r"\page_ref:frm_one;", r"\page_number:frm_one;")
    request(root, "applied", yu.name, "sync")
    edited = original.replace(b"Keep this line", b"Edited line").replace(
        br"\hyperref[two]{\pageref*{two}}", br"\pageref*{two}").replace(
        br"\ref*{two}", br"\ref{two}").replace(br"on \pageref{one}", br"on \pageref*{one}")
    assert tex.read_bytes() == edited, tex.read_bytes()
    assert "Edited line" in yu.read_text(encoding="utf-8")
    change(yu, r"\page_number:frm_two;", r"\page_ref:frm_two;")
    change(yu, r"\ref:frm_two;", r"\plain_ref:frm_two;")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == edited.replace(br"\pageref*{two}", br"\hyperref[two]{\pageref*{two}}", 1).replace(
        br"\ref{two}", br"\ref*{two}", 1)
    request(root, "clean", tex.name)


def switched_slides(root):
    root.mkdir()
    main = rb"""\documentclass{beamer}
\usepackage{tikz}
\newif\iflate
\begin{document}
\input{frames}
\latetrue
\input{frames}
\end{document}
"""
    frames = r"""\iflate
\begin{frame}{Second}
A different part of the proof.
\begin{tabular}{ll}
finite star & $\mathcal P_\lambda^\star$ \tabularnewline
other row & $\mathcal{B}_\lambda$ \tabularnewline
\end{tabular}
\end{frame}
\else
\begin{frame}{First}
最初の証明の結論を述べる。
\begin{tikzpicture}
\draw (0,0) rectangle (8,4);
\node at (4,2) {A node label};
\end{tikzpicture}
\end{frame}
\fi
""".replace("\n", "\r\n").encode()
    (root / "main.tex").write_bytes(main)
    (root / "frames.tex").write_bytes(frames)
    baseline = snapshot(root)
    view = request(root, "preview", "frames.tex", "preview")
    assert view["entry"] == "main.tex" and snapshot(root) == baseline
    spans = view["spans"]["frames.tex"]
    draft = view["files"]["main.yu"].encode()
    for word in ("結論".encode(), b"different"):
        pos = frames.index(word)
        expected = draft.index(word)
        assert any(a <= pos < b and c + pos - a == expected for a, b, c, _ in spans)
    request(root, "applied", "main.tex", "sync")
    change(root / "main.yu", "証明の結論", "証明の重要な結論")
    change(root / "frames.tex", "different", "revised")
    request(root, "applied", "main.yu", "sync")
    expected = frames.replace("証明の結論".encode(), "証明の重要な結論".encode()).replace(
        b"different", b"revised")
    assert (root / "frames.tex").read_bytes() == expected
    assert b"revised" in (root / "main.yu").read_bytes()
    before = (root / "main.yu").read_bytes()
    assert b"text_at(" in before
    change(root / "main.yu", "A node label", "A longer node label")
    request(root, "applied", "main.yu", "sync")
    assert (root / "frames.tex").read_bytes() == expected.replace(b"A node label", b"A longer node label")
    assert (root / "main.yu").read_bytes() == before.replace(b"A node label", b"A longer node label")
    assert (root / "main.tex").read_bytes() == main
    before = (root / "frames.tex").read_bytes()
    change(root / "main.yu", "cal(P)", "cal(Z)")
    request(root, "applied", "main.yu", "sync")
    assert br"\mathcal P_\lambda^\star" in before
    assert (root / "frames.tex").read_bytes() == before.replace(br"\mathcal P", br"\mathcal Z")
    assert (root / "main.tex").read_bytes() == main
    # Emulate an editor that changes line endings and trims spaces on save.
    manuscript = root / "main.yu"
    tidy = b"\r\n".join(line.rstrip() for line in manuscript.read_bytes().splitlines()).rstrip() + b"\r\n"
    tidy = tidy.replace(b"cal(Z)", b"cal(Q)")
    manuscript.write_bytes(tidy)
    request(root, "applied", "main.yu", "sync")
    assert manuscript.read_bytes() == tidy
    assert (root / "frames.tex").read_bytes() == before.replace(br"\mathcal P", br"\mathcal Q")
    assert (root / "main.tex").read_bytes() == main
    request(root, "clean", "main.tex")

    # One save can shift both formula offsets and change several variables.
    # Keep the two original spellings, including the unbraced argument.
    edited = tidy.replace(b"revised part", b"revised initial part")
    edited = edited.replace(b"cal(Q)", b"cal(X)").replace(b"cal(B)", b"cal(Y)")
    manuscript.write_bytes(edited)
    request(root, "applied", "main.yu", "sync")
    expected = before.replace(b"revised part", b"revised initial part")
    expected = expected.replace(br"\mathcal P", br"\mathcal X").replace(br"\mathcal{B}", br"\mathcal{Y}")
    assert b"initial part" in expected and br"\mathcal{Y}" in expected
    assert (root / "frames.tex").read_bytes() == expected
    assert (root / "main.tex").read_bytes() == main
    assert manuscript.read_bytes() == edited
    request(root, "clean", "main.tex")

    # An unfinished formula must not leave the other edits half applied.
    broken = edited.replace(b"initial part", b"final part")
    broken = broken.replace(b"cal(X)", b"cal(K)").replace(b"cal(Y)", b"cal(")
    manuscript.write_bytes(broken)
    unchanged = snapshot(root)
    request(root, "error", "main.yu", "sync")
    assert snapshot(root) == unchanged


def outline(root):
    # Comparing only visible text misses an insertion into the first
    # argument: hyperref would still use the old outline.
    root.mkdir()
    tex = (r"\documentclass{article}\usepackage{hyperref}\begin{document}" "\r\n"
           r"\section{The \texorpdfstring{$N=1$}{N=1} endpoint and finite scales}" "\r\n"
           r"An example. \end{document}" "\r\n").encode()
    (root / "main.tex").write_bytes(tex)
    request(root, "applied", "main.tex", "sync")
    change(root / "main.yu", "endpoint and finite", "revised endpoint and finite")
    request(root, "applied", "main.yu", "sync")
    assert (root / "main.tex").read_bytes() == tex.replace(b" endpoint", b" revised endpoint")
    request(root, "clean", "main.tex")


def ams_settings(root):
    # A native line/page choice belongs to the editor. Literal spacings
    # also have TeX counterparts. Simultaneous changes must keep both.
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[11pt,reqno]{amsart}
% Keep this comment and the command order.
\usepackage{amsmath}
\linespread{1.25}
\setlength{\normalparindent}{8pt}
\setlength{\parindent}{\normalparindent}
\setlength{\emergencystretch}{2em} % allow long words
\brokenpenalty=0
\raggedbottom
\begin{document}
\section{Introduction}
The first paragraph.

The second paragraph.
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    writer = ('amsart(size=11, tags="right", leading=16.25, indent=8, hyphen_pages=true, '
              'ragged_bottom=true, emergency_stretch=2, manuscript::get())')
    assert writer in yu.read_text(encoding="utf-8")
    local = ('layout="yumark", line_breaks="tex", overfull="reflow", hyphen_limit=2, '
             'display_breaks="yumark", hyphen_patterns="ams", '
             'balance=line_balance(line=200, hyphen=4000, consecutive=15000), ')
    change(yu, "amsart(", "amsart(" + local)
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original
    change(tex, "The first", "The revised first")
    change(tex, "2em", "1em")
    request(root, "applied", tex.name, "sync")
    merged = yu.read_text(encoding="utf-8")
    assert local in merged and "The revised first" in merged and "emergency_stretch=1," in merged
    change(yu, "indent=8", "indent=4")
    change(yu, "emergency_stretch=1,", "emergency_stretch=1.5,")
    change(yu, "The second", "A new second")
    old = tex.read_bytes()
    plan = request(root, "ready", yu.name)
    assert tex.read_bytes() == old
    apply(root, "applied", plan, yu.name)
    assert tex.read_bytes() == (old.replace(b"8pt", b"4pt").replace(b"1em", b"1.5em")
                               .replace(b"The second", b"A new second"))
    request(root, "clean", yu.name, "sync")


def caption_settings(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass{amsart}
\captionindent=2pc % retain unit until edited
\setlength{\abovecaptionskip}{7.5pt} % keep
\belowcaptionskip=0pt
\intextsep=12pt % explicit even at the class value
\textfloatsep=18pt
\begin{document}
The first paragraph.

\begin{figure}[htbp]
\caption{A short caption.}\label{fig:note}
\end{figure}

The second paragraph.
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    settings = "caption_indent=24, above_caption_skip=7.5, below_caption_skip=0, "
    body = yu.read_text(encoding="utf-8")
    assert settings in body and r'\figcaption(ref="fig_note")' in body, body
    change(yu, "in_text_sep=12, text_float_sep=18, ", "text_float_sep=8.5, float_sep=6, ")
    change(yu, settings, 'page_breaks="yumark", caption_indent=18.5, above_caption_skip=6, ')
    request(root, "applied", yu.name, "sync")
    expected = (original.replace(b"2pc", b"18.5pt").replace(b"7.5pt", b"6pt")
                .replace(b"=0pt", b"=12pt")
                .replace(b"12pt % explicit", b"12pt plus 6pt minus 4pt % explicit")
                .replace(b"18pt", b"8.5pt")
                .replace(b"\\begin{document}", b"\\setlength{\\floatsep}{6pt}\r\n\\begin{document}"))
    assert tex.read_bytes() == expected, tex.read_bytes()
    change(tex, "The first", "The revised first")
    change(tex, "18.5pt", "24pt")
    change(tex, "8.5pt", "15pt")
    request(root, "applied", tex.name, "sync")
    body = yu.read_text(encoding="utf-8")
    assert 'page_breaks="yumark"' in body and "The revised first" in body, body
    assert "caption_indent=24, above_caption_skip=6" in body and "below_caption_skip" not in body, body
    assert "text_float_sep=15, float_sep=6" in body and "in_text_sep" not in body, body
    request(root, "clean", yu.name, "sync")


def multiline_credits(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[11pt]{amsart}
\title[Intervals]{Notes on intervals\\
  A second line} % Keep this comment and the short title.
\author[Narita]{Temi Narita\\Research Institute}
\begin{document}
\maketitle
\section{Introduction}
The conclusion holds under these assumptions.
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    body = yu.read_text(encoding="utf-8")
    assert body.count(r"\title") == body.count(r"\author") == 1
    assert r'\title(short="Intervals")' in body and r'\author(short="Narita")' in body
    change(yu, "Research Institute", "Lake Institute")
    request(root, "applied", yu.name, "sync")
    after = original.replace(b"Research Institute", b"Lake Institute")
    assert tex.read_bytes() == after
    change(tex, "A second line", "A longer line")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == body.replace("Research", "Lake").replace("second", "longer")
    request(root, "clean", yu.name, "sync")


def revised_credits(root):
    root.mkdir()
    main, yu = root / "main.tex", root / "main.yu"
    source = r"""%DIF LATEXDIFF DIFFERENCE FILE
\documentclass{amsart}
\title{\DIFdel{Old }\DIFadd{New }title}
\author{A. Writer}
\thanks{\DIFdel{Former institute\\First campus}\\[.4ex]\DIFadd{Current institute\\Contact: \texttt{author@example.org}}}
%DIF PREAMBLE EXTENSION ADDED BY LATEXDIFF
\providecommand{\DIFaddtex}[1]{{\protect\color{blue} \sf #1}} %DIF PREAMBLE
\providecommand{\DIFdeltex}[1]{{\protect\color{red} \scriptsize #1}} %DIF PREAMBLE
%DIF END PREAMBLE EXTENSION ADDED BY LATEXDIFF
\begin{document}
\maketitle
First section text.
\end{document}
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", main.name, "sync")
    body = yu.read_bytes()
    assert br"\red[\scriptsize[Old] ]\blue[\textnormal[\sans_serif[New]] ]title" in body
    assert br"\red[\scriptsize[Former institute]]\newline()\red[\scriptsize[First campus]]" in body
    assert br'\linebreak(unit="ex", 0.4)\blue[\sans_serif[Current institute]]\newline()' in body
    assert br'\blue[\sans_serif[Contact: \code("author@example.org")]]' in body
    change(yu, "Current institute", "Current department")
    change(yu, r"\sans_serif[New]", r"\sans_serif[Revised]")
    request(root, "applied", yu.name, "sync")
    assert main.read_bytes() == source.replace(b"Current institute", b"Current department").replace(
        br"\DIFadd{New }", br"\DIFadd{Revised }")
    request(root, "clean", main.name, "sync")


def hooked_credits(root):
    root.mkdir()
    main, yu = root / "main.tex", root / "main.yu"
    source = r"""\documentclass{amsart}
\usepackage{xcolor}
\title{A small test}
\author{A. Writer}
\thanks{\textcolor{red}{Department of Mathematics\\Old address}\\[.4ex]\textcolor{blue}{New address\\Supported by a grant}}
\AtBeginDocument{%
\address{First hall}%
\email{author@example.org}%
\subjclass[2020]{Primary 53C23; Secondary 28A33}%
\keywords{A family of sets, $\Gamma$-calculus}%
\begin{abstract}
A short abstract.
\end{abstract}}
\begin{document}
\maketitle
\section{First}
First section text. % Keep this comment.
\end{document}
""".replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", main.name, "sync")
    body = yu.read_bytes()
    assert br'\linebreak(unit="ex", 0.4)' in body
    preview = request(root, "preview", main.name, "preview")
    for word in (b"First hall", b"author@example.org", b"short abstract"):
        offset = source.index(word)
        positions = {c + offset - a for a, b, c, _ in preview["spans"][main.name] if a <= offset < b}
        assert positions == {body.index(word)}, word
    # Simultaneous edits in the same literal hook, across an explicit
    # line break and after the inserted copy of the abstract.
    for file, old, new in [
        (yu, "First hall", "Second hall"),
        (yu, "short abstract", "long abstract"),
        (yu, "a grant", "two grants"),
        (main, "family of sets", "family of maps"),
        (main, "First section text", "Revised section text"),
    ]:
        change(file, old, new)
        source = source.replace(old.encode(), new.encode())
        body = body.replace(old.encode(), new.encode())
    request(root, "applied", yu.name, "sync")
    assert main.read_bytes() == source
    assert yu.read_bytes() == body
    request(root, "clean", yu.name, "sync")


def theorem_aliases(root):
    # The label type is the alias. The actual counter still belongs to the
    # first theorem, even when that environment has not been used yet.
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass{amsart}
\usepackage{aliascnt}
\usepackage{cleveref}
\newtheorem{theorem}{Theorem}[section]
\newaliascnt{lemma}{theorem}
\newtheorem{lemma}[lemma]{Lemma} % Shared sequence, distinct name.
\aliascntresetthe{lemma}
\theoremstyle{definition}
\newaliascnt{definition}{theorem}
\newtheorem{definition}[definition]{Definition}
\aliascntresetthe{definition}
\crefname{definition}{concept}{concepts}
\Crefname{definition}{Key concept}{Key concepts}
\begin{document}
\section{Bounds}
We use \Cref{def:interval}, \Cref{l} and \Cref{t}. See also \cref{def:interval}.
\begin{definition}[Bound $x+y$]\label{def:interval}
The first interval is closed.
\end{definition}
\begin{lemma}\label{l}
The second interval is open.
\end{lemma}
\begin{theorem}\label{t}
The difference is nonempty.
\end{theorem}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    body = yu.read_text(encoding="utf-8")
    assert 'newtheorem(alias="lemma", "Lemma", "theorem", "section")' in body
    assert 'newtheorem(style="definition", alias="definition", "Definition", "theorem", "section")' in body
    assert r'\ref_name("definition", "concept", plural="concepts")' in body
    assert r'\ref_name("definition", "Key concept", plural="Key concepts", capital=true)' in body
    assert body.count(r'\ref_name("definition"') == 2
    assert r"\Cref:def_interval;" in body and r"\cref:def_interval;" in body
    assert r"\theorem_note[Bound $" in body
    change(yu, "first interval", "first subinterval")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original.replace(b"first interval", b"first subinterval")
    change(tex, "second interval", "other interval")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == body.replace("first interval", "first subinterval").replace("second", "other")
    request(root, "clean", yu.name, "sync")

    # A locally maintained style is also a dependency of a standalone
    # section. Keep its declarations in the same order.
    folder = root / "book"
    folder.mkdir()
    before, source = original.split(b"\\begin{document}", 1)
    first, declarations = before.split(b"\\newtheorem", 1)
    style = folder / "statements.sty"
    style.write_bytes(b"\\newtheorem" + declarations)
    main, part = folder / "main.tex", folder / "part.tex"
    main.write_bytes(first + b"\\usepackage{statements}\r\n\\begin{document}\r\n\\input{part}\r\n\\end{document}\r\n")
    part.write_bytes(b"% !TeX root = main.tex\r\n" + source.split(b"\\end{document}", 1)[0])
    request(folder, "applied", part.name, "sync")
    fragment = part.with_suffix(".yu")
    text = fragment.read_text(encoding="utf-8")
    assert 'alias="definition"' in text and 'alias="lemma"' in text
    change(fragment, "first interval", "left interval")
    request(folder, "applied", fragment.name, "sync")
    assert b"left interval" in part.read_bytes()
    assert style.read_bytes() == b"\\newtheorem" + declarations
    request(folder, "clean", part.name, "sync")


def engine_directive(root):
    root.mkdir(exist_ok=True, parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    child = root / "local.tex"
    original = r"""% !TeX program = uplatex
\RequirePackage{iftex}
\ifXeTeX
  \documentclass[11pt]{article}
  \input{private-xe-settings}
  \title{Only XeTeX}
\else
  \documentclass[uplatex,dvipdfmx,nomag,11pt]{jsarticle}
  \title{Active title} % Active title
\fi
\begin{document}
\maketitle
\ifpTeX
\input{local}
\else
\input{other-system}
\fi
\section{Afterwards}
Shared paragraph.
\end{document}
""".replace("\n", "\r\n").encode()
    leaf = r"""% !TeX program = xelatex
\ifupTeX
\section{Selected}
Active paragraph.
\else
\section{Inactive}
Active paragraph.
\fi
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    child.write_bytes(leaf)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text(encoding="utf8")
    assert "jsarticle(" in text and "Active title" in text and "Only XeTeX" not in text, text
    assert "Selected" in text and "Inactive" not in text and text.count("Active paragraph.") == 1, text
    change(yu, "Active title", "Edited title")
    change(yu, "Active paragraph.", "Edited paragraph.")
    change(tex, "Shared paragraph.", "Revised paragraph.")
    request(root, "applied", yu.name, "sync")
    expected = original.replace(b"Active title}", b"Edited title}").replace(b"Shared paragraph.", b"Revised paragraph.")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert child.read_bytes() == leaf.replace(b"Active paragraph.", b"Edited paragraph.", 1), child.read_bytes()
    request(root, "clean", tex.name, "sync")


def reference_spacing(root):
    root.mkdir(exist_ok=True, parents=True)
    tex, yu = root / "notes.tex", root / "notes.yu"
    original = r"""\documentclass{jsarticle}
\begin{document}
文献\cite{one,two}。
\begin{thebibliography}{9}
  \itemsep = -.2\baselineskip % follow the type size
\bibitem{one} B. Author, First title.
\bibitem{two} C. Writer, Second title.
\end{thebibliography}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    change(yu, "itemsep_lines=-0.2", "itemsep_lines=-0.15")
    change(tex, "Second title", "Updated title")
    request(root, "applied", yu.name, "sync")
    expected = original.replace(b"-.2", b"-.15").replace(b"Second title", b"Updated title")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert "Updated title" in yu.read_text(encoding="utf8")
    change(tex, r"-.15\baselineskip", "1.5pt")
    request(root, "applied", tex.name, "sync")
    assert "itemsep=1.5" in yu.read_text(encoding="utf8")
    request(root, "clean", yu.name, "sync")


def named_references(root):
    root.mkdir(exist_ok=True, parents=True)
    tex, yu = root / "notes.tex", root / "notes.yu"
    original = r"""\documentclass{jsarticle}
\begin{document}
文献\cite{left,right}。
\begin{thebibliography}{Kirszbraun}
\bibitem[CG-R]{named} A. Author, First title. % CG-R
\bibitem{left} B. Author, Second title.
\bibitem[Kirszbraun]{long} C. Writer, Third title.
\bibitem{right} D. Writer, Fourth title.
\end{thebibliography}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text(encoding="utf8")
    assert r'\bibitem("left", "1")' in text and r'\bibitem("right", "2")' in text, text
    change(yu, "Third title", "Updated title")
    change(tex, "CG-R]{named}", "CG-CH]{named}")
    request(root, "applied", tex.name, "sync")
    expected = original.replace(b"CG-R]{named}", b"CG-CH]{named}").replace(b"Third title", b"Updated title")
    assert tex.read_bytes() == expected, tex.read_bytes()
    assert r'\bibitem("named", "CG-CH")' in yu.read_text(encoding="utf8")
    request(root, "clean", yu.name, "sync")


def manual_references(root):
    for style in ("default", "amsplain"):
        manual_list_width(root / style, style)


def manual_list_width(root, style):
    root.mkdir(exist_ok=True, parents=True)
    tex, yu = root / "source.tex", root / "source.yu"
    original = r"""\documentclass{amsart}
\newcommand{\sample}{99}
\begin{document}
We refer to \cite{example} and \cite{next}.
% Preserve thebibliography and the number 99 here.
\begin{thebibliography}{99} % 99
\bibitem{example} A. Writer, First title. % first
\bibitem{next} B. Writer, Second title.
\end{thebibliography}
\end{document}
""".replace("\n", "\r\n").encode()
    if style == "amsplain":
        original = original.replace(
            br"\begin{thebibliography}",
            b"\\bibliographystyle{amsplain} % keep\r\n\\begin{thebibliography}",
        )
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    assert tex.read_bytes() == original
    assert ('style="amsplain"' in yu.read_text(encoding="utf8")) == (style == "amsplain")
    change(yu, 'widest="99"', 'widest="999"')
    change(yu, "Second title", "Next title")
    request(root, "applied", yu.name, "sync")
    expected = original.replace(b"thebibliography}{99}", b"thebibliography}{999}").replace(b"Second title", b"Next title")
    assert tex.read_bytes() == expected, tex.read_bytes()
    change(tex, "thebibliography}{999}", "thebibliography}{9}")
    request(root, "applied", tex.name, "sync")
    assert 'widest="9"' in yu.read_text(encoding="utf8")
    assert ('style="amsplain"' in yu.read_text(encoding="utf8")) == (style == "amsplain")
    request(root, "clean", yu.name, "sync")


def paired_layout_editor(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[11pt,reqno]{amsart}
% Keep this line.
\linespread{1.25}
\brokenpenalty=0
\setlength{\emergencystretch}{1em}
\begin{document}
\section{Introduction}
The first paragraph.

The second paragraph.
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    assert b"hyphen_pages=true" in yu.read_bytes()
    # The desktop and the offline editor both wrap added settings and
    # leave unrelated arguments in place. Only one option maps to TeX.
    extra = ('\n    line_breaks="yumark",\n    page_breaks="tex",\n    hyphen_limit=2,'
             '\n    display_breaks="tex",\n    hyphen_patterns="yumark",\n    ')
    change(yu, ", manuscript::get()", "," + extra + "manuscript::get()")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original
    change(tex, "The first", "The revised first")
    change(tex, "1em", "2em")
    request(root, "applied", tex.name, "sync")
    merged = yu.read_text(encoding="utf-8")
    assert "The revised first" in merged and "emergency_stretch=2," in merged and extra in merged, merged
    change(yu, "hyphen_pages=true", "broken_penalty=250")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == (original.replace(b"\\brokenpenalty=0", b"\\brokenpenalty=250").replace(b"1em", b"2em")
                                .replace(b"The first", b"The revised first"))
    assert extra in yu.read_text(encoding="utf-8")
    request(root, "clean", yu.name, "sync")


def paragraph_settings(root):
    for name, doc, pair, reset in [
        ("ams", "{amsart}", 150, 10000),
        ("lua", "[a4paper,11pt]{ltjsarticle}", 10000, 150),
        ("js", "[uplatex,dvipdfmx]{jsarticle}", 10000, 150),
    ]:
        folder = root / name
        folder.mkdir(parents=True)
        tex, yu = folder / "main.tex", folder / "main.yu"
        original = rf"""\documentclass{doc}
\newcommand{{\localchoices}}{{\widowpenalty=111}}
\clubpenalty={pair}\widowpenalty={pair} % paragraph
\displaywidowpenalty = 300 % display
\iffalse\clubpenalty=5\fi
\begin{{document}}
The first paragraph.

The next paragraph.
\end{{document}}
""".replace("\n", "\r\n").encode()
        tex.write_bytes(original)
        request(folder, "applied", tex.name, "sync")
        body = yu.read_text(encoding="utf-8")
        assert f"club_penalty={pair}, widow_penalty={pair}, display_widow_penalty=300," in " ".join(body.split()), body
        change(yu, f"widow_penalty={pair},", "widow_penalty=75,")
        change(yu, "display_widow_penalty=300,", "")
        request(folder, "applied", yu.name, "sync")
        expected = (original.replace(rf"\widowpenalty={pair}".encode(), rb"\widowpenalty=75")
                    .replace(b" = 300", b" = 50"))
        assert tex.read_bytes() == expected, tex.read_bytes()
        change(yu, f"club_penalty={pair},", "")
        request(folder, "applied", yu.name, "sync")
        expected = expected.replace(rf"\clubpenalty={pair}".encode(), rf"\clubpenalty={reset}".encode())
        assert tex.read_bytes() == expected, tex.read_bytes()
        change(tex, "widowpenalty=75", "widowpenalty=0")
        request(folder, "applied", tex.name, "sync")
        body = yu.read_text(encoding="utf-8")
        assert "widow_penalty=0," in body and "club_penalty" not in body, body
        request(folder, "clean", yu.name, "sync")


def line_settings(root):
    for name, doc in [("ams", "{amsart}"), ("js", "[uplatex,dvipdfmx]{jsarticle}")]:
        folder = root / name
        folder.mkdir(parents=True)
        tex, yu = folder / "main.tex", folder / "main.yu"
        original = rf"""\documentclass{doc}
\newcommand{{\narrow}}{{\tolerance=900\hyphenpenalty=700}}
\pretolerance -1\tolerance=900\linepenalty=2 % keep
\hyphenpenalty = 700\exhyphenpenalty=0
\relpenalty=350\binoppenalty=800
\adjdemerits=8888\doublehyphendemerits=11000\finalhyphendemerits=-5
\iffalse\tolerance=42\fi
\begin{{document}}
The first paragraph.

The second paragraph.
\end{{document}}
""".replace("\n", "\r\n").encode()
        tex.write_bytes(original)
        request(folder, "applied", tex.name, "sync")
        body = yu.read_text(encoding="utf8")
        for arg in ["pretolerance=-1", "tolerance=900", "line_penalty=2", "hyphen_penalty=700",
                    "explicit_hyphen_penalty=0", "relation_penalty=350", "binary_penalty=800",
                    "adjacent_demerits=8888", "double_hyphen_demerits=11000", "final_hyphen_demerits=-5"]:
            assert arg + "," in body, body
        change(yu, "hyphen_penalty=700", "hyphen_limit=2, hyphen_penalty=10000")
        change(yu, "tolerance=900,", "")
        change(yu, "adjacent_demerits=8888", "adjacent_demerits=10100")
        change(yu, "second paragraph.", "revised paragraph.")
        request(folder, "applied", yu.name, "sync")
        expected = (original.replace(rb"900\linepenalty", rb"200\linepenalty")
                    .replace(b" = 700", b" = 10000").replace(b"8888", b"10100")
                    .replace(b"second paragraph.", b"revised paragraph."))
        assert tex.read_bytes() == expected, tex.read_bytes()
        change(tex, "exhyphenpenalty=0", "exhyphenpenalty=50")
        request(folder, "applied", tex.name, "sync")
        text = yu.read_text(encoding="utf8")
        assert "explicit_hyphen_penalty" not in text and "hyphen_penalty=10000," in text, text
        assert text.count("hyphen_limit=2,") == 1, text
        request(folder, "clean", yu.name, "sync")


def js_settings(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath}
\brokenpenalty=10
\newcommand{\local}{\brokenpenalty=50}
\brokenpenalty = 250 % この値だけを編集する。
\setlength{\emergencystretch}{2em} % 予備の伸び
\begin{document}
\section{和文}
第一の段落では連続性を考える。

第二の段落では単調性を考える。
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    body = yu.read_text(encoding="utf-8")
    assert "broken_penalty=250," in body and "emergency_stretch=2," in body, body
    change(yu, "broken_penalty=250,", "hyphen_pages=true,")
    change(yu, "emergency_stretch=2,", "emergency_stretch=1.5,")
    change(yu, "連続性", "一様連続性")
    request(root, "applied", yu.name, "sync")
    after = (original.replace(b"250", b"0").replace(b"2em", b"1.5em")
             .replace("連続性".encode(), "一様連続性".encode()))
    assert tex.read_bytes() == after, tex.read_bytes()
    change(tex, "penalty = 0", "penalty = 350")
    request(root, "applied", tex.name, "sync")
    now = yu.read_text(encoding="utf-8")
    assert "broken_penalty=350," in now and "hyphen_pages" not in now, now
    change(yu, "emergency_stretch=1.5, ", "")
    old = tex.read_bytes()
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == old.replace(br"\setlength{\emergencystretch}{1.5em}", b"")
    request(root, "clean", yu.name, "sync")


def ams_quotes(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[11pt]{amsart}
\usepackage[T1]{fontenc}
\begin{document}
The source for these bounds is the following file.
\begin{quote}\small\ttfamily
projects/volume-one/notes/\\
circle\_study\_2026-01-09.tex
\end{quote}
The next argument uses the same file.

\begin{quotation}
Each interval has finite measure.

The statement still holds for every $x$.
\end{quotation}

A new paragraph.
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    body = yu.read_text(encoding="utf-8")
    # \ttfamily keeps each literal word intact. The source supplies the
    # only break between these two parts of the filename itself.
    for term in [r'\quote(size="small")',
                 r'\typewriter("projects/volume-one/notes/")\newline()\typewriter("circle_study_2026-01-09.tex")',
                 r'\quotation', r'\noindent()']:
        assert term in body, (term, body)
    assert body.count(r'\noindent()') == 1, body
    change(yu, "Each interval", "Each closed interval")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original.replace(b"Each interval", b"Each closed interval")
    change(tex, "volume-one", "volume-two")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == (
        body.replace("Each interval", "Each closed interval").replace("volume-one", "volume-two"))
    change(yu, "circle_study_2026", "circle_notes_2026")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == (original.replace(b"Each interval", b"Each closed interval")
                                .replace(b"volume-one", b"volume-two")
                                .replace(br"circle\_study", br"circle\_notes"))
    change(tex, "2026-01-09", "2026-01-10")
    request(root, "applied", tex.name, "sync")
    assert "circle_notes_2026-01-10.tex" in yu.read_text(encoding="utf-8")
    request(root, "clean", yu.name, "sync")


def short_authors(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass{amsart}
\title[Maps]{Maps between intervals}
\author[A. West]{Alice West}
\thanks{With support from the group.}
\author{Bob East} % no short form
\author[C. Hill]{Carla Hill}
\begin{document}
\maketitle
The result follows from continuity.
\newpage
The second page contains the proof.
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    body = yu.read_text(encoding="utf-8")
    assert body.count(r"\author") == 3, body
    for term in [r'\author(short="A. West"){Alice West}', r'\author: Bob East',
                 r'\author(short="C. Hill"){Carla Hill}', "With support from the group."]:
        assert term in body, (term, body)
    change(yu, "Carla Hill", "Carla Anne Hill")
    request(root, "applied", yu.name, "sync")
    after = original.replace(b"Carla Hill", b"Carla Anne Hill")
    assert tex.read_bytes() == after, tex.read_bytes()
    change(yu, "C. Hill", "C. A. Hill")
    request(root, "applied", yu.name, "sync")
    after = after.replace(b"C. Hill", b"C. A. Hill")
    assert tex.read_bytes() == after, tex.read_bytes()
    change(tex, "A. West", "A. M. West")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == body.replace(
        "Carla Hill", "Carla Anne Hill").replace("A. West", "A. M. West").replace(
        "C. Hill", "C. A. Hill")
    request(root, "clean", yu.name, "sync")


def japanese_citation(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{amsmath}
\begin{document}
\section{補題}
文献 \cite[Lemma~4.4]{sample} に従う。 % 版を保持
また \cite[定義~3$\frac12$.1]{sample} を参照。
節は \cite[\S6 (i)--(iv)]{sample} と \cite[\S3$\frac12$.3, \textsection{}4]{sample}。
全角は \cite[§7]{sample}。
\bibliographystyle{plain}
\bibliography{refs}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    bib = root / "refs.bib"
    book = b"@book{sample,author={A. Writer},title={Notes on intervals},year={2026},publisher={Books}}\n"
    bib.write_bytes(book)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text(encoding="utf-8")
    assert '\\bib_at("sample", "Lemma\u00a04.4")' in text, text
    assert '\\bib_note("sample")[定義\u00a03$ frac(1,2) $.1]' in text, text
    assert r'\bib_note("sample")[\section_sign;6 (i)–(iv)]' in text, text
    assert r'\bib_note("sample")[\section_sign;3$ frac(1,2) $.3, \section_sign;4]' in text, text
    assert r'\bib_at("sample", "§7")' in text, text
    change(yu, "4.4", "4.5")
    change(yu, r"\section_sign;6", r"\section_sign;8")
    request(root, "applied", yu.name, "sync")
    edited = original.replace(b"4.4", b"4.5").replace(br"\S6", br"\S8")
    assert tex.read_bytes() == edited
    request(root, "clean", yu.name, "sync")
    revised = edited.replace(br"\frac12", br"\frac13")
    tex.write_bytes(revised)
    request(root, "applied", tex.name, "sync")
    expected = text.replace("4.4", "4.5").replace("frac(1,2)", "frac(1,3)")
    assert yu.read_text(encoding="utf-8") == expected.replace(r"\section_sign;6", r"\section_sign;8")
    assert tex.read_bytes() == revised and bib.read_bytes() == book
    request(root, "clean", tex.name, "sync")


def engine_optics(root):
    # A standard article using Type 1 fonts can be built with multiple
    # engines. Keep its original package options and switch the engine.
    for cls in ("article", "amsart"):
        doc = root / cls
        doc.mkdir(parents=True)
        tex, yu = doc / "main.tex", doc / "main.yu"
        original = b"\r\n".join((
            b"% !TeX program = xelatex", b"\\documentclass{" + cls.encode() + b"}",
            br"\usepackage[T1]{fontenc}", br"\usepackage{lmodern,microtype} % as written",
            br"\begin{document}", br"\section{First}", b"One line.", br"\end{document}", b"",
        ))
        tex.write_bytes(original)
        request(doc, "applied", tex.name, "sync")
        draft = yu.read_text(encoding="utf8")
        assert "protrusion=true" in draft and "microtype=" not in draft and "expansion=" not in draft, draft
        change(yu, "One line.", "Two lines.")
        request(doc, "applied", yu.name, "sync")
        expected = original.replace(b"One line.", b"Two lines.")
        assert tex.read_bytes() == expected
        revised = expected.replace(b"xelatex", b"pdflatex")
        tex.write_bytes(revised)
        request(doc, "applied", tex.name, "sync")
        draft = yu.read_text(encoding="utf8")
        assert "microtype=true" in draft and "protrusion=" not in draft and "Two lines." in draft, draft
        assert tex.read_bytes() == revised
        request(doc, "clean", yu.name, "sync")


def optical_settings(root):
    for folder, package in (
        ("simple", br"\usepackage{microtype}"),
        ("combined", br"\usepackage{lmodern,microtype}"),
        ("other", br"\usepackage[final]{microtype}"),
        ("article", br"\usepackage{lmodern,microtype}"),
    ):
        doc = root / folder
        doc.mkdir(parents=True)
        tex, yu = doc / "paper.tex", doc / "paper.yu"
        document = br"\documentclass{article}" if folder == "article" else br"\documentclass{amsart}"
        original = b"\r\n".join((
            document, br"\usepackage[T1]{fontenc}",
            package + b" % keep options", br"\begin{document}",
            br"\section{A theorem}", b"A family of maps.", br"\end{document}", b"",
        ))
        tex.write_bytes(original)
        request(doc, "applied", tex.name, "sync")
        src = yu.read_text(encoding="utf-8")
        assert 'microtype=true' in src, src
        change(yu, "microtype=true", "protrusion=true")
        change(yu, "family of maps", "family of intervals")
        request(doc, "applied", yu.name, "sync")
        expected = original.replace(b"maps", b"intervals")
        if folder == "simple":
            expected = expected.replace(package, br"\usepackage[expansion=false]{microtype}")
        else:
            expected = expected.replace(br"\begin", br"\microtypesetup{protrusion=true,expansion=false}" + b"\r\n\\begin")
        assert tex.read_bytes() == expected, tex.read_bytes()
        request(doc, "clean", yu.name, "sync")
        revised = expected.replace(b"protrusion=true,expansion=false", b"protrusion=false,expansion=true").replace(b"[expansion=false]", b"[protrusion=false]")
        tex.write_bytes(revised)
        request(doc, "applied", tex.name, "sync")
        assert yu.read_text(encoding="utf-8") == src.replace("microtype=true", "expansion=true").replace("maps", "intervals")
        request(doc, "clean", tex.name, "sync")
        change(yu, "expansion=true, ", "")
        request(doc, "applied", yu.name, "sync")
        assert tex.read_bytes() == expected.replace(b"protrusion=true,expansion=false", b"activate=false").replace(b"[expansion=false]", b"[activate=false]")
        request(doc, "clean", tex.name, "sync")


def equation_settings(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[11pt, draft]{amsart} % keep my options
\usepackage{amsmath}
\begin{document}
\section{Intervals}
An open interval.
\begin{equation}\label{eq:map}
f\colon X\to Y
\end{equation}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    per_section = 'equations="section", tags="right", '
    change(yu, "size=11, ", "size=11, " + per_section)
    change(yu, "An open", "A closed")
    request(root, "applied", yu.name, "sync")
    edited = original.replace(b"draft]", b"draft,reqno]").replace(b"An open", b"A closed")
    edited = edited.replace(br"\begin{document}", b"\\numberwithin{equation}{section}\r\n\\begin{document}")
    assert tex.read_bytes() == edited, tex.read_bytes()
    request(root, "clean", tex.name, "sync")
    change(yu, per_section, "")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == edited.replace(b"reqno", b"leqno").replace(br"\numberwithin{equation}{section}", b""), tex.read_bytes()
    change(tex, "leqno", "reqno")
    change(tex, "A closed", "A bounded")
    request(root, "applied", tex.name, "sync")
    merged = yu.read_text(encoding="utf-8")
    assert 'tags="right"' in merged and "A bounded" in merged and "equations=" not in merged, merged
    request(root, "clean", yu.name, "sync")


def url_settings(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = b"\r\n".join((
        br"\documentclass{amsart}",
        br"\RequirePackage{hyperref, xurl, amssymb} % keep this comment",
        br"\begin{document}",
        br"A \texttt{sec:auxiliary-claim}; B \nolinkurl{sec:auxiliary-claim}; end.",
        br"\end{document}", b"",
    ))
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    draft = yu.read_text(encoding="utf8")
    assert r'A \typewriter("sec:auxiliary-claim");; B \code("sec:auxiliary-claim");; end.' in draft, draft
    change(yu, "xurl=true, ", "")
    request(root, "applied", yu.name, "sync")
    without = original.replace(b", xurl,", b",")
    assert tex.read_bytes() == without, tex.read_bytes()
    request(root, "clean", tex.name, "sync")
    change(yu, "amsart(", "amsart(xurl=true, ")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == without.replace(
        br"\begin{document}", b"\\usepackage{xurl}\r\n" + br"\begin{document}")
    request(root, "clean", yu.name, "sync")
    before = tex.read_bytes()
    change(yu, r'\typewriter("sec:auxiliary-claim")', r'\typewriter("sec:replacement-claim")')
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == before.replace(
        br"\texttt{sec:auxiliary-claim}", br"\texttt{sec:replacement-claim}")
    request(root, "clean", tex.name, "sync")


def brace_settings(root):
    root.mkdir()
    for use_package in (False, True):
        sub = root / ("with-symbols" if use_package else "ordinary")
        sub.mkdir()
        tex, yu = sub / "main.tex", sub / "main.yu"
        package = br"\usepackage{mathtools,bm} % keep both" if use_package else br"\usepackage{amsmath} % keep this"
        formula = br"Let $t\coloneqq\underbrace{x+y}_{n}$." if use_package else br"Let $t=\overbrace{x+y}^{n}$."
        original = b"\r\n".join((br"\documentclass{amsart}", package, br"\begin{document}",
                                  formula, br"\end{document}", b""))
        tex.write_bytes(original)
        request(sub, "applied", tex.name, "sync")
        option = "mathtools=true, "
        assert (option in yu.read_text()) == use_package
        if use_package:
            change(yu, option, "")
            extra = b"\\let\\underbrace\\LaTeXunderbrace\r\n\\let\\overbrace\\LaTeXoverbrace\r\n"
        else:
            change(yu, "amsart(", "amsart(" + option)
            extra = b"\\usepackage{mathtools}\r\n"
        request(sub, "applied", yu.name, "sync")
        assert tex.read_bytes() == original.replace(br"\begin{document}", extra + br"\begin{document}"), tex.read_bytes()
        request(sub, "clean", tex.name, "sync")
        if use_package:
            change(yu, "amsart(", "amsart(" + option)
            request(sub, "applied", yu.name, "sync")
            assert tex.read_bytes() == original
            request(sub, "clean", yu.name, "sync")


def appendix_headings(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    source = r"""\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{amsmath,amsthm}
\newtheorem{lemma}{補題}[section]
\makeatletter
\let\savedApp=\appendix
\renewcommand{\appendix}{\savedApp
    \gdef\thesection{\@Alph\c@section}%
    \gdef\@seccntformat##1{\expandafter\ifx\csname ##1\endcsname\section 付録\fi\csname the##1\endcsname\quad}}
\makeatother
\begin{document}
\section{本文}\label{sec:body}
付録\ref{app:a}を参照。 % preserve
\appendix
\section{計算}\label{app:a}
\begin{lemma}\label{lem:a}
\emph{結論}は $\sum_a\|U_{n,a}\|_2$ である。
\end{lemma}
\end{document}
""".replace("\n", "\r\n").encode("utf8")
    tex.write_bytes(source)
    request(root, "applied", tex.name, "sync")
    original = yu.read_text(encoding="utf8")
    assert r'\appendix(heading_only=true, "ja")' in original, original
    assert r"付録\number_ref:sec_app_a;" in original, original
    assert r"\emph[結論]" in original and "sum_a || U_(n,a) ||_2" in original, original
    change(tex, "本文", "導入")
    change(yu, "結論", "評価")
    request(root, "applied", yu.name, "sync")
    expected = source.replace("本文".encode(), "導入".encode()).replace("結論".encode(), "評価".encode())
    assert tex.read_bytes() == expected, tex.read_text(encoding="utf8")
    assert yu.read_text(encoding="utf8") == original.replace("本文", "導入").replace("結論", "評価")
    request(root, "clean", tex.name, "sync")
    change(tex, r"\|U_{n,a}\|_2", r"\Vert V_{n,a}\Vert_2")
    request(root, "applied", tex.name, "sync")
    updated = yu.read_text(encoding="utf8")
    assert "sum_a || V_(n,a) ||_2" in updated, updated
    request(root, "clean", yu.name, "sync")


def article_class_grid(root):
    root.mkdir()
    tex, yu = root / "paper.tex", root / "paper.yu"
    original = b"\r\n".join((
        br"\documentclass[b5paper,twocolumn,twoside]{article}",
        br"\setlength{\columnsep}{14pt} % keep the gutter",
        br"\begin{document}",
        br"\section{Signals}",
        b"Two intervals.", br"\end{document}", b"",
    ))
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    draft = yu.read_text(encoding="utf8")
    for option in ("\narticle(", 'stock="iso-b5"', "columns=2", "twoside=true", "gutter=14"):
        assert option in draft, draft
    change(yu, "Two intervals", "Three intervals")
    request(root, "applied", yu.name, "sync")
    edited = original.replace(b"Two intervals", b"Three intervals")
    assert tex.read_bytes() == edited, tex.read_bytes()
    revised = edited.replace(b"twocolumn", b"onecolumn")
    tex.write_bytes(revised)
    request(root, "applied", tex.name, "sync")
    result = yu.read_text(encoding="utf8")
    assert "columns=2" not in result and "gutter=" not in result and "Three intervals" in result, result
    assert tex.read_bytes() == revised
    request(root, "clean", yu.name, "sync")


def article_text_metrics(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = b"\r\n".join((
        br"\documentclass[11pt]{article}",
        br"\usepackage[T1]{fontenc} % chosen by the author",
        br"\usepackage{amsmath, lmodern, microtype} % other packages",
        br"\setlength{\emergencystretch}{2em} % keep the unit",
        br"\begin{document}",
        b"Two intervals.", br"\end{document}", b"",
    ))
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    src = yu.read_text(encoding="utf8")
    assert "use std::mark::js::*" in src and "\narticle(" in src, src
    assert "lmodern=true" in src and "emergency_stretch=2" in src, src
    change(yu, "lmodern=true", "lmodern=false")
    change(yu, "emergency_stretch=2", "emergency_stretch=3")
    change(tex, "Two intervals", "Three intervals")
    request(root, "applied", yu.name, "sync")
    edited = original.replace(b"lmodern, ", b"").replace(b"2em", b"3em").replace(b"Two", b"Three")
    assert tex.read_bytes() == edited, tex.read_bytes()
    assert "Three intervals" in yu.read_text(encoding="utf8")
    request(root, "clean", tex.name, "sync")
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf8") == src
    request(root, "clean", yu.name, "sync")


def text_metrics(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = b"\r\n".join((
        br"\documentclass[11pt]{amsart}",
        br"\usepackage[T1]{fontenc}",
        br"\usepackage{lmodern, microtype} % local package choices",
        br"\begin{document}",
        br"\section{Introduction}", b"Two intervals.", br"\end{document}", b"",
    ))
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    src = yu.read_text(encoding="utf-8")
    assert "lmodern=true, microtype=true" in src, src
    change(yu, "lmodern=true, ", "")
    request(root, "applied", yu.name, "sync")
    edited = original.replace(b"lmodern, ", b"")
    assert tex.read_bytes() == edited
    request(root, "clean", tex.name, "sync")
    change(yu, "microtype=true", "lmodern=true, microtype=true")
    request(root, "applied", yu.name, "sync")
    added = edited.replace(br"\begin", b"\\usepackage{lmodern}\r\n\\begin")
    assert tex.read_bytes() == added
    request(root, "clean", yu.name, "sync")
    tex.write_bytes(edited)
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == src.replace("lmodern=true, ", "")
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == src
    request(root, "clean", tex.name, "sync")


def js_theorem_list(root):
    root.mkdir()
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}
\usepackage{amsthm,enumitem}
\newtheorem{lemma}{Lemma}
\setlist[enumerate]{leftmargin=2em,itemsep=0.25em}
\begin{document}
\begin{lemma}[基本形]\label{min}
\begin{enumerate}[ label = (\alph*) , topsep=.4em ] % keep this
  \item 最初の場合。
  \item 次の場合。
\end{enumerate}
\end{lemma}
\end{document}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    request(root, "applied", tex.name, "sync")
    label = 'label="(a)"'
    style = label + ', upright=true'
    assert label in yu.read_text(encoding="utf8")
    change(yu, label, style)
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original.replace(br"(\alph*)", br"\textup{(\alph*)}")
    change(yu, style, label)
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original
    change(tex, r"(\alph*)", r"\textup{(\Alph*)}")
    incoming = tex.read_bytes()
    request(root, "applied", tex.name, "sync")
    assert 'label="(A)", upright=true' in yu.read_text(encoding="utf8")
    change(yu, "次の場合", "残りの場合")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == incoming.replace("次の場合".encode(), "残りの場合".encode())
    request(root, "clean", yu.name, "sync")


def item_terms(root):
    fixture(root)
    main, draft = (root / p for p in (ENTRY, DRAFT))
    source = r"""\documentclass[uplatex]{jsarticle}
\usepackage{enumitem}
\begin{document}
\begin{enumerate}[start=3]
    \item First.
    \item[\textbf{Q.}] Question?
        \par\noindent\textbf{A.} Answer. % keep the answer with its question
    \item Second.
\end{enumerate}
\end{document}
""".replace("    ", "\t").replace("\n", "\r\n").encode()
    main.write_bytes(source)
    request(root, "applied", action="sync")
    initial = draft.read_text(encoding="utf8")
    for s in ("3. First.", r"- \term[\strong[Q.]] Question?", "Answer.", "4. Second."):
        assert s in initial, initial
    assert main.read_bytes() == source
    change(draft, "Q.", "Test.")
    change(main, "Second.", "Last.")
    request(root, "applied", DRAFT, "sync")
    source = source.replace(b"Q.", b"Test.").replace(b"Second.", b"Last.")
    assert main.read_bytes() == source, main.read_bytes()
    assert "4. Last." in draft.read_text(encoding="utf8")
    change(draft, "Answer.", "Solution.")
    request(root, "applied", DRAFT, "sync")
    assert main.read_bytes() == source.replace(b"Answer.", b"Solution.")
    change(main, "Test.", "Exercise.")
    request(root, "applied", DRAFT, "sync")
    updated = draft.read_text(encoding="utf8")
    assert r"- \term[\strong[Exercise.]] Question?" in updated, updated
    assert "4. Last." in updated
    request(root, "clean", DRAFT, "sync")


def list_settings(root):
    # One list overrides the shared preamble and an unrelated item also
    # changes. The other list and both comments keep their original bytes.
    root.mkdir(parents=True)
    tex, yu, chapter = root / "main.tex", root / "main.yu", root / "chapter.tex"
    original = r"""\documentclass[11pt]{amsart}
\usepackage{enumitem}
\setlist[enumerate]{leftmargin=2em,itemsep=0.25em,topsep=0.25em}
\begin{document}
\section{Introduction}
\input{chapter}
\end{document}
""".replace("\n", "\r\n").encode()
    body = r"""\begin{enumerate}[label=\textup{(\roman*)}] % preserve this label
  \item The upper estimate.
  \item The lower estimate.
\end{enumerate}

The reverse direction.
\begin{enumerate} % preserve the default
  \item We use the lower bound.
  \item We use the upper bound.
\end{enumerate}
""".replace("\n", "\r\n").encode()
    tex.write_bytes(original)
    chapter.write_bytes(body)
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8").count("spacing=0.25") == 2
    change(yu, "spacing=0.25", "spacing=0.5")
    change(yu, "upper estimate", "upper estimate for the first map")
    plan = request(root, "ready", yu.name)
    assert chapter.read_bytes() == body
    apply(root, "applied", plan, yu.name)
    edited = body.replace(b"] %", b",itemsep=0.5em] %").replace(
        b"upper estimate", b"upper estimate for the first map")
    assert chapter.read_bytes() == edited and tex.read_bytes() == original
    change(yu, "spacing=0.5", "spacing=0.75")
    change(yu, "spacing=0.25", "spacing=0")
    request(root, "applied", yu.name, "sync")
    assert chapter.read_bytes() == edited.replace(b"0.5em", b"0.75em").replace(
        b"{enumerate} %", b"{enumerate}[itemsep=0em] %")
    assert tex.read_bytes() == original
    request(root, "clean", tex.name, "sync")


def point_list_settings(root):
    root.mkdir()
    tex, yu, chapter = root / "main.tex", root / "main.yu", root / "chapter.tex"
    original = br"""\documentclass[11pt]{amsart}
\usepackage{enumitem}
\setlist[enumerate]{leftmargin=2em,itemsep=3pt,topsep=5pt}
\begin{document}
\input{chapter}
\end{document}
""".replace(b"\n", b"\r\n")
    body = br"""First list.
\begin{enumerate} % leave the defaults alone
  \item The upper bound.
  \item The lower bound.
\end{enumerate}

Second list.
\begin{enumerate}[leftmargin=20pt, itemsep=2pt] % local
  \item The first estimate.
  \item The next estimate.
\end{enumerate}
""".replace(b"\n", b"\r\n")
    tex.write_bytes(original)
    chapter.write_bytes(body)
    request(root, "applied", tex.name, "sync")
    assert "spacing_pt=3, margin=2, around_pt=5" in yu.read_text()
    assert "spacing_pt=2, margin_pt=20, around_pt=5" in yu.read_text()
    change(yu, "spacing_pt=3", "spacing_pt=3.5")
    change(yu, "margin_pt=20", "margin_pt=22")
    change(chapter, "next estimate", "final estimate")
    plan = request(root, "ready", yu.name)
    remote = body.replace(b"next estimate", b"final estimate")
    assert chapter.read_bytes() == remote
    apply(root, "applied", plan, yu.name)
    expected = remote.replace(b"{enumerate} %", b"{enumerate}[itemsep=3.5pt] %")
    expected = expected.replace(b"leftmargin=20pt", b"leftmargin=22pt")
    assert chapter.read_bytes() == expected, chapter.read_text()
    assert tex.read_bytes() == original and "final estimate" in yu.read_text()
    change(tex, "topsep=5pt", "topsep=6pt")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text().count("around_pt=6") == 2
    request(root, "clean", yu.name)


def citation_notes(root):
    root.mkdir(parents=True)
    tex, yu = root / "main.tex", root / "main.yu"
    original = r"""\documentclass[11pt]{amsart}
\usepackage{amsmath}
\begin{document}
\section{Introduction}
See \cite[Section~3\(\frac12\).20, pp.~143--144]{sample}. % edition
Also \cite[Theorem~3]{sample}.
\bibliographystyle{plain}
\bibliography{refs}
\end{document}
""".encode()
    tex.write_bytes(original)
    bib = root / "refs.bib"
    book = b"@book{sample,author={A. Writer},title={Notes on intervals},year={2026},publisher={Books}}\n"
    bib.write_bytes(book)
    request(root, "applied", tex.name, "sync")
    text = yu.read_text(encoding="utf-8")
    assert '\\bib_note("sample")[Section\u00a03$ frac(1,2) $.20, pp.\u00a0143–144]' in text
    assert '\\bib_at("sample", "Theorem\u00a03")' in text
    change(yu, "frac(1,2)", "frac(1,3)")
    request(root, "applied", yu.name, "sync")
    assert tex.read_bytes() == original.replace(br"\frac12", br"\frac13")
    assert bib.read_bytes() == book
    request(root, "clean", yu.name, "sync")
    change(tex, r"\frac13", r"\frac14")
    request(root, "applied", tex.name, "sync")
    assert yu.read_text(encoding="utf-8") == text.replace("frac(1,2)", "frac(1,4)")
    request(root, "clean", tex.name, "sync")


def macro_definitions(root):
    # Preserve call sites, inline comments, source line endings and
    # independent body edits in a different leaf.
    root.mkdir()
    tex = root / "main.tex"
    macros = root / "preamble.tex"
    draft = root / "main.yu"
    definitions = (
        b"\\newcommand{\\Meas}{\\mathcal M^{+}} % M and \\Meas\r\n"
        b"\\newcommand{\\nK}[1]{\\|#1\\|_{K,E}}\r\n"
        b"\\newcommand*{\\Lipplus}{\\operatorname{Lip}^{+}_{1}}\r\n"
        b"\\renewcommand{\\baselinestretch}{0.93}\r\n"
    )
    body = br"""\documentclass{amsart}
\usepackage{amsmath}
\input{preamble}
\begin{document}
The first use of $\Meas$ and $\Lipplus$ and $\nK{x}$.
Another $\Meas$ and $\Lipplus$ and $\nK{y}$.
\end{document}
"""
    tex.write_bytes(body)
    macros.write_bytes(definitions)
    request(root, "applied", "main.tex", "sync")
    change(draft, "cal(M)", "cal(Z)")
    change(draft, 'op("Lip")', 'op("Lips")')
    change(draft, "_(K,E)", "_(H,E)")
    change(draft, "first use", "first example")
    request(root, "applied", "main.yu", "sync")
    expect = definitions.replace(b"mathcal M", b"mathcal Z")
    expect = expect.replace(b"{Lip}", b"{Lips}").replace(b"{K,E}", b"{H,E}")
    assert macros.read_bytes() == expect, macros.read_bytes()
    assert tex.read_bytes() == body.replace(b"first use", b"first example")
    request(root, "clean", "main.yu")
    macros.write_bytes(expect.replace(b"mathcal Z", b"mathcal N"))
    request(root, "applied", "main.tex", "sync")
    assert "cal(N)" in draft.read_text(encoding="utf-8")
    request(root, "clean", "main.tex")

    # The standalone example sheet has no ordinary prose at all.
    sheet = root / "sheet"
    sheet.mkdir()
    macro = b"\\newcommand{\\Gm}[1]{\\Gamma^{\\times_1\\infty}_{#1}}\r\n"
    (sheet / "preamble.tex").write_bytes(definitions + macro)
    request(sheet, "applied", "preamble.tex", "sync")
    change(sheet / "preamble.yu", "0.93", "0.95")
    change(sheet / "preamble.yu", "times_1", "times_2")
    request(sheet, "applied", "preamble.yu", "sync")
    assert (sheet / "preamble.tex").read_bytes() == (
        definitions.replace(b"0.93", b"0.95") + macro.replace(b"times_1", b"times_2")
    )
    request(sheet, "clean", "preamble.tex")

    change(draft, "cal(N)", "bb(G)")
    request(root, "applied", "main.yu", "sync")
    assert macros.read_bytes() == expect.replace(b"mathcal Z", b"mathbb G")
    assert tex.read_bytes() == body.replace(b"first use", b"first example")
    request(root, "clean", "main.yu")

    # Never turn an unsupported declaration into many expanded calls.
    change(draft, "bb(G)", "bb(G)_(2)")
    old = snapshot(root)
    result = request(root, "error", "main.yu", "sync")
    assert "定義" in result["error"], result
    assert snapshot(root) == old


def style_definitions(root):
    # A shared package is a source for the declaration, never for the
    # prose alignment. Inactive comments and text after endinput stay put.
    root.mkdir()
    main = root / "main.tex"
    package = root / "notation.sty"
    part = root / "example.tex"
    draft = root / "main.yu"
    source = br"""\documentclass{amsart}
\usepackage{amsmath,amssymb}
\usepackage{notation}
\begin{document}
\tableofcontents
\section*{Notation}
\addcontentsline{toc}{section}{Notation}
Write $\Meas$ for the positive measures.
\input{example}
\end{document}
"""
    definitions = (
        "% 共通表記\r\n".encode()
        + b"% \\newcommand{\\Meas}{\\mathcal M^{+}}\r\n"
        + b"\\newcommand{\\Meas}{\\mathcal M^{+}} % belongs to\r\n"
        + b"\\endinput\r\n\\newcommand{\\Meas}{\\mathcal M^{+}}\r\n"
    )
    text = b"Every Dirac measure belongs to $\\Meas$.\n"
    main.write_bytes(source)
    package.write_bytes(definitions)
    part.write_bytes(text)
    request(root, "applied", "main.tex", "sync")
    change(draft, "cal(M)", "bb(G)")
    change(draft, "[Notation]", "[Conventions]")
    change(draft, "belongs to", "lies in")
    plan = request(root, "ready", "main.yu")
    assert {item["path"] for item in plan["files"]} >= {"notation.sty", "main.tex", "example.tex"}
    apply(root, "applied", plan, "main.yu")
    now = definitions.replace(b"mathcal M^{+}} %", b"mathbb G^{+}} %")
    assert package.read_bytes() == now
    assert main.read_bytes() == source.replace(b"{Notation}", b"{Conventions}")
    assert part.read_bytes() == text.replace(b"belongs to", b"lies in")
    assert any(p.read_bytes() == definitions for p in root.glob("Fuzukue-backups/sync-*/notation.sty"))
    request(root, "clean", "main.tex")

    # A change in the package after planning invalidates the complete plan.
    change(draft, "bb(G)", "cal(P)")
    plan = request(root, "ready", "main.yu")
    package.write_bytes(b"% coauthor\n" + now)
    old = snapshot(root)
    apply(root, "error", plan, "main.yu")
    assert snapshot(root) == old


def inline_notes(root):
    root.mkdir()
    source, draft = root / "main.tex", root / "main.yu"
    text = r"""\documentclass{amsart}
\begin{document}
  Before.\footnote{First with \emph{emphasis} and $x_i^2$.}% preserve
  Manual.\footnote[7]{A special mark.} After.
\end{document}
""".replace("\n", "\r\n")
    source.write_bytes(text.encode())
    request(root, "applied", "main.tex", "sync")
    yu = draft.read_text(encoding="utf8")
    assert r"\footnote[First with" in yu and r"\footnote(number=7)[A special mark.]" in yu, yu
    for old, new in [("emphasis", "attention"), ("special mark", "fixed number")]:
        change(draft, old, new)
        request(root, "applied", "main.yu", "sync")
        text = text.replace(old, new)
        assert source.read_bytes() == text.encode(), source.read_bytes()
        request(root, "clean", "main.tex")
    change(source, "attention", "detail")
    request(root, "applied", "main.tex", "sync")
    assert r"\emph[detail]" in draft.read_text(encoding="utf8"), draft.read_text(encoding="utf8")
    request(root, "clean", "main.yu")


def excerpt_counters(root):
    for cls in ("ltjsarticle", "amsart", "article"):
        work = root / cls
        work.mkdir(parents=True)
        tex, yu = work / "main.tex", work / "main.yu"
        original = (r"\documentclass{" + cls + r"""}
\usepackage{hyperref}
\setcounter{section}{-1}
\begin{document}
\pdfbookmark[0]{Reading guide}{read}
\section{Introduction}
Start here.
\setcounter{section}{3} % continue a chapter
\section{Main}
\setcounter{subsection}{1}
\subsection{Estimate}
\addtocounter{subsection}{2}
\subsection{Comparison}
See the results.
\end{document}
""").replace("\n", "\r\n").encode()
        tex.write_bytes(original)
        request(work, "applied", "main.tex", "sync")
        assert r'\bookmark("Reading guide")' in yu.read_text()
        for before, after, old, new in (
            ("Reading guide", "Start reading", b"Reading guide", b"Start reading"),
            ('("section", 3)', '("section", 4)', b"{section}{3}", b"{section}{4}"),
            ('("section", -1)', '("section", 2)', b"{section}{-1}", b"{section}{2}"),
            ('("subsection", 2)', '("subsection", -1)', b"{subsection}{2}", b"{subsection}{-1}"),
        ):
            change(yu, before, after)
            request(work, "applied", "main.yu", "sync")
            original = original.replace(old, new)
            assert tex.read_bytes() == original
            request(work, "clean", "main.tex")
        tex.write_bytes(original.replace(b"{subsection}{1}", b"{subsection}{3}"))
        change(yu, "See the results.", "Compare results.")
        request(work, "applied", "main.tex", "sync")
        assert r'\set_counter("subsection", 3)' in yu.read_text()
        assert b"Compare results." in tex.read_bytes()
        request(work, "clean", "main.yu")


def bookmarked_heading(root):
    # The same macro and key are used in two parts of the manuscript.
    # The key prefix is local to each call, and only the title is printed.
    root.mkdir()
    text = r"""\documentclass{ltjsarticle}
\usepackage{hyperref,needspace,caption}
\newcommand{\Stream}{first}
\newcommand{\Stage}[2]{\par\needspace{5\baselineskip}\phantomsection\label{\Stream:#1}%
\pdfbookmark[3]{#2}{\Stream-nav:#1}\subsubsection*{#2}}
\begin{document}
\hyperref[first:start]{Open first} (\pageref{first:start}).
\hyperref[second:start]{Open second} (\pageref{second:start}).
\section{Introduction}
\Stage{start}{Initial setup}
\hyperref[\Stream:start]{Back to first}.
\begin{figure}[h]\centering
A picture.
\caption*{\textbf{No number.} $x+y$.}
\end{figure}
\renewcommand{\Stream}{second}
\Stage{start}{Final setup}
\hyperref[\Stream:start]{Back to second}.
Done.
\end{document}
""".replace("\n", "\r\n")
    source, draft = root / "main.tex", root / "main.yu"
    source.write_bytes(text.encode())
    request(root, "applied", "main.tex", "sync")
    yu = draft.read_text(encoding="utf-8")
    assert r"\missing" not in yu and yu.count("setup") == 2, yu
    assert yu.count(r"\need_lines(5)") == 2, yu
    for prefix, title in [("first", "Initial setup"), ("second", "Final setup")]:
        key = f"sec_{prefix}_start"
        assert rf'\link_to("{key}")[Open {prefix}] (\page_ref:{key};)' in yu, yu
        assert rf'\subsubsection_title(bookmark=3, ref="{key}")[{title}]' in yu, yu
        assert rf'\link_to("{key}")[Back to {prefix}]' in yu, yu
    assert "\n    \\figcaption(numbered=false):\n        \\strong[No number.]" in yu, yu
    for before, after in [("Initial setup", "Initial state"), ("No number.", "A note.")]:
        change(draft, before, after)
        request(root, "applied", "main.yu", "sync")
        text = text.replace(before, after)
        assert source.read_bytes() == text.encode(), source.read_bytes()
        request(root, "clean", "main.tex")


def page_titles(root):
    root.mkdir()
    source, draft = root / "main.tex", root / "main.yu"
    text = r"""\documentclass{jsbook}
\usepackage{hyperref}
\begin{document}
\chapter*{序章}\phantomsection
\addcontentsline{toc}{chapter}{序章}\markboth{序章}{序章}\label{ch:a}
本文中の序章。
\chapter*{続編}\label{ch:b}
\markboth{左の柱}{右の柱}
続きの本文。
\markright{奇数頁の柱}
末尾。
\end{document}
"""
    source.write_bytes(text.encode())
    request(root, "applied", source.name, "sync")
    yu = draft.read_text(encoding="utf-8")
    assert r'\page_titles(both="序章")' in yu and r'\odd_title("奇数頁の柱")' in yu
    change(draft, '[序章]', '[序論]')
    request(root, "applied", draft.name, "sync")
    text = text.replace(r"\chapter*{序章}", r"\chapter*{序論}").replace("{chapter}{序章}", "{chapter}{序論}")
    assert source.read_bytes() == text.encode(), source.read_bytes()
    change(draft, 'both="序章"', 'both="序文"')
    change(draft, "左の柱", "偶数頁")
    change(draft, "奇数頁の柱", "末尾の柱")
    request(root, "applied", draft.name, "sync")
    text = text.replace("{序章}{序章}", "{序文}{序文}").replace("左の柱", "偶数頁").replace("奇数頁の柱", "末尾の柱")
    assert source.read_bytes() == text.encode(), source.read_bytes()
    change(source, "右の柱", "奇数頁")
    request(root, "applied", source.name, "sync")
    assert 'odd="奇数頁"' in draft.read_text(encoding="utf-8")
    request(root, "clean", draft.name)


def article_summary(root):
    for columns, early in [(False, True), (False, False), (True, True), (True, False)]:
        topic = root / f"{columns}-{early}"
        topic.mkdir(parents=True)
        tex, draft = topic / "main.tex", topic / "main.yu"
        summary = r"""\begin{abstract}
  近似を調べる。$\mathcal{X}$ の場合。

  次に極限を取る。% keep the comment here
\end{abstract}
"""
        title = "\\maketitle\n"
        option = ",twocolumn" if columns else ""
        text = (r"\documentclass[uplatex" + option + r"]{jsarticle}" "\n"
                r"\title{写像}\date{春}" "\n" r"\begin{document}" "\n"
                + (summary + title if early else title + summary)
                + r"\section{動機}" "\n" "本文。\n" r"\end{document}" "\n")
        original = text.replace("\n", "\r\n").encode()
        tex.write_bytes(original)
        request(topic, "applied", tex.name, "sync")
        yu = draft.read_text(encoding="utf-8")
        option = ", column=true" if columns and not early else ""
        tag = rf'\abstract(name="概要"{option}):'
        assert tag in yu and "summary_block" not in yu, yu
        assert (yu.index(tag) < yu.index(r"\title")) == (early and not columns), yu
        assert "\n    近似" in yu and "\n\n    次に" in yu, yu
        change(draft, "近似", "収束")
        change(draft, "cal(X)", "cal(Y)")
        request(topic, "applied", draft.name, "sync")
        expected = original.replace("近似".encode(), "収束".encode())
        expected = expected.replace(br"\mathcal{X}", br"\mathcal{Y}")
        assert tex.read_bytes() == expected, tex.read_bytes()
        change(tex, "次に極限", "最後に極限")
        request(topic, "applied", tex.name, "sync")
        assert draft.read_text(encoding="utf-8") == (
            yu.replace("近似", "収束").replace("cal(X)", "cal(Y)").replace("次に極限", "最後に極限")
        )
        request(topic, "clean", draft.name)


def lecture_index(root):
    root.mkdir()
    source, draft = root / "main.tex", root / "main.yu"
    text = r"""\documentclass[uplatex,dvipdfmx]{jsarticle}
\usepackage{hyperref}
\newcommand{\sub}[1]{\par\addvspace{1ex}\noindent #1\par}
\newcommand{\go}[2]{\hyperref[#1]{#2}\,{\scriptsize p.\pageref*{#1}}}
\newcommand{\atpage}[1]{\hyperref[#1]{\textsf{p.\pageref*{#1}}}}
\newcommand{\lineitem}[4]{\par\noindent%
 \makebox[.075\linewidth][l]{\atpage{#1}}%
 \makebox[.285\linewidth][l]{\hyperref[#1]{$#2$}}%
 #3\hfill #4\par}
\begin{document}
\section{概要}\label{sec:intro}
\go{sec:limit}{極限に移動}と\go{note:case}{例に移動}。
\sub{例外}\phantomsection\label{note:case}
一つの例。
\newpage
\section{極限}\label{sec:limit}
\lineitem{sec:intro}{X}{完備空間}{A}
\lineitem{sec:limit}{Y}{距離空間}{B}
\end{document}
"""
    source.write_bytes(text.encode())
    request(root, "applied", source.name, "sync")
    yu = draft.read_text(encoding="utf-8")
    for part in ('index_row(page=0.075, symbol=0.285)', r'\link_to("sec_limit")[極限に移動]',
                 r'\page_number:sec_limit;', r'\jump("note:case")[例に移動]',
                 r'\anchor_page(link=false,"note:case")', r'\anchor("note:case")',
                 r'\link_to("sec_intro")[$ X $]', r'\link_to("sec_limit")[$ Y $]'):
        assert part in yu, (part, yu)
    assert "##:" not in yu
    change(draft, "極限に移動", "極限へ")
    change(draft, "完備空間", "可分空間")
    request(root, "applied", draft.name, "sync")
    text = text.replace("極限に移動", "極限へ").replace("完備空間", "可分空間")
    assert source.read_bytes() == text.encode(), source.read_bytes()
    change(source, "距離空間", "確率空間")
    request(root, "applied", source.name, "sync")
    assert "確率空間" in draft.read_text(encoding="utf-8")
    request(root, "clean", draft.name)


def typed_references(root):
    root.mkdir()
    main, draft = root / "main.tex", root / "main.yu"
    tex = r"""\documentclass[uplatex]{jsarticle}
\usepackage{amsmath,amsthm,hyperref,cleveref}
\newtheorem{thm}{定理}
\newtheorem{lem}[thm]{補題}
\Crefname{thm}{定理}{定理}
\Crefname{equation}{式}{式}
\begin{document}
参照先は  \Cref{lem:aux}。 % keep the author's spacing
\begin{lem}\label{lem:aux}
  質量を固定する。
\end{lem}
\begin{thm}\label{thm:main}
  主結果。
  \begin{equation}\label{eq:test}
    x=1
  \end{equation}
\end{thm}
別の参照は\Cref{eq:test}。
組の参照は  \Cref{lem:aux, thm:main}。 % retain key spacing
\end{document}
"""
    main.write_bytes(tex.encode())
    request(root, "applied", main.name, "sync")
    assert r"\Cref:lem_aux;" in draft.read_text(encoding="utf-8")
    change(main, "主結果", "主結果の補足")
    change(draft, r"\Cref:lem_aux;", r"\Cref:thm_main;")
    request(root, "applied", draft.name, "sync")
    merged = tex.replace("主結果", "主結果の補足").replace(r"\Cref{lem:aux}", r"\Cref{thm:main}")
    assert main.read_bytes() == merged.encode(), main.read_text()
    assert "主結果の補足" in draft.read_text(encoding="utf-8")
    request(root, "clean", main.name)
    change(main, r"\Cref{thm:main}", r"\Cref{eq:test}")
    request(root, "applied", main.name, "sync")
    assert draft.read_text(encoding="utf-8").count(r"\Cref:eq_test;") == 2
    change(draft, r'\Cref("lem_aux, thm_main")', r'\Cref("lem_aux, eq_test")')
    request(root, "applied", draft.name, "sync")
    expected = merged.replace(r"\Cref{thm:main}", r"\Cref{eq:test}").replace(
        r"\Cref{lem:aux, thm:main}", r"\Cref{lem:aux, eq:test}")
    assert main.read_bytes() == expected.encode(), main.read_text()
    request(root, "clean", main.name)
    change(main, r"\Cref{lem:aux, eq:test}", r"\Cref{thm:main, lem:aux, eq:test}")
    request(root, "applied", main.name, "sync")
    assert r'\Cref("thm_main, lem_aux, eq_test")' in draft.read_text(encoding="utf-8")
    request(root, "clean", draft.name)


def assert_command_pair(root, tex, yu, *, occurrence=0):
    # A command remains selectable at the backslash, throughout the
    # argument and up to the last closing delimiter. No composer needed.
    env = dict(os.environ, FUZUKUE_YUMARK_CANVAS=str(root / "unused"))

    def site(path, term, index):
        text = (root / path).read_bytes().decode()
        prefix = term.join(text.split(term)[:index + 1])
        assert text[len(prefix):].startswith(term), (path, term, index)
        assert "\n" not in term
        start = {"line": prefix.count("\n"),
                 "character": len(prefix.split("\n")[-1].encode("utf-16-le")) // 2}
        end = dict(start, character=start["character"] + len(term.encode("utf-16-le")) // 2)
        return path, start, end

    left = site("main.tex", tex, occurrence)
    right = site("main.yu", yu, 0)
    for (path, a, b), expected in ((left, right), (right, left)):
        for column in (a["character"], b["character"] - 1):
            cursor = dict(a, character=column, encoding="utf-16")
            hit = request(root, "positions", path, "positions", position=cursor, env=env)["target"]
            assert hit and hit["kind"] == "command", (tex, yu, path, cursor, hit)
            assert (hit["path"], hit["start"], hit["end"]) == expected, (cursor, expected, hit)


def formula_references(root):
    root.mkdir()
    main, draft = root / "main.tex", root / "main.yu"
    tex = r"""\documentclass[uplatex]{jsarticle}
\usepackage{amsmath,amsthm,hyperref}
\newtheorem{lem}{補題}
\providecommand{\lemautorefname}{補題}
\newcommand{\myref}[1]{\hyperref[#1]{\textsf{(\ref*{#1})}}}
\begin{document}
\section{準備}\label{sec:start}
比較する。\eqref{eq:first}を使う。
\[
  a\overset{\eqref{eq:first}}{=}b % keep this spacing
\]
\begin{lem}\label{lem:split}
  質量を固定する。
\end{lem}
\begin{equation}\label{eq:first}a=1\end{equation}
\begin{equation}\label{eq:later}b=1\end{equation}
\[
  A\xrightarrow{\text{\autoref{lem:split}と\myref{eq:later}}}B
\]
\end{document}
"""
    main.write_bytes(tex.encode())
    request(root, "applied", main.name, "sync")
    initial = draft.read_text(encoding="utf-8")
    assert r'overset(\eqnum("eq_first"),=)' in initial, initial
    assert r'"補題" \refnum("lem_split") "と" \eqnum("eq_later")' in initial, initial
    assert_command_pair(root, r"\eqref{eq:first}", r"\paren_ref:eq_first;")
    assert_command_pair(root, r"\eqref{eq:first}", r'\eqnum("eq_first")', occurrence=1)
    assert_command_pair(root, r"\autoref{lem:split}", r'\refnum("lem_split")')
    assert_command_pair(root, r"\myref{eq:later}", r'\eqnum("eq_later")')
    assert not any("数式内の参照" in s for s in json.loads(
        draft.with_suffix(".yu.map.json").read_bytes())["project"]["notes"])
    # A coauthor edits the lemma while I change only the first math target.
    change(main, "質量を固定する", "質量を保存する")
    change(draft, r'\eqnum("eq_first")', r'\eqnum("eq_later")')
    request(root, "applied", draft.name, "sync")
    expected = tex.replace("質量を固定する", "質量を保存する").replace(
        r"\overset{\eqref{eq:first}}", r"\overset{\eqref{eq:later}}")
    assert main.read_bytes() == expected.encode(), main.read_text()
    assert "質量を保存する" in draft.read_text(encoding="utf-8")
    request(root, "clean", main.name)
    # The coauthor switches a reference inside a custom macro. Its
    # source spelling, comments and unrelated prose links are untouched.
    change(main, r"\myref{eq:later}", r"\myref{eq:first}")
    request(root, "applied", main.name, "sync")
    current = draft.read_text(encoding="utf-8")
    assert r'"と" \eqnum("eq_first")' in current, current
    assert r'overset(\eqnum("eq_later"),=)' in current
    request(root, "clean", draft.name)
    # In the opposite direction edit only the key, even if a custom
    # wrapper produced the number inside a mixed text/number atom.
    change(draft, r'"と" \eqnum("eq_first")', r'"と" \eqnum("eq_later")')
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == expected.encode(), main.read_text()
    request(root, "clean", main.name)


def formula_captions(root):
    root.mkdir()
    main, draft = root / "main.tex", root / "main.yu"
    tex = r"""\documentclass[uplatex]{jsarticle}
\usepackage{amsmath,xcolor,hyperref}
\newcommand{\jump}[2]{\hyperref[#1]{#2}\,\textcolor{blue}{\scriptsize p.\pageref*{#1}}}
\begin{document}
\section{準備}
\[ a\xrightarrow{\text{\jump{sec:first}{比較}}}b \] % keep this
\newpage
\section{場合分け}\label{sec:first}
条件を見る。
\newpage
\section{応用}\label{sec:later}
結果を見る。
\end{document}
"""
    main.write_bytes(tex.encode())
    request(root, "applied", main.name, "sync")
    initial = draft.read_text(encoding="utf-8")
    assert r'\mathlink(page=true, "sec_first", "比較")' in initial, initial
    assert_command_pair(root, r"\jump{sec:first}{比較}", r'\mathlink(page=true, "sec_first", "比較")')
    assert not any("式内の" in s for s in json.loads(
        draft.with_suffix(".yu.map.json").read_bytes())["project"]["notes"])
    change(draft, '"sec_first", "比較"', '"sec_later", "詳細"')
    change(main, "条件を見る", "条件を検討する")
    request(root, "applied", draft.name, "sync")
    expected = tex.replace("条件を見る", "条件を検討する").replace(
        r"\jump{sec:first}{比較}", r"\jump{sec:later}{詳細}")
    assert main.read_bytes() == expected.encode(), main.read_text()
    request(root, "clean", main.name)
    change(main, r"\jump{sec:later}{詳細}", r"\jump{sec:first}{確認}")
    request(root, "applied", main.name, "sync")
    current = draft.read_text(encoding="utf-8")
    assert r'\mathlink(page=true, "sec_first", "確認")' in current, current
    request(root, "clean", draft.name)
    # Two visually identical labels can refer to the same destination.
    # Editing the second one must not touch the first or the comment.
    same = r"\jump{sec:first}{確認}"
    following = r"\[ c\xrightarrow{\text{" + same + r"}}d \] % " + same
    # An input splits the root into disjoint byte ranges. Exercise an
    # identical link before and after it, changing one at a time.
    middle = root / "middle.tex"
    middle.write_bytes("補足を読む。\n".encode())
    repeated = main.read_text(encoding="utf-8").replace(
        "結果を見る。", following).replace("条件を検討する。", r"\input{middle}")
    main.write_bytes(repeated.encode())
    request(root, "applied", main.name, "sync")
    source = draft.read_text(encoding="utf-8")
    call = r'\mathlink(page=true, "sec_first", "確認")'
    assert source.count(call) == 2
    changed = source.replace("c xrightarrow(" + call, 'c xrightarrow(' + call.replace('確認', '再確認'))
    assert changed != source
    draft.write_bytes(changed.encode())
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == repeated.replace(following, following.replace("確認", "再確認", 1)).encode()
    request(root, "clean", main.name)
    draft.write_bytes(source.encode())
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == repeated.encode()
    draft.write_bytes(source.replace(call, call.replace("確認", "参照"), 1).encode())
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == repeated.replace(same, same.replace("確認", "参照"), 1).encode()
    assert middle.read_bytes() == "補足を読む。\n".encode()
    request(root, "clean", main.name)


def equation_branches(root):
    root.mkdir()
    main, draft = root / "main.tex", root / "main.yu"
    sample = Path(__file__).resolve().parent.parent / "examples" / "tex-sync-equations" / "main.tex"
    tex = sample.read_bytes()
    main.write_bytes(tex)
    request(root, "applied", main.name, "sync")
    source = draft.read_text(encoding="utf-8")
    assert "$$::eq_pair\n" in source, source
    assert r'\label("eq_sum")' in source and r'\label("eq_other")' in source
    assert r'\eqnum("eq_sum")' in source and r"\literal(" not in source, source
    assert_command_pair(root, r"\eqref{eq:sum}", r'\eqnum("eq_sum")')
    assert_command_pair(root, r"\label{eq:other}", r'\label("eq_other")')
    change(draft, r'\eqnum("eq_sum")', r'\eqnum("eq_other")')
    change(main, "two ways to agree", "two matching outcomes")
    request(root, "applied", draft.name, "sync")
    expected = tex.replace(rb"\eqref{eq:sum}", rb"\eqref{eq:other}").replace(
        b"two ways to agree", b"two matching outcomes")
    assert main.read_bytes() == expected, main.read_text()
    request(root, "clean", main.name)
    # New terms use the printer's spacing. The existing terms, label
    # margins and alignment tabs must remain byte-for-byte unchanged.
    change(draft, "1-p", "1-p+0")
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == expected.replace(b"1-p ", b"1-p + 0 "), main.read_text()
    change(main, "1-p + 0", "1-p")
    request(root, "applied", main.name, "sync")
    current = draft.read_text(encoding="utf-8")
    assert "1-p+0" not in current and r'\eqnum("eq_other")' in current
    request(root, "clean", draft.name)
    assert_command_pair(root, r"\eqref{eq:other}", r'\eqnum("eq_other")')
    win = b"\xef\xbb\xbf" + draft.read_bytes().replace(b"\n", b"\r\n")
    draft.write_bytes(win)
    request(root, "error", draft.name, "positions")
    request(root, "applied", draft.name, "sync")
    assert_command_pair(root, r"\eqref{eq:other}", r'\eqnum("eq_other")')
    assert draft.read_bytes() == win and main.read_bytes() == expected
    change(main, "two matching outcomes", "both matching outcomes")
    draft.write_bytes(win.replace(br'\eqnum("eq_other")', br'\eqnum("eq_sum")'))
    request(root, "applied", draft.name, "sync")
    assert draft.read_bytes() == win.replace(b"two matching outcomes", b"both matching outcomes").replace(
        br'\eqnum("eq_other")', br'\eqnum("eq_sum")')
    assert main.read_bytes() == expected.replace(b"two matching outcomes", b"both matching outcomes").replace(
        br"\eqref{eq:other}", br"\eqref{eq:sum}")
    request(root, "clean", draft.name)
    assert_command_pair(root, r"\eqref{eq:sum}", r'\eqnum("eq_sum")')


def link_colors(root):
    root.mkdir()
    main, draft = root / "main.tex", root / "main.yu"
    tex = r"""\documentclass[uplatex]{jsarticle}
\usepackage[dvipdfmx,colorlinks,allcolors=blue]{hyperref} % shared palette
\begin{document}
\section{最初の節}\label{sec:first}
第\ref{sec:first}節の補足。

詳しくは\href{https://example.org}{資料}を参照。
\end{document}
"""
    main.write_bytes(tex.encode())
    request(root, "applied", main.name, "sync")
    assert r'\link_colors(link="#0000ff")' in draft.read_text(encoding="utf-8")
    change(main, "allcolors=blue", "allcolors=red")
    change(draft, "節の補足", "節の追記")
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == tex.replace("=blue", "=red").replace("節の補足", "節の追記").encode()
    after = draft.read_text(encoding="utf-8")
    assert r'\link_colors(link="#ff0000")' in after and "節の追記" in after
    request(root, "clean", draft.name)


def book_parts(root):
    root.mkdir()
    main, draft = root / "main.tex", root / "main.yu"
    tex = r"""% Book title
\documentclass[uplatex,openany]{jsbook}
\title{幾何学の基礎\\[0.5em]\large 曲率と空間}
\author{}
\date{研究会の原稿\\2026年12月}
\begin{document}
\frontmatter
\maketitle
\tableofcontents
\mainmatter
\part{測度と変換}\label{part:a}% First part
\chapter{基礎}\label{ch:base}
最初の章。
\part{距離と曲率}\label{part:b}
\chapter{応用}
第\ref{part:a}部と第\ref{part:b}部の比較。
\end{document}
"""
    main.write_bytes(tex.encode())
    request(root, "applied", main.name, "sync")
    assert draft.read_bytes().count(br"\part_title(numbered=true, ref=") == 2
    for old, new in [("測度と変換", "測度と変形"), ("曲率と空間", "曲率と測度"),
                     ("研究会の原稿", "公開講座"), ("2026年12月", "2027年1月")]:
        change(draft, old, new)
        tex = tex.replace(old, new)
    request(root, "applied", draft.name, "sync")
    assert main.read_bytes() == tex.encode()
    change(main, "距離と曲率", "距離と体積")
    request(root, "applied", main.name, "sync")
    assert "距離と体積" in draft.read_text(encoding="utf-8")
    request(root, "clean", draft.name)


def listed_heading(root):
    # One editable title supplies two arguments. Running heads, comments
    # and occurrences of the same words in the body remain independent.
    root.mkdir()
    text = r"""\documentclass{jsarticle}
\begin{document}
\tableofcontents
\section*{前書きと番号対応}
\phantomsection% 前書きと番号対応
\addcontentsline{toc}{section}{前書きと番号対応}
\markboth{前書きと番号対応}{前書きと番号対応}\label{preface}
本文中の前書きと番号対応。
\section{Introduction}
\subsection*{A map $f$}\label{detail}
\addcontentsline{toc}{subsection}{A map $f$}
Body.
\end{document}
""".replace("\n", "\r\n")
    source, draft = root / "main.tex", root / "main.yu"
    source.write_bytes(text.encode())
    request(root, "applied", "main.tex", "sync")
    yu = draft.read_text(encoding="utf-8")
    assert yu.count("toc=true") == 2 and yu.count("[前書きと番号対応]") == 1, yu
    change(draft, "[前書きと番号対応]", "[前書きと節番号]")
    request(root, "applied", "main.yu", "sync")
    text = text.replace(r"\section*{前書きと番号対応}", r"\section*{前書きと節番号}")
    text = text.replace("{section}{前書きと番号対応}", "{section}{前書きと節番号}")
    assert source.read_bytes() == text.encode(), source.read_bytes()
    change(draft, "A map $ f $", "A map $ g $")
    request(root, "applied", "main.yu", "sync")
    text = text.replace("A map $f$", "A map $g$")
    assert source.read_bytes() == text.encode(), source.read_bytes()
    request(root, "clean", "main.tex")
    source.write_bytes(text.replace("前書きと節番号", "前書きと参照先").encode())
    request(root, "applied", "main.tex", "sync")
    yu = draft.read_text(encoding="utf-8")
    assert yu.count("toc=true") == 2 and yu.count("[前書きと参照先]") == 1, yu
    request(root, "clean", "main.yu")


def contents_name(root):
    root.mkdir()
    source, draft = root / "main.tex", root / "main.yu"
    old = r"""\documentclass[11pt,a4paper]{article}
\usepackage{fontspec}
\usepackage[margin=23mm]{geometry}
\renewcommand{\contentsname}{目次}  % Keep this comment.
\renewcommand{\abstractname}{概要}
\renewcommand{\refname}{参考文献と資料}
\begin{document}
\begin{abstract}
短い要旨。
\end{abstract}
\tableofcontents
\section{Introduction}
First paragraph.
\begin{thebibliography}{9}
\bibitem{first} A. Author, Title.
\end{thebibliography}
\end{document}
""".replace("\n", "\r\n").encode()
    source.write_bytes(old)
    request(root, "applied", source.name, "sync")
    text = draft.read_text(encoding="utf8")
    assert r'\contents(name="目次", depth=3)()' in text, text
    assert r'\abstract(name="概要")' in text and "english=true" in text, text
    change(draft, 'name="目次"', 'name="章の一覧"')
    change(draft, 'name="概要"', 'name="要旨"')
    change(draft, '"参考文献と資料"', '"参考資料"')
    change(source, "First paragraph", "New paragraph")
    request(root, "applied", draft.name, "sync")
    expected = (old.replace("目次".encode(), "章の一覧".encode())
                .replace("概要".encode(), "要旨".encode())
                .replace("参考文献と資料".encode(), "参考資料".encode())
                .replace(b"First paragraph", b"New paragraph"))
    assert source.read_bytes() == expected, source.read_bytes()
    change(source, "章の一覧", "項目一覧")
    request(root, "applied", source.name, "sync")
    text = draft.read_text(encoding="utf8")
    assert 'name="項目一覧"' in text and "New paragraph." in text and 'name="要旨"' in text, text
    assert '"参考資料"' in text, text
    request(root, "clean", draft.name, "sync")


def short_contents(root):
    # A different title in the TOC should stay independent. TeX can have
    # a formula in the printed title and plain text in the outline.
    root.mkdir()
    body = r"""\documentclass{jsarticle}
\begin{document}
\tableofcontents
\part*{Overview}
\addcontentsline{toc}{part}{Overview}
\section*{A long title with $X$}\label{a}
\addcontentsline{toc}{section}{Short form}
Body text. \texttt{WiWiWiWiWi} and \verb|--flag|.
\section{Next}
\end{document}
"""
    source, draft = root / "main.tex", root / "main.yu"
    source.write_text(body, encoding="utf-8")
    request(root, "applied", "main.tex", "sync")
    text = draft.read_text(encoding="utf-8")
    assert r"\part_title(toc=true)[Overview]" in text, text
    assert 'toc_title="Short form"' in text, text
    assert r'\code("WiWiWiWiWi")' in text and r'\code("--flag")' in text, text
    fonts = Path(os.environ.get("YUMARK_FONTS", ""))
    if all((fonts / f"lmmono{n}-regular.otf").is_file() for n in (8, 9, 10, 12)):
        pdf = request(root, "preview", "main.tex", "preview", format="pdf")
        assert b"LMMono10-Regular" in base64.b64decode(pdf["pdf"], validate=True)
    change(draft, "A long title", "A revised title")
    request(root, "applied", "main.yu", "sync")
    body = body.replace("A long title", "A revised title")
    assert source.read_text(encoding="utf-8") == body
    change(draft, "Short form", "Short version")
    request(root, "applied", "main.yu", "sync")
    body = body.replace("Short form", "Short version")
    assert source.read_text(encoding="utf-8") == body
    change(draft, "Overview", "Orientation")
    request(root, "applied", "main.yu", "sync")
    assert source.read_text(encoding="utf-8") == body.replace("Overview", "Orientation")
    request(root, "clean", "main.yu")


def example(root):
    source = Path(__file__).resolve().parents[1] / "examples/tex-sync"
    entry, style, chapter = "main.tex", "distances.sty", "sections/proof.tex"
    for name in (entry, style, chapter):
        (root / name).parent.mkdir(parents=True, exist_ok=True)
        (root / name).write_bytes((source / name).read_bytes())
    originals = snapshot(root)
    result = request(root, "preview", chapter, "preview")
    assert snapshot(root) == originals
    draft = root / "main.yu"
    text = result["files"][draft.name]
    assert r"\literal(" not in text and "bb(R)" in text and "cal(F)" in text
    assert text.count(r"\author:") == 2 and r"\section_title(" in text
    if canvas := os.environ.get("FUZUKUE_YUMARK_CANVAS"):
        export = dict(entry=draft.name, files={}, sources=[text, text])
        output = subprocess.check_output(
            [canvas, "--latex-source"], input=json.dumps(export).encode(), timeout=90,
        )
        latex = json.loads(output)["sources"][0]
        assert latex.count(r"\author{") == 2 and latex.count(r"\section{") == 2, latex
        assert r"\emph{sharp}" in latex and r"\begin{proof}" in latex
        assert latex.index(r"\newpage") < latex.index(r"\section{Proof")
    request(root, "applied", entry, "sync")
    change(draft, "Interchanging", "Swapping")
    request(root, "applied", draft.name, "sync")
    for name, raw in originals.items():
        expected = raw.replace(b"Interchanging", b"Swapping") if name == chapter else raw
        assert (root / name).read_bytes() == expected, name
    change(root / chapter, "nearest point", "closest point")
    request(root, "applied", entry, "sync")
    assert b"closest point" in draft.read_bytes() and b"Swapping" in draft.read_bytes()
    request(root, "clean", draft.name)
    before = (root / chapter).read_bytes()
    change(draft, "B. Author", "B. Second")
    request(root, "applied", draft.name, "sync")
    assert (root / entry).read_bytes() == originals[entry].replace(b"B. Author", b"B. Second")
    assert (root / style).read_bytes() == originals[style]
    assert (root / chapter).read_bytes() == before
    request(root, "clean", entry)


def disconnect(root):
    """A cancelled editor must not leave the canvas composing a book."""
    canvas = os.environ.get("FUZUKUE_YUMARK_CANVAS")
    fonts = os.environ.get("YUMARK_FONTS")
    if not canvas or not fonts:
        return
    root.mkdir()
    fixture(root)
    text = request(root, "preview", ENTRY, "preview")["files"]["main.yu"]
    data = {
        "op": "build", "revision": 1, "english": False,
        "changes": {"main.yu": text + "\n\nA long section with $ x^2 + y^2 = z^2 $.\n" * 5120},
    }
    # Closing the write side before reading the response simulates the
    # disappearance of the sync process. Ordinary CLI pipes retain replies.
    result = subprocess.run(
        [canvas, "--reference-index", "main.yu", fonts, ""],
        input=json.dumps(data).encode() + b"\n", capture_output=True,
        env={**os.environ, "YUMARK_EXIT_ON_STDIN_CLOSE": "1"}, timeout=20, check=True,
    )
    assert not result.stdout, result.stdout[:256]


def desktop(root):
    """Exercise the desktop wire protocol, including shared state after a pull."""
    creation(root)
    main, draft, part = root / ENTRY, root / DRAFT, root / PART
    desktop_api = runpy.run_path(str(Path(__file__).with_name("test-v3.py")))
    file = "原稿/" + DRAFT  # workspace name precedes nested document paths
    with desktop_api["server"](SERVER, root, root.parent / "desktop-home") as address, \
            desktop_api["client"](address) as api:
        def sync(action, expect="tex_sync", **args):
            result = api("sync_tex", expect, file=file, base=base, command={"action": action, **args})
            return result.get("report")

        initial = api("sync", "snapshot", file=file)
        assert initial["tex"]
        base = initial["known"]["source"]
        for _ in range(3):
            assert not sync("status")["changed"]
        change(part, "Last", "Next")
        watched = sync("status")
        assert watched["changed"] == [PART]
        change(part, "Next", "More")
        sync("follow", "error", version=watched["version"])
        before = main.read_bytes(), part.read_bytes()
        result = sync("follow", version=sync("status")["version"])
        assert result["status"] == "applied" and not result["outgoing"]
        assert b"More paragraph" in draft.read_bytes() and before == (main.read_bytes(), part.read_bytes())
        sync("sync", "error")  # stale desktop revision
        latest = api("sync", "snapshot", file=file)
        base = latest["known"]["source"]
        assert "More paragraph" in latest["source"]
        base = api("save", "saved", file=file, base=base,
                   source=latest["source"].replace("short", "long"))["revision"]
        change(main, "short", "tiny")
        conflict = sync("follow", version=sync("status")["version"])
        assert conflict["status"] == "conflict"
        assert conflict["conflicts"][0]["yumark"] == "long"
        assert conflict["conflicts"][0]["tex"] == "tiny"
        assert sync("sync", ticket=conflict["ticket"], choices=["yumark"])["status"] == "applied"
        assert b"long" in main.read_bytes() and b"long" in draft.read_bytes()
        assert sync("sync")["status"] == "clean"


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="fuzukue sync ") as tmp:
        for case in (preview, included_targets, first_sync_reference, relative_paths, external_labels, late_inputs, long_listing_path, moved_figures, picture, sketch_coordinates, fragments, sibling_chapters, nested_chapters, chapter_insertions, saved_positions, table_widths, inference_rules, empty_set_indices, section_signs, japanese_dashes, column_styles, table_overhang, spread_table, macro_table_rows, spanning_cells, table_alignment, hooks, stock_slide_math, slide_references, switched_slides, outline, ams_settings, caption_settings, paired_layout_editor, js_theorem_list, list_settings, item_terms, point_list_settings, equation_settings, url_settings, brace_settings, appendix_headings, article_class_grid, article_text_metrics, text_metrics, engine_optics, optical_settings, japanese_citation, short_authors, ams_quotes, js_settings, paragraph_settings, line_settings, manual_references, engine_directive, reference_spacing, named_references, theorem_aliases, multiline_credits, hooked_credits, revised_credits, citation_notes, macro_definitions, style_definitions, inline_notes, page_titles, article_summary, lecture_index, typed_references, formula_references, formula_captions, equation_branches, link_colors, book_parts, listed_heading, excerpt_counters, bookmarked_heading, contents_name, short_contents, example, split_roundtrip, editor_root, chapter_page_retry, indented_roundtrip, display_continuation, equation_rows, formula_row_gaps, split_equations, upright_words, proof_titles, implication_arrows, ellipses_and_counts, binary_modulus, sized_operator_gaps, norm_delimiters, middle_delimiters, perpendicular_symbols, mathematical_tags, sans_expressions, colored_equation_sync, paragraph_counters, cases_and_matrices, floating_captions, table_literals, quotation_marks, accent_commands, commands, conflicting, follow, ownership, auxiliary, skill_styles, self_contained_bib, plot_changes, plot_coordinates, example_plot, disconnect, desktop):
            case(Path(tmp).resolve() / case.__name__)
            print(case.__name__, "OK", flush=True)
