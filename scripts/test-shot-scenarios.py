"""Exercise the Dev screenshot catalog without a display, Cargo, or a server."""

import contextlib
import io
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch


harness = runpy.run_path(str(Path(__file__).with_name("shot-scenario.py")))
parse = harness["parse"]
run = harness["run"]


class Scenarios(unittest.TestCase):
    def test_catalog(self):
        paths = sorted((harness["ROOT"] / "tests/shots").glob("*.json"))
        self.assertTrue(paths)
        suites = set()
        for path in paths:
            with self.subTest(path=path.name):
                data = json.loads(path.read_text(encoding="utf-8"))
                self.assertTrue(data["comment"])
                suites.update(suite for suite, _ in parse(data))
        self.assertEqual(suites, set(harness["SUITES"]))

    def test_frame_selection(self):
        frame = dict(action="screenshot", suite="tree", name="tree", source="file-browser-tree-narrow")
        self.assertEqual(parse({"steps": [{"action": "wait", "ms": 0}, frame]}),
                         {("tree", None): [("file-browser-tree-narrow", "tree")]})
        for steps in [[], [frame, frame], [{"action": "connect"}], [dict(frame, name="../tree")],
                      [dict(frame, source="/tmp/other")], [dict(frame, suite="--help")],
                      [dict(frame, locale="invalid")], [dict(frame, command="echo")]]:
            with self.subTest(steps=steps), self.assertRaises(ValueError):
                parse({"steps": steps})

    def test_batch_shares_runs_and_ignores_old_captures(self):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            scenarios = root / "tests/shots"
            scenarios.mkdir(parents=True)
            output = root / "out"
            for name, locale in [("first", "en"), ("second", "en"), ("third", "ja")]:
                frame = dict(action="screenshot", suite="tree", locale=locale,
                             name=name, source="file-browser-tree-wide")
                (scenarios / (name + ".json")).write_text(json.dumps({"steps": [frame]}))

            calls = []

            def capture(suite, locale, dest):
                calls.append((suite, locale))
                dest.mkdir()
                (dest / "file-browser-tree-wide.png").write_bytes(locale.encode())

            with patch.dict(run.__globals__, ROOT=root, capture=capture), \
                    patch("subprocess.check_output", return_value="PNG 1280 960 81"), \
                    contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                run("", "--all", output)
                self.assertEqual(calls, [("tree", "en"), ("tree", "ja")])
                self.assertEqual((output / "second/second.png").read_bytes(), b"en")
                self.assertEqual((output / "third/third.png").read_bytes(), b"ja")
                with patch.dict(run.__globals__, capture=lambda *_: None):
                    with self.assertRaisesRegex(ValueError, "did not capture"):
                        run("", "--all", output)
                # A blank frame must fail even if another locale has already
                # completed. Keep valid results available for inspection.
                fresh = root / "partial"
                with patch("subprocess.check_output", side_effect=["PNG 1280 960 81", "PNG 1280 960 1"]):
                    with self.assertRaisesRegex(ValueError, "invalid capture"):
                        run("", "--all", fresh)
                self.assertEqual((fresh / "first/first.png").read_bytes(), b"en")
                self.assertFalse((fresh / "third/third.png").exists())
                with self.assertRaisesRegex(ValueError, "outside the project"):
                    run(root, "--all", output)


if __name__ == "__main__":
    unittest.main()
