#!/usr/bin/env python3
"""Exercise the bundled Finder launcher with local TeX sources and a test picker."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

ARTICLE = r"""\documentclass{ltjsarticle}
\input{defs}
\title{PrivateProbe}
\begin{document}
\maketitle
\T{EnglishOnly}{日本語}
$\N \subset \R, \bs{x} \in \R^n$
\includegraphics{absent.png}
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
"""


def verify(kit, base):
    kit = kit.resolve()
    original = base / "original"
    folder = original / "論文 1"
    folder.mkdir(parents=True)
    (original / ".git").mkdir()
    (original / "output").mkdir()
    (original / "output/論文 1.pdf").write_bytes(b"invalid, skip guide")
    (original / "unrelated").mkdir()
    (original / "unrelated/main.pdf").write_bytes(b"not a reference")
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
    assert summary["copied"]["files"] == 5, summary
    assert (work / "documents/study/output/論文 1.pdf").is_file()
    assert not (work / "documents/study/unrelated/main.pdf").exists()
    first, second = summary["entries"]
    assert first["sha256_prefix"] == hashlib.sha256(ARTICLE.encode()).hexdigest()[:12]
    assert first["unconverted"] == 0 and first["pending"] == 1, first
    assert second["unconverted"] == 1 and second["literal"] >= 2, second
    assert "TextNotKnown" not in report
    private = (work / "local-only.txt").read_text()
    assert ".yu 行 " in private and r"\TextNotKnown" in private, private
    assert all(r["saved"] and r["reopened"] and r["pdf"] for r in (first, second))
    saved = work / "documents/study/論文 1/main.yu"
    source = saved.read_text()
    assert "日本語" in source and "EnglishOnly" not in source and "cal(N)" in source, source
    assert "bb(N)" in saved.with_name("slides.yu").read_text()
    assert (work / "preview/論文 1/main.pdf").read_bytes().startswith(b"%PDF-")
    run(*runner, "論文 1/main.tex", work, ok=False)
    run(launcher, "--discover", "--check")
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
    print("Launcher, article, partial slides, isolated definitions, report, PDF and resume passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kit", required=True, type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as folder:
        verify(args.kit, Path(folder))
