import unittest

from textutil import slugify


class SlugifyTests(unittest.TestCase):
    def test_punctuation_and_runs_of_separators(self):
        self.assertEqual(slugify("  Hello,   World!  "), "hello-world")

    def test_ampersand_and_digits(self):
        self.assertEqual(slugify("Rust & Go 2024"), "rust-go-2024")

    def test_only_separators_gives_nothing(self):
        self.assertEqual(slugify("---"), "")

    def test_characters_outside_a_z_are_separators(self):
        self.assertEqual(slugify("Ünïcode café"), "n-code-caf")

    def test_an_already_slug_text_is_unchanged(self):
        self.assertEqual(slugify("already-a-slug"), "already-a-slug")


if __name__ == "__main__":
    unittest.main()