import unittest

from textutil import slugify, title_case


class TitleCaseTests(unittest.TestCase):
    def test_capitalizes_every_word(self):
        self.assertEqual(title_case("hello world"), "Hello World")

    def test_collapses_whitespace(self):
        self.assertEqual(title_case("  a   b\tc "), "A B C")


class SlugifyTests(unittest.TestCase):
    def test_a_plain_phrase(self):
        self.assertEqual(slugify("Hello World"), "hello-world")

    def test_punctuation_becomes_one_dash(self):
        self.assertEqual(slugify("Hello,   World!"), "hello-world")


if __name__ == "__main__":
    unittest.main()