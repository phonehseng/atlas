"""the credits rules, with markers taken from real episodes that used to be cut short"""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from marquee.credits import finished, window  # noqa: E402


class Window(unittest.TestCase):
    def test_credits_to_the_end(self):
        self.assertEqual(window(1300, 1420, 1425), (1300, None))

    def test_scene_after_the_credits_brings_the_picture_back(self):
        # initial d: 125 s of credits, then 27 s of story
        self.assertEqual(window(1268, 1393, 1420), (1268, 1393))

    def test_short_marker_with_story_behind_it_is_ignored(self):
        # cyberpunk edgerunners: a 27 s "outro" with more than three minutes of episode after it
        self.assertIsNone(window(1277, 1304, 1500))

    def test_marker_in_the_middle_is_ignored(self):
        self.assertIsNone(window(500, 620, 1400))

    def test_marker_without_an_end_runs_to_the_end(self):
        self.assertEqual(window(1300, None, 1400), (1300, None))

    def test_unknown_length(self):
        self.assertIsNone(window(1300, 1400, 0))


class Finished(unittest.TestCase):
    def test_real_end(self):
        self.assertTrue(finished(1419.9, 1420))

    def test_dropped_stream_is_not_the_end(self):
        self.assertFalse(finished(700, 1420))


if __name__ == "__main__":
    unittest.main()
