"""Differential tests for method CLI operations with synthetic cards and code."""

from base64 import b64decode
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import yaml

from test_method_harness import SCRIPTS, fixture, w

NATIVE = os.environ.get("FUZUKUE_SECRETAIRE")
PYTHON = [sys.executable, "-B", str(SCRIPTS / "method.py")]


@unittest.skipUnless(NATIVE, "set FUZUKUE_SECRETAIRE to the Rust binary")
class NativeMethodHarnessTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.copies = [fixture(Path(tmp.name) / entry) for entry in ("python", "rust")]
        self.maxDiff = 2000

    def run_pair(self, *args, status=0, stderr=None, path=""):
        results = []
        for (root, _), cli in zip(self.copies, [PYTHON, [NATIVE, "research-harness", "method"]]):
            result = subprocess.run(
                [*cli, "--root", str(root), *args], cwd=root, env={**os.environ, "PATH": path},
                capture_output=True, encoding="utf-8", timeout=30,
            )
            output = tuple(text.replace(str(root.parent), "<FIXTURE>") for text in (result.stdout, result.stderr))
            self.assertEqual(result.returncode, status, (args, cli, output))
            results.append(output)
        self.assertEqual(results[0][0], results[1][0])
        if stderr:
            for result, hint in zip(results, stderr):
                self.assertIn(hint, result[1])
        else:
            self.assertEqual(results[0][1], results[1][1])

    def metadata(self, file):
        states = []
        for root, _ in self.copies:
            _, frontmatter, body = (root / file).read_text(encoding="utf-8").split("---\n", 2)
            states.append((yaml.safe_load(frontmatter), body))
        self.assertEqual(*states)
        return states[0][0]

    def test_check_and_status(self):
        self.run_pair("check", "--route", "strict", status=1)
        self.run_pair("check", "--route", "free")
        self.run_pair("check", "--route", "free", "--info")
        self.run_pair("check", "--route", "missing", status=1)
        self.run_pair("status", "--route", "free")
        self.run_pair("status", "--route", "strict")

    def test_anchor_and_set_status(self):
        self.run_pair("anchor", "st-toy", "--to", "c-one", "c-two")
        state = self.metadata("pool/x/st-toy.md")
        self.assertEqual(set(state["anchors"]), {"c-one", "c-two"})
        self.assertRegex(state["code"]["fp"], r"^[0-9a-f]{8}$")
        self.run_pair("anchor", "st-toy", "--to", "missing", status=1)
        self.assertEqual(self.metadata("pool/x/st-toy.md"), state)
        self.run_pair("anchor", "c-two", "--all")
        self.assertEqual(self.metadata("pool/x/c-two.md")["anchors"], {})
        self.run_pair("set-status", "st-toy", "invalid", status=1)
        self.run_pair("set-status", "st-toy", "reproduced", status=1)
        self.run_pair("set-status", "st-toy", "traced")
        self.assertEqual(self.metadata("pool/x/st-toy.md")["status"], "traced")
        self.run_pair("check", "--info")

    def test_anchor_refreshes_passage_math_book_and_walkthrough(self):
        for root, _ in self.copies:
            w(root / "harness.toml", """
[writing_harnesses]
notes = "writing"
[book_harnesses.book]
root = "book"
[reader]
claim_readings = "claims.yaml"
require_realizations = true
""")
            w(root / "writing/cards/prop/prop-toy.md", "---\nid: prop-toy\nkind: proposition\n---\n## Statement\nAn example.\n")
            w(root / "book/deck.toml", 'kind = "book"\n')
            w(root / "book/cards/prop-book/card.md", "---\nid: prop-book\nkind: proposition\n---\n## Statement\nA fictional book fact.\n")
            w(root / "claims.yaml", """
toy:
- id: reflected
  kind: math
  title: Reflexive
  statement: Each value equals itself.
  reason: Equality is reflexive.
  formula: 'x:* :: @x = @x'
- id: assigned
  kind: code
  title: Assignment
  statement: The result equals itself.
  reason: Read the assignment.
  formula: 'x:* :: @x = @x'
  basis: [code-link]
""")
            w(root / "route/ok/map/map-toy.md", """---
id: map-toy
kind: map
title: Example map
anchors: {st-toy: "ffffffff"}
passages:
- id: toy
  at: {section: "1", heading: true}
  summary: The passage.
  links:
  - key: code-link
    role: code
    card: st-toy
    line: 2
    text: See the line.
    walkthrough:
      claim: assigned
      bridge: Apply the reflexive law.
      math: [reflected]
      realization: [{math: Equality, code: Assignment, kind: equality, holds: Always}]
  - {key: fact-link, role: math, card: 'notes:prop-toy', fingerprint: "ffffffff", text: See the proof.}
  - {key: book-link, role: book, card: 'book:prop-book', text: See the book.}
  reading: [{ref: code-link}, {ref: fact-link}, {ref: book-link}]
---
## 対応
The mapping.
""")
        self.run_pair("anchor", "map-toy", "--all")
        links = self.metadata("route/ok/map/map-toy.md")["passages"][0]["links"]
        self.assertRegex(links[0]["walkthrough"]["fingerprint"], r"^[0-9a-f]{8}$")
        self.assertNotEqual(links[1]["fingerprint"], "ffffffff")
        self.assertTrue(links[2]["version"].startswith("sha256:"))
        self.run_pair("check", "--info")

    def run_card(self, command, timeout=5):
        for root, code in self.copies:
            driver = code / "fixture-run"
            w(driver, '#!/bin/sh\ncase "$1" in\n  fail) echo bad >&2; exit 7;;\n'
                      '  wait) printf "started\\n"; while :; do :; done;;\n'
                      '  *) printf "synthetic result\\r\\n"; echo diagnostic >&2;;\nesac\n')
            driver.chmod(0o755)
            w(root / "pool/x/run-toy.md", f"""---
id: run-toy
kind: run
title: Test run
src: s1
command: {command}
timeout: {timeout}
files: [toy.py, missing.txt]
---
## 内容
A fictional experiment.
""")
    def records(self):
        results = []
        for root, _ in self.copies:
            record = json.loads((root / "runs/run-toy.json").read_text(encoding="utf-8"))
            self.assertRegex(record.pop("date"), r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d[+-]\d\d:\d\d$")
            record.pop("python", None)
            results.append(record)
        self.assertEqual(*results)
        return results[0]

    def test_run_records_results_and_failures(self):
        self.run_card('["./fixture-run", "ok"]')
        self.run_pair("run", "run-toy")
        self.assertEqual(self.records()["stdout"], "synthetic result\n")
        # A declared input missing from disk makes a successful result stale.
        self.run_pair("set-status", "st-toy", "reproduced", status=1)
        for _, code in self.copies:
            w(code / "missing.txt", "Synthetic input.\n")
        self.run_pair("run", "run-toy")
        self.records()
        self.run_pair("set-status", "st-toy", "reproduced")
        self.run_pair("fingerprints")
        self.run_card("'./fixture-run fail'")
        self.run_pair("run", "run-toy", status=1)
        self.assertEqual(self.records()["exit"], 7)

    def test_run_timeout_writes_partial_output(self):
        self.run_card("'./fixture-run wait'", timeout=1.0)
        self.run_pair("run", "run-toy", status=1)
        record = self.records()
        self.assertEqual((record["exit"], record["stdout"], record["stderr"]), (-9, "started\n", "timeout"))


    def preview_fixture(self):
        for root, _ in self.copies:
            w(root / "route/free/route.yaml", r"""
title: A synthetic route with $x^2$
order: free
show: gist
sections:
- title: "Starting point"
  items: [c-one, {card: st-toy, show: full}, fig-toy, run-toy]
""")
            w(root / "pool/x/c-one.md", r"""---
id: c-one
kind: claim
title: "One & two"
gist: "A **marked** fact for [[st-toy]]"
status: stated
---
## 内容
- Read [[st-toy]].
- Use $x+1$.
""")
            w(root / "src/s1.md", "---\nid: s1\nkind: source\ntitle: Toy paper\nfile: docs/toy.pdf\ncode_root: ../codes\nsha256: abc\n---\n## 書誌\nA fictional source.\n")
            w(root / "docs/toy.pdf", "A placeholder for a source PDF.\n")
            png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jJqkAAAAASUVORK5CYII="
            (root / "docs/figure.png").write_bytes(b64decode(png))
            w(root / "pool/x/fig-toy.md", """---
id: fig-toy
kind: figure
title: Example figure
alt: 'A & B'
page: 4
image: docs/figure.png
sources: [{src: s1, loc: 'p. 3', pdf_page: 3}]
---
## 何を示すか
A line.
""")

    def compare_preview(self, name):
        pages = []
        caches = []
        for root, _ in self.copies:
            text = (root / name).read_text(encoding="utf-8")
            pages.append(text.replace(str(root.parent), "<FIXTURE>"))
            caches.append(json.loads((root / ".cache/math.json").read_text(encoding="utf-8")))
        self.assertEqual(*pages)
        self.assertEqual(*caches)
        return pages[0]

    @unittest.skipUnless(os.name == "posix", "the Pandoc fixture uses a POSIX shell script")
    def test_html_preserves_math_and_links_when_pandoc_fails(self):
        self.preview_fixture()
        self.run_pair("html", "--route", "missing", status=1)
        with tempfile.TemporaryDirectory() as path:
            # Both harnesses find this executable before any system Pandoc.
            pandoc = Path(path) / "pandoc"
            w(pandoc, "#!/bin/sh\nexit 1\n")
            pandoc.chmod(0o755)
            self.run_pair("html", "--route", "free", "--name", "example", path=path)
        page = self.compare_preview("out/example.html")
        self.assertIn("$x+1$", page)
        self.assertIn('id="c-st-toy-L2"', page)
        self.assertIn('alt="A &amp; B"', page)
        self.assertIn("#page=3", page)
        # The second run reads the cache and does not need to resolve pandoc.
        self.run_pair("html", "--route", "free", "--out", "custom.html")
        self.compare_preview("custom.html")

    @unittest.skipUnless(shutil.which("pandoc"), "pandoc is required for MathML parity")
    def test_html_with_pandoc(self):
        self.preview_fixture()
        self.run_pair("html", "--route", "free", path=os.environ["PATH"])
        self.assertIn("<math", self.compare_preview("out/free.html"))


if __name__ == "__main__":
    unittest.main()
