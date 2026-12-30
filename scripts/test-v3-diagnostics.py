#!/usr/bin/env python3
"""Exercise the bundled Finder launcher with local TeX sources and a test picker."""
import argparse
import base64
import hashlib
import io
import json
import os
from pathlib import Path
import runpy
import subprocess
from tempfile import TemporaryDirectory

ARTICLE = r"""\documentclass{ltjsarticle}
\usepackage{graphicx}
\graphicspath{{plots/}}
\input{defs}
\title{PrivateProbe}
\begin{document}
\maketitle
\T{EnglishOnly}{日本語}
$\N \subset \R, \bs{x} \in \R^n$
\textattachfile{defs.tex}{Definitions}
\textattachfile{plots/plots/chart.pdf}{Chart}
\textattachfile{SecretFolder/chart.pdf}{Source}
\includegraphics{absent.png}
\plot{chart}
% \includegraphics{unrelated/main.pdf}
\end{document}
"""
SLIDES = r"""\documentclass{beamer}
\newcommand{\N}{\mathbb N}
\begin{document}
\begin{frame}{Second}
$\N$ and $\NotAvailable{x}$

\TextNotKnown{unknown}
\end{frame}
\end{document}
"""
DEFS = r"""\newif\ifjp
\jptrue
\newcommand{\T}[2]{\ifjp#2\else#1\fi}
\newcommand{\N}{\mathcal N}
\newcommand{\R}{\mathbb R}
\newcommand{\bs}[1]{\boldsymbol{#1}}
\newcommand{\plot}[1]{\includegraphics[width=.6\linewidth]{#1}}
"""


def plot_pdf():
    """A small vector chart, independent of the host's fonts and TeX install."""
    drawing = b"""0.94 0.97 0.97 rg 0 0 300 120 re f
0.68 0.76 0.76 RG 1 w 15 105 m 15 15 l 285 15 l S
0.09 0.49 0.48 RG 3 w 15 25 m 55 30 85 98 140 75 c 195 52 249 102 285 102 c S
0.90 0.45 0.18 RG 15 78 m 55 94 85 51 140 50 c 195 49 249 17 285 29 c S
"""
    parts = [b"<< /Type /Catalog /Pages 2 0 R >>",
             b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
             b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 120] /Resources << >> /Contents 4 0 R >>",
             b"<< /Length %d >>\nstream\n" % len(drawing) + drawing + b"endstream"]
    pdf = b"%PDF-1.4\n"
    refs = b"xref\n0 5\n0000000000 65535 f \n"
    for number, obj in enumerate(parts, 1):
        refs += b"%010d 00000 n \n" % len(pdf)
        pdf += b"%d 0 obj\n" % number + obj + b"\nendobj\n"
    return pdf + refs + b"trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n%d\n" % len(pdf) + b"%%EOF\n"


def verify_pdf_replies(kit):
    read = runpy.run_path(str(kit / "diagnose-v3-migration.py"))["read_reply"]

    def frame(result, data):
        header = json.dumps({"result": result, "bytes": data}).encode()
        return len(header).to_bytes(4, "big") + header

    pdf = plot_pdf()
    inline = frame("export", base64.b64encode(pdf).decode())
    binary = frame("export_pdf", len(pdf)) + pdf
    stream = io.BytesIO(inline + binary + inline)
    for _ in range(3):
        assert read(stream, "export_pdf") == pdf
    assert stream.read() == b""

    for data in (inline[:3], inline[:-1], frame("export", "bad!"),
                 frame("export_pdf", -1), frame("export_pdf", (64 << 20) + 1),
                 frame("export_pdf", str(len(pdf))), frame("export_pdf", True),
                 binary[:-1], binary.replace(b"%PDF-", b"other"),
                 binary.replace(b"%%EOF", b"other"), frame("export_tex_zip", 4) + b"PK\x03\x04"):
        try:
            read(io.BytesIO(data), "export_pdf")
        except ValueError:
            continue
        raise AssertionError("invalid transfer accepted")
    stream = io.BytesIO(binary)
    try:
        read(stream, "snapshot")
    except ValueError:
        assert stream.read() == pdf
    else:
        raise AssertionError("received a PDF for a non-export request")


