import subprocess
import sys
import unittest
from pathlib import Path


REPORT = Path(__file__).resolve().parents[1] / "scripts" / "latency-report.py"


def report(log):
    return subprocess.run(
        [sys.executable, str(REPORT), "--buckets"],
        input=log, text=True, capture_output=True,
    )


class LatencyReportTests(unittest.TestCase):
    def test_bucket_boundaries_and_unit_conversion(self):
        result = report(
            "wire_request op=get_memo elapsed_ms=1.25\n"
            "wire_request op=get_memo elapsed_ms=0.45\n"
            "wire_request op=get_memo elapsed_ms=1\n"
            "history_profile mode=legacy draw_us=1234\n"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines()[1:], [
            "history_profile.legacy.draw 1 1.234 1.234 1.234 1 1=1",
            "wire_request.get_memo.elapsed 3 1.000 1.250 1.250 1 0=1,1=2",
        ])

    def test_lock_and_work_are_separate_and_unrelated_text_is_discarded(self):
        result = report(
            "unrelated elapsed_ms=3456\n"
            "wire_request op=/unrelated elapsed_ms=12\n"
            "store_access mode=read source=store.rs line=7 lock_ms=0.003 work_ms=2.1\n"
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines()[1:], [
            "store_access.read.store.rs.7.lock 1 0.003 0.003 0.003 0 0=1",
            "store_access.read.store.rs.7.work 1 2.100 2.100 2.100 1 2=1",
        ])

    def test_missing_samples_are_reported(self):
        result = report("wire_connect elapsed_ms=nan\n")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("No timing records", result.stderr)


if __name__ == "__main__":
    unittest.main()
