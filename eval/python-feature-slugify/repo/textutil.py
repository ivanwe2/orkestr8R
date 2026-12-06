"""Small text helpers."""


def title_case(text: str) -> str:
    """Capitalize every word of `text`; words are split on whitespace and joined with one space."""
    return " ".join(word.capitalize() for word in text.split())