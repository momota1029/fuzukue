"""Check audit accounting with synthetic source and layout records."""
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest


audit = runpy.run_path(str(Path(__file__).with_name("audit-editable-math.py")))
measure = audit["measure"]
root = Path("sample/main.tex")
text = "題\n$\\setname$\n"
split = len("題\n".encode())
end = len(text.encode()) - 1
files = {root: text.encode()}
unit = dict(paper="sample", location=f"{root}:2:1", source_byte_start=str(split),
            source_byte_end=str(end), kind="inline", measured_route="direct",
            status="raw", cause="macro expansion", first_blocker=r"\setname")
layout = dict(split=False, source=text, caret=0, segments=[[0, end + 1, 0, None]],
              parts=[[split, end, "math", r"\mathcal F"]])


class Audit(unittest.TestCase):
    def test_layout_stages_and_enclosing_text_keep_the_same_denominator(self):
        for part, expected in [
            (layout["parts"][0], ("typeset", "painted")),
            ([split, end, "failed", ""], ("raw", "renderer")),
            ([split, end, "text", ""], ("raw", "projection")),
            ([0, end + 1, "text", ""], ("raw", "enclosing text")),
        ]:
            rows = measure(dict(layout, parts=[part]), files, root, None, [unit])
            self.assertEqual(len(rows), 1)
            self.assertEqual((rows[0][6], rows[0][8]), expected)

    def test_direct_measurement_preserves_split_baseline_label(self):
        rows = measure(layout, files, root, None, [dict(unit, measured_route="split copy")])
        self.assertEqual((rows[0][1], rows[0][-1]), ("split copy", "direct"))

    def test_rejects_unreliable_measurements(self):
        for change in [
            dict(caret=split + 1),
            dict(segments=layout["segments"] * 2),
            dict(source=text.replace("題", "字")),
            dict(parts=[[split, end, "math", r"\setname"]]),
            dict(parts=layout["parts"] + [[0, 1, "failed", ""]]),
            dict(parts=[[split, end, "generated", ""]]),
        ]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                measure(dict(layout, **change), files, root, None, [unit])

    def test_split_copy_maps_back_to_original_utf8_offsets(self):
        with TemporaryDirectory() as tmp:
            folder = Path(tmp)
            audit["stage"](folder, files, root, split)
            self.assertEqual((folder / "audit.tex").read_bytes(), files[root])
            self.assertEqual((folder / "audit-tail.tex").read_bytes(), files[root][split:])
        record = dict(layout, split=True,
                      segments=[[0, split, 0, None], [split, end + 1, 0, "audit-tail.tex"]])
        rows = measure(record, files, root, split, [dict(unit, measured_route="split copy")])
        self.assertEqual(rows[0][1:4], ("split copy", split, end))


if __name__ == "__main__":
    unittest.main()
