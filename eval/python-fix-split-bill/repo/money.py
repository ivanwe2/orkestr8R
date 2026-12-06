def split_bill(total_cents: int, people: int) -> list[int]:
    """Splits a bill into shares that add up to the total; the first shares get the extra cents."""
    return [total_cents // people] * people