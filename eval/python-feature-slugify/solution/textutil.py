"""Small text helpers."""

import re


def title_case(text: str) -> str:
    """Capitalize every word of `text`; words are split on whitespace and joined with one space."""
    return " ".join(word.capitalize() for word in text.split())


def slugify(text: str) -> str:
    """Lowercase `text` and turn every run of characters outside a-z and 0-9 into one '-'."""
    return re.sub(r"[^a-z0-9]+", "-", text.lower()).strip("-")