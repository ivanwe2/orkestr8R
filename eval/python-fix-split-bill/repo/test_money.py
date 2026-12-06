import unittest

from money import split_bill


class TestSplitBill(unittest.TestCase):
    def test_an_even_split(self):
        self.assertEqual(split_bill(900, 3), [300, 300, 300])


if __name__ == "__main__":
    unittest.main()