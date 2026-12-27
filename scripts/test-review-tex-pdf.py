"""Offline PDF review checks. Run with python3 -B scripts/test-review-tex-pdf.py."""
import base64
import json
from pathlib import Path
import re
import runpy
import tempfile
import unittest
from unittest.mock import patch

import pymupdf


script = runpy.run_path(str(Path(__file__).with_name("review-tex-pdf.py")))
review, selection = script["review"], script["selection"]


class ReviewTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.left = self.root / "private author & name.pdf"
        self.right = self.root / "copy.pdf"
        self.result = self.root / "review.html"
        with pymupdf.open() as document:
            document.set_metadata({"title": "</script><script>secretTitle()"})
            page = document.new_page(width=80, height=160)
            page.draw_rect((0, 0, 80, 160), fill=(1, 0, 0))
            page = document.new_page(width=80, height=160)
            page.set_rotation(90)
            page.add_rect_annot((1, 1, 79, 159)).update(fill_color=(0, 1, 0))
            document.save(self.left)
        with pymupdf.open() as document:
            page = document.new_page(width=220, height=220)
            page.set_cropbox(pymupdf.Rect(20, 20, 120, 120))
            page.draw_rect((0, 0, 100, 100), fill=(0, 0, 1))
            document.new_page(width=3500, height=100)
            document.save(self.right)

    def read(self):
        data = self.result.read_text(encoding="utf-8")
        index = json.loads(re.search(r'id="pairs">(.*?)</script>', data)[1])
        images = [pymupdf.Pixmap(base64.b64decode(raw, validate=True))
                  for raw in re.findall(r'id="img[0-9]+">([^<]+)</script>', data)]
        return data, index, images

    def test_ranges(self):
        self.assertEqual(selection(["4:1", "2-4:3-5", "2:3", "1"], 4, 5),
                         [(4, 1), (2, 3), (3, 4), (4, 5), (1, 1)])
        for bad in ([], ["0"], ["-1"], ["2-1"], ["3"], ["1:3"], ["1-2:1"],
                    ["1:2:1"], ["one"], ["1:"], ["1<script>"]):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                selection(bad, 2, 2)

    def test_only_selected_pixels_leave_the_pdf(self):
        review(self.left, self.right, self.result, ["2:1"])
        data, index, images = self.read()
        self.assertNotIn("secretTitle", data)
        for path in (self.root, self.left, self.right):
            self.assertNotIn(path.name, data)
        self.assertEqual(index, [[dict(id=0, page=2, w=160, h=80),
                                  dict(id=1, page=1, w=100, h=100)]])
        self.assertEqual([(p.width, p.height) for p in images], [(320, 160), (200, 200)])
        self.assertEqual(images[0].pixel(100, 100), (255, 255, 255))
        self.assertEqual(images[1].pixel(100, 100), (0, 0, 255))

    def test_reuse_and_scale(self):
        self.assertEqual(review(self.left, self.right, self.result, ["1", "2:1", "1", "1:2"]), 3)
        _, index, images = self.read()
        self.assertEqual([[p["id"] for p in pair] for pair in index], [[0, 1], [2, 1], [3, 4]])
        self.assertEqual(images[0].pixel(50, 50), (255, 0, 0))
        self.assertEqual(images[4].width, 3072)
        self.assertLessEqual(abs(images[3].width - 80 * 3072 / 3500), 1)

    def test_refuse_overwrites_and_incomplete_outputs(self):
        with self.assertRaises(ValueError):
            review(self.left, self.right, self.left, ["1"])
        with self.assertRaises(ValueError):
            review(self.left, self.right, self.result, ["3"])
        self.assertFalse(self.result.exists())
        with patch.object(pymupdf.Page, "get_pixmap", side_effect=RuntimeError("render failed")):
            with self.assertRaisesRegex(RuntimeError, "render failed"):
                review(self.left, self.right, self.result, ["1"])
        self.assertFalse(self.result.exists())
        self.result.write_bytes(b"keep")
        with self.assertRaises(FileExistsError):
            review(self.left, self.right, self.result, ["1"])
        self.assertEqual(self.result.read_bytes(), b"keep")

    def test_only_pdfs(self):
        image = self.root / "original.png"
        with pymupdf.open(self.left) as doc:
            doc[0].get_pixmap().save(image)
        with self.assertRaisesRegex(ValueError, "PDF"):
            review(image, self.right, self.result, ["1"])
        self.assertFalse(self.result.exists())


if __name__ == "__main__":
    unittest.main()