def verify(kit, base):
    kit = kit.resolve()
    verify_pdf_replies(kit)
    original = base / "original"
    folder = original / "論文 1"
    folder.mkdir(parents=True)
    (original / ".git").mkdir()
    (original / "output").mkdir()
    (original / "output/論文 1.pdf").write_bytes(b"invalid, skip guide")
    (original / "unrelated").mkdir()
    (original / "unrelated/main.pdf").write_bytes(b"not a reference")
    (original / "plots").mkdir()
    (original / "plots/chart.pdf").write_bytes(plot_pdf())
    (original / "plots/extra.pdf").write_bytes(b"unused")
    (folder / "plots").symlink_to(original / "unrelated", target_is_directory=True)
    (original / "unrelated/chart.pdf").write_bytes(b"not a figure")
    (original / "independent/.git").mkdir(parents=True)
    (original / "independent/skip.tex").write_text(ARTICLE)
    (original / ".hidden.tex").write_text(ARTICLE)
    (folder / "preamble.tex").write_text(
        "\\documentclass{article}\n% \\begin{document}\n\\\\begin{document}\n")
    (original / "link.tex").symlink_to(folder / "main.tex")
    (original / "link").symlink_to(folder, target_is_directory=True)
    (folder / "main.tex").write_text(ARTICLE, encoding="utf-8")
    (folder / "main.yu").write_text("keep")
    (folder / "defs.tex").write_text(DEFS)
    (folder / "slides.tex").write_text(SLIDES)
    before = {p: p.read_bytes() for p in original.rglob("*") if p.is_file()}
    home = base / "test home"
    home.mkdir()
    work = home / "Fuzukue TeX"
    picker = home / "osascript"
    picker.write_text("""#!/bin/sh
case "$1 $2" in
  "- "*) cat >/dev/null; printf '%s\\n' "$CHOICE/論文 1/main.tex" "$CHOICE/論文 1/slides.tex";;
  *dialog*) echo '最初のコピーを開く';;
  *) printf "%s/\\n" "$CHOICE";;
esac
""", encoding="utf-8")
    picker.chmod(0o700)
    env = dict(os.environ, HOME=str(home), CHOICE=str(original),
               PATH=str(home) + os.pathsep + os.environ["PATH"])

    def run(*args, ok=True):
        result = subprocess.run(args, cwd=home, env=env, capture_output=True, timeout=150)
        if (result.returncode == 0) != ok:
            log = (work / "local-only.txt")
            raise AssertionError((result, log.read_text() if log.is_file() else ""))

    launcher = kit / "TeXを移行.command"
    alias = base / "source-alias"
    alias.symlink_to(original, target_is_directory=True)
    runner = ["python3", "-I", kit / "diagnose-v3-migration.py", "--app", kit / "Fuzukue v3.app",
              "--check", "--new", original, "--entry"]
    for path in ["../outside.tex", "independent/skip.tex", "link.tex", "link/main.tex", "論文 1/main.yu"]:
        run(*runner, path, work, ok=False)
        assert not work.exists()
    run(*runner, "論文 1/main.tex", original / "nested", ok=False)
    empty = base / "only preamble"
    empty.mkdir()
    (empty / "classes.tex").write_bytes((folder / "preamble.tex").read_bytes())
    env["CHOICE"] = str(empty)
    run(launcher, "--discover", "--check", ok=False)
    assert not work.exists()
    env["CHOICE"] = str(alias)
    run(launcher, "--check")
    report = (work / "report.json").read_text()
    assert all(word not in report for word in ("original", "main", "PrivateProbe", "absent", "NotAvailable"))
    summary = json.loads(report)
    assert summary["copied"]["files"] == 6, summary
    assert (work / "documents/study/plots/chart.pdf").read_bytes() == plot_pdf()
    assert not (work / "documents/study/論文 1/plots").exists()
    assert not (work / "documents/study/plots/extra.pdf").exists()
    assert (work / "documents/study/output/論文 1.pdf").is_file()
    assert not (work / "documents/study/unrelated/main.pdf").exists()
    first, second = summary["entries"]
    assert first["sha256_prefix"] == hashlib.sha256(ARTICLE.encode()).hexdigest()[:12]
    assert first["unconverted"] == 0 and first["pending"] == 1, first
    assert first["attachment_requests"] == 3 and first["attachment_inputs"] == 1, first
    assert first["attachment_suggestions"] == 1 and "attachment_requests" not in second
    assert not any(key in report for key in ("SecretFolder", "plots/", "defs.tex"))
    assert second["unconverted"] == 1 and second["literal"] >= 2, second
    assert "TextNotKnown" not in report
    private = (work / "local-only.txt").read_text()
    assert ".yu 行 " in private and r"\TextNotKnown" in private, private
    assert "SecretFolder/chart.pdf" in private and "先頭の重複を除いた入力候補  plots/chart.pdf" in private
    assert "取り込み済みの入力と同じパス  論文 1/defs.tex" in private
    assert all(r["saved"] and r["reopened"] and r["pdf"] for r in (first, second))
    saved = work / "documents/study/論文 1/main.yu"
    source = saved.read_text()
    assert "main-figure-1.pdf" in source, source
    assert "日本語" in source and "EnglishOnly" not in source and "cal(N)" in source, source
    assert "bb(N)" in saved.with_name("slides.yu").read_text()
    assert (work / "preview/論文 1/main.pdf").read_bytes().startswith(b"%PDF-")
    run(*runner, "論文 1/main.tex", work, ok=False)
    run(kit / "TeXを一括移行.command", "--check")
    found, = home.glob("Fuzukue TeX [0-9]*")
    discovered = json.loads((found / "report.json").read_text())
    assert discovered["entries"] == summary["entries"], discovered
    assert not (found / "documents/study/論文 1/preamble.yu").exists()
    assert before == {p: p.read_bytes() for p in original.rglob("*") if p.is_file()}
    assert not (original / "nested").exists()
    original.rename(base / "moved")
    saved.write_text(source + "\nEdited\n")
    run(launcher, "--check")
    assert saved.read_text().endswith("\nEdited\n")
    assert (work / "report.json").read_text() == report

    grouped = base / "grouped"
    talk = grouped / "slide/lecture"
    talk.mkdir(parents=True)
    (talk / "ja.tex").write_text(r"""\documentclass{beamer}
\input{values.inc}
\begin{document}
\begin{frame}{Test}
$\myset$
\end{frame}
\end{document}
""")
    (talk / "values.inc").write_text(r"\newcommand{\myset}{\mathcal{N}}")
    published = grouped / "output/slide/lecture"
    published.mkdir(parents=True)
    (published / "lecture-ja.pdf").write_bytes(b"stale reference")
    (published / "lecture-en.pdf").write_bytes(b"other edition")
    (published / "ja.pdf").symlink_to(published / "lecture-en.pdf")
    cache = talk / ".temp"
    cache.mkdir()
    (cache / "ja.pdf").write_bytes(b"compiled edition")
    (cache / "other.pdf").write_bytes(b"unrelated")
    (cache / "ja.tex").write_text(ARTICLE)
    copy = base / "grouped-copy"
    run(*runner[:runner.index("--new")], "--new", grouped, "--discover", copy)
    row, = json.loads((copy / "report.json").read_text())["entries"]
    assert row["pdf"] and row["reference"] == "unreadable", row
    assert row["unconverted"] == row["missing_inputs"] == 0, row
    study = copy / "documents/study"
    assert "cal(N)" in (study / "slide/lecture/ja.yu").read_text()
    assert [p.name for p in (study / "output/slide/lecture").iterdir()] == ["lecture-ja.pdf"]
    cached, = (study / "slide/lecture/.temp").iterdir()
    assert cached.name == "ja.pdf" and cached.read_bytes() == b"compiled edition"
    assert not (talk / "ja.yu").exists()
    cache.rename(grouped / ".other")
    cache.symlink_to(grouped / ".other", target_is_directory=True)
    isolated = base / "linked compiler output"
    run(*runner[:runner.index("--new")], "--new", grouped, "--discover", isolated)
    assert not (isolated / "documents/study/slide/lecture/.temp").exists()

    # The author's private PDF figures can all be absent on another machine.
    # Exercise the /tex save path, which derives the media mode from the map.
    remote = base / "without figures"
    remote.mkdir()
    source = remote / "notes.tex"
    source.write_bytes(br"""\documentclass{article}
\begin{document}
An editable paragraph. See \cite{example}.
\includegraphics{figures/private.pdf}
\bibliography{refs}
\end{document}
""")
    refs = remote / "refs.bib"
    refs.write_bytes(b"@book{example, title={An Example}, author={Kelly, J.}, year={2017}}\n")
    isolated = base / "without-figures-copy"
    run(*runner[:runner.index("--new")], "--new", remote, "--discover", isolated)
    row, = json.loads((isolated / "report.json").read_text())["entries"]
    assert row["saved"] and row["reopened"] and row["pdf"] and row["pending"] == 1, row
    side = isolated / "documents/study/notes.yu.map.json"
    project = json.loads(side.read_bytes())["project"]
    assert project["media_outputs"] == [] and "media" not in project
    assert "figures/private.pdf" in project["awaiting_inputs"]
    assert set(remote.iterdir()) == {source, refs}

    # Start a new isolated copy from a folder that has already been
    # migrated. Copying notes.yu.bib as input would block /tex on save.
    once = side.parent
    generated = once / "notes.yu.bib"
    old = generated.read_bytes()
    assert old and project["bibliography"]
    (once / "other.yu.bib").write_bytes(b"Independent source")
    (once / "Fuzukue-backups").mkdir()
    (once / "Fuzukue-backups/old.tex").write_bytes(source.read_bytes())
    before = {p: p.read_bytes() for p in once.rglob("*") if p.is_file()}
    twice = base / "second-copy"
    run(*runner[:runner.index("--new")], "--new", once, "--discover", twice)
    row, = json.loads((twice / "report.json").read_text())["entries"]
    assert row["saved"] and row["reopened"] and row["pdf"], row
    inputs = twice / "documents/study"
    assert (inputs / "notes.yu.bib").read_bytes() == old
    assert (inputs / "other.yu.bib").read_bytes() == b"Independent source"
    assert before == {p: p.read_bytes() for p in once.rglob("*") if p.is_file()}
    # Retain a modified file even if its name looks like old output.
    generated.write_bytes(b"Bibliography edited locally")
    conflict = base / "edited"
    run(*runner[:runner.index("--new")], "--new", once, "--discover", conflict, ok=False)
    assert (conflict / "documents/study/notes.yu.bib").read_bytes() == generated.read_bytes()
    assert not (conflict / "documents/study/notes.yu").exists()
    assert "notes.yu.bib" in (conflict / "local-only.txt").read_text()
    assert "notes.yu.bib" not in (conflict / "report.json").read_text()
    print("Launcher, partial slides, absent figures, repeat migration, PDF and resume passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kit", required=True, type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        verify(args.kit, Path(folder))
