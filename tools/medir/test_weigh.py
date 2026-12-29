"""`weigh.py`: how it reads the log of a run and compares binaries."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import weigh  # noqa: E402


class Weigh(unittest.TestCase):
    def test_only_the_commits_with_a_buffer_are_frames(self):
        log = b"""[1000.100]  -> wl_surface#20.commit()
[1000.200]  -> wl_surface#20.attach(nil, 0, 0)
[1000.300]  -> wl_surface#20.commit()
[1000.400]  -> wl_surface#20.attach(wl_buffer#31, 0, 0)
[1002.500]  -> wl_surface#20.commit()
[1003.000]  -> wl_surface#20.commit()
"""
        self.assertEqual(weigh.frames(log, 1_000_000), [2.5])

    def test_the_clock_of_the_log_wraps_around(self):
        log = b"[0.500] -> wl_surface#20.attach(wl_buffer#31, 0, 0)\n[1.000] -> wl_surface#20.commit()\n"
        self.assertEqual(weigh.frames(log, 7 * 2**32 - 1000), [2.0])

    def test_a_metric_at_zero_has_no_change(self):
        rows = [{"binary": b, "metric": m, "value": v} for b, m, v in (("a", "pss", 50.0), ("b", "pss", 35.0), ("a", "swap", 0.0), ("b", "swap", 0.0))]
        text = weigh.summary(rows, ["a", "b"])
        self.assertIn("35.0 ±0.0 -30 %", text)
        self.assertEqual(text.count("%"), 1)


if __name__ == "__main__":
    unittest.main()
