"""Compare the shipped writing commands with the legacy CLI on synthetic books."""

import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
import tomllib

import yaml

ROOT = Path(__file__).resolve().parents[1]
SKILLS = Path(os.environ.get("FUZUKUE_RESEARCH_SKILLS", ROOT / "skills"))
NATIVE = os.environ.get("FUZUKUE_SERVER_BIN")
PYTHON = [sys.executable, "-B", str(SKILLS / "writing-harness/scripts/cards.py")]
FIXTURE = ROOT / "tests/fixtures/writing-harness"


@unittest.skipUnless(NATIVE, "set FUZUKUE_SERVER_BIN to the Rust binary")
class NativeWritingHarnessTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.copies = [self.root / "python", self.root / "rust"]
        for copy in self.copies:
            shutil.copytree(FIXTURE, copy)

    def write(self, path, content):
        for copy in self.copies:
            dest = copy / path
            dest.parent.mkdir(parents=True, exist_ok=True)
            dest.write_text(content, encoding="utf-8")

    def compare(self, *args, expected_status=0, stderr=None, env=None):
        pairs = []
        for root, cli in zip(self.copies, [PYTHON, [NATIVE, "research-harness", "writing"]]):
            process = subprocess.run(
                [*cli, "--root", str(root), *args], cwd=root, capture_output=True,
                encoding="utf-8", timeout=30, env=env,
            )
            normalized = tuple(text.replace(str(root), "<ROOT>") for text in (process.stdout, process.stderr))
            self.assertEqual(process.returncode, expected_status, (cli, args, normalized))
            pairs.append(normalized)
        expected, actual = (pair[0] for pair in pairs)
        if args[0] == "check":
            expected = expected.replace("run cards.py build", "run fuzukue-server research-harness writing build")
            # Last-build times differ when the two executions cross a second.
            timestamp = r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d"
            expected, actual = (re.sub(timestamp, "<TIME>", output) for output in (expected, actual))
        self.assertEqual(expected, actual)
        if stderr is None:
            self.assertEqual(pairs[0][1], pairs[1][1])
        else:
            for pair, diagnostic in zip(pairs, stderr):
                self.assertIn(diagnostic, pair[1])

    def test_check_fresh_and_stale(self):
        self.compare("check")
        self.write("paper/.build-stamps/fresh.json", '{"output":"tex:cards.tex","source":"123456","time":"2026-03-01T08:00:00"}')
        self.write("paper/.build-stamps/failed.json", '{"output":"pdf:cards.tex","source":"123456","time":"2026-03-01T08:00:00","ok":false}')
        self.compare("check", "--json")

    def test_check_card_errors_and_evidence(self):
        self.write("harness.toml", '''
workspace = "."
[evidence.toy]
fingerprints = "fingerprints.json"
[external_harnesses]
other = "external"
''')
        self.write("external/cards/prop/a.md", "Referenced card.\n")
        self.write("fingerprints.json", '{"pass":"89abcdef","changed":"01234567"}')
        self.write("cards/prop/c-dupe.md", "---\nid: cycle-a\nkind: lemma\nstatus: drafted\n---\n")
        self.write("cards/prop/cycle-a.md", "---\nid: cycle-a\nkind: theorem\n---\n")
        self.write("cards/prop/cycle-b.md", r"""---
id: cycle-b
kind: lemma
status: lean
lean: ""
requires: [cycle-c, other:a, other:b, missing]
evidence: [toy:pass, toy:changed, toy:missing, wrong, unknown:id]
evidence_anchors: {toy:changed: 12345678}
---
## Statement
Use \Cref{sec:start,not-there} and see Theorem 2.3.
""")
        self.write("cards/prop/cycle-c.md", r'''---
id: cycle-c
kind: proposition
status: stated
requires: [cycle-b]
---
## Statement
Use one has in the statement.
\[
\text{there are too many words}\label{eq:x}\label{eq:y}
\]
''')
        self.write("cards/expl/broken.md", "No front matter.\n")
        self.write("cards/expl/intro.md", """---
id: intro
kind: explanation
role: introduction
explains: [cycle-a, nope]
evidence: [toy:pass]
evidence_anchors: []
---
Use these facts.
""")
        self.write("structure.yaml", """sections:
- title: Section 4
  label: sec:start
  items: [{proof_of: cycle-c}, {card: cycle-b, proof: appendix}]
- title: More
  items: [{card: cycle-c, proof: later}, cycle-b, nope]
appendix: [cycle-a]
external: [other:a]
""")
        self.write("style.toml", r"""[[phrase]]
avoid = '\bone has\b'
use = 'it holds that'
section = 'Statement'
""")
        self.compare("check", "--json", expected_status=1)


    def compare_files(self, *names):
        for name in names:
            outputs = [(root / name).read_text(encoding="utf-8").replace(str(root), "<ROOT>") for root in self.copies]
            self.assertEqual(outputs[0], outputs[1], name)

    def compare_stamps(self):
        def read_stamps(root):
            records = {}
            for path in (root / "paper/.build-stamps").glob("*.json"):
                record = json.loads(path.read_text(encoding="utf-8"))
                self.assertRegex(record.pop("time"), r"^\d\d\d\d-\d\d-\d\dT\d\d:\d\d:\d\d$")
                if root == self.copies[1] and not record["output"].startswith("pdf:"):
                    key = record["output"]
                    if "sections" in record:
                        self.assertIn(key, ("tex:first.tex", "tex:excerpt.tex"))
                        self.assertEqual(record.pop("sections"), 1)
                    config = tomllib.loads((root / "harness.toml").read_text(encoding="utf-8"))
                    if key.startswith("tex:"):
                        relative = Path(config.get("paper_dir", "paper")) / key.removeprefix("tex:")
                    else:
                        relative = Path(config.get("html_out", "html")) / {"html": "index.html", "read": "read.html"}[key]
                    artifact = (root / relative).read_bytes()
                    self.assertEqual(record.pop("digest"), hashlib.sha256(artifact).hexdigest())
                records[path.name] = record
            return records

        stamps = [read_stamps(root) for root in self.copies]
        self.assertTrue(stamps[0])
        self.assertEqual(*stamps)

    def test_render_read_and_html(self):
        self.write("harness.toml", r"""
language = "ja"
abstract_card = "x-why-settled"
ref_command = "Cref"
bibliography = "notes.bib"
reader_font_px = 23
reader_width_em = 41
html_out = "site/paper"
mathjax = "local-mathjax.js"
[mathjax_macros]
Toy = '\mathrm{Toy}'
[html_index]
title = "Other viewers"
links = [{href = "../", text = "Home"}]
""")
        self.write("notes.bib", "% Example bibliography.\n")
        self.write("macros.tex", r"\newcommand{\Toy}{\mathrm{Toy}}" + "\n")
        self.write("site/sibling/index.html", "Another fictional viewer.")
        self.write("structure.yaml", r"""
title: "A synthetic mathematical book"
sections:
- title: "Start"
  label: "sec:start"
  items:
  - x-why-settled
  - def-settled
  - section-placeholder
  - subsection: 'Tools used in \Cref{lem:tail,eq:user}'
    label: "sec:tool"
  - lem-tail
  - {card: thm-sum-settled, proof: later}
- title: 'Proof of \Cref{thm:sum-settled}'
  label: "sec:proofs"
  items: [{proof_of: thm-sum-settled}]
- title: 'Notes on \eqref{eq:user}'
  numbered: false
  items: [x-notes]
appendix: [x-appendix]
""")
        self.write("cards/prop/lem-tail.md", r"""---
id: lem-tail
kind: lemma
label: lem:tail
status: gap-free
title: Tail [with brackets]
requires: [def-settled]
---
## Statement
This bound follows from def-settled.
\[x+1=2\label{eq:user}\]
## Proof
(1) Use the bound.
(2) Invoke (1) together with \(x=(2)\).
""")
        self.write("cards/expl/x-notes.md", r"""---
id: x-notes
kind: explanation
role: remark
---
\paragraph{Notes} See \eqref{eq:user}, \cref{sec:tool} and \Cref{lem:tail,sec:proofs}.
\begin{enumerate}
\item[(a)] \emph{First} \cite[page 1]{fiction}.
\item \textbf{Second} uses lem-tail proof (1).
\end{enumerate}
""")
        self.write("cards/expl/x-appendix.md", "---\nid: x-appendix\nkind: explanation\nrole: remark\n---\nAppendix prose.\n")
        env = {**os.environ, "PATH": ""}
        self.compare("render", "--sections", "1", "--out", "first.tex", env=env)
        self.compare("render", env=env)
        self.compare("render", "--out", "main.tex", expected_status=1, env=env)
        self.compare("read", env=env)
        self.compare("html", env=env)
        self.compare_files("paper/first.tex", "paper/cards.tex", "site/paper/read.html", "site/paper/index.html", "site/index.html")
        self.compare_stamps()

    def test_build_writes_targets_and_stamps(self):
        self.write("harness.toml", '''
[build]
tex = ["cards.tex", {out = "excerpt.tex", sections = 1}]
pdf_command = './mock-latex "{tex}" "{harness}"'
''')
        self.write("mock-latex", '#!/bin/sh\ncase "$1" in *excerpt.tex) echo bad-tex >&2; exit 2;; esac\n'
                             'printf "Synthetic PDF\\n" > "${1%.tex}.pdf"\necho PDF-ready\n')
        for root in self.copies:
            (root / "mock-latex").chmod(0o755)
        self.compare("build", "--no-pdf")
        for root in self.copies:
            self.assertFalse((root / "paper/cards.pdf").exists())
        self.compare("build", expected_status=1)
        self.compare_files("paper/cards.tex", "paper/excerpt.tex", "paper/cards.pdf", "html/index.html", "html/read.html")
        self.compare_stamps()
        self.compare("check", "--json")

    def test_build_stops_on_card_error_or_missing_pdf_builder(self):
        self.write("cards/prop/broken.md", "Missing front matter.\n")
        self.compare("build", expected_status=1)
        for root in self.copies:
            self.assertFalse((root / "paper").exists())
            (root / "cards/prop/broken.md").unlink()
        # TeX may also be discovered outside PATH. Pick an explicitly absent builder.
        self.write("harness.toml", '[build]\npdf_command = ["./absent/latexmk", "{tex}"]\n')
        hint = "Install MacTeX" if sys.platform == "darwin" else "Install TeX Live"
        self.compare("build", expected_status=1, stderr=(hint, hint),
                     env={**os.environ, "PATH": ""})

    def test_anchor_is_atomic_on_missing_evidence_and_keeps_body(self):
        card = "cards/expl/x-why-settled.md"
        body = "\nA fictional explanation with   meaningful spaces.\n"
        text = ("---\nid: x-why-settled\nkind: explanation\nrole: intro\n"
                "explains: [lem-tail, thm-sum-settled]\nevidence: [toy:r]\n"
                "extra: {prose: 'a: b', lines: [1, 2]}\n---\n" + body)
        self.write(card, text)
        self.write("harness.toml", '[evidence.toy]\nfingerprints = "fingerprints.json"\n')
        self.write("fingerprints.json", "{}")
        self.compare("anchor", "x-why-settled", expected_status=1)
        self.assertTrue(all((root / card).read_text() == text for root in self.copies))
        self.write("fingerprints.json", '{"r":"abcdef12"}')
        self.compare("anchor", "x-why-settled")
        parsed = []
        for root in self.copies:
            _, metadata, actual_body = (root / card).read_text().split("---\n", 2)
            self.assertEqual(actual_body, body)
            parsed.append(yaml.safe_load(metadata))
        self.assertEqual(*parsed)
        self.compare("check", "--json")
        self.compare("anchor", "lem-tail", expected_status=1)

    def test_evidence_reads_native_method_fingerprints(self):
        self.write("harness.toml", 'workspace = "."\n[evidence.method]\nmethod_root = "method"\n')
        self.write("method/harness.toml", 'language = "ja"\n')
        self.write("method/pool/claim/c-one.md", "---\nid: c-one\nkind: claim\ntitle: Test\n---\n## 内容\nA fictional result.\n")
        self.write("cards/expl/x-why-settled.md", "---\nid: x-why-settled\nkind: explanation\nrole: intro\nevidence: [method:c-one]\n---\nA fictional explanation.\n")
        self.compare("check", "--json", env={**os.environ, "PATH": ""})
        self.compare("anchor", "x-why-settled", env={**os.environ, "PATH": ""})
        self.compare("check", "--json", env={**os.environ, "PATH": ""})

    def test_yaml_scalar_rules_and_anchor_layout(self):
        card = "cards/expl/x-why-settled.md"
        text = """---
{id: x-why-settled, kind: explanation, role: intro, title: "yes", reviewed: yes,
 date: 2026-08-05, 'anchors': {lem-tail: "00000000"}, explains: [lem-tail]}
---
A fictional explanation.
"""
        self.write(card, text)
        self.write("structure.yaml", """
sections:
- title: Results
  numbered: off
  label: sec:results
  items: [lem-tail]
""")
        self.compare("check", "--json")
        self.compare("anchor", "x-why-settled")
        observed = [(copy / card).read_text(encoding="utf-8") for copy in self.copies]
        self.assertEqual(*(yaml.safe_load(text.split("---\n", 2)[1]) for text in observed))
        self.assertIn('title: "yes", reviewed: yes,\n date: 2026-08-05', observed[1])
        self.compare("render")
        self.compare_files("paper/cards.tex")

    def test_load_and_exemplar(self):
        self.write("cards/prop/lem-indicator.md", r"""---
id: lem-indicator
kind: lemma
status: gap-free
---
## Statement
One has a bound; one has a bound.
## Proof
Let $z\coloneqq 0$. Now choose a set. Then apply Fatou's lemma to $z$.
\[
x\coloneqq 3
\]
Then use the convergence theorem.
\begin{align}
y &= 1
\end{align}
## Notes
One has a bound in the notes but this is excluded.
""")
        self.write("style.toml", r"""[[phrase]]
avoid = '(?i)(?<![a-z])one has\b'
use = 'it holds that'
""")
        self.write("model.tex", r"""One has $a$.
Since $1=1$, apply \Cref{sec:foo}.
\begin{align}
x &= \text{one has}
\end{align}
% Then we have an excluded comment.
""")
        self.compare("load")
        self.compare("load", "--json")
        self.compare("exemplar", expected_status=1)
        self.compare("exemplar", "model.tex", "-n", "2", "--min", "2")
        self.write("harness.toml", 'exemplar = ["model.tex"]\n')
        self.compare("exemplar")


if __name__ == "__main__":
    unittest.main()
