import unittest

from money import split_bill


class TestHidden(unittest.TestCase):
    def test_the_remainder_goes_to_the_first_shares(self):
        self.assertEqual(split_bill(1000, 3), [334, 333, 333])

    def test_two_extra_cents(self):
        self.assertEqual(split_bill(5, 3), [2, 2, 1])

    def test_zero_shares_at_the_end(self):
        self.assertEqual(split_bill(2, 4), [1, 1, 0, 0])

    def test_the_shares_add_up_to_the_total(self):
        self.assertEqual(sum(split_bill(12345, 7)), 12345)

    def test_nothing_gives_nothing(self):
        self.assertEqual(split_bill(0, 2), [0, 0])


if __name__ == "__main__":
    unittest.main()