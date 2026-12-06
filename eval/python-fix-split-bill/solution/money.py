def split_bill(total_cents: int, people: int) -> list[int]:
    """Splits a bill into shares that add up to the total; the first shares get the extra cents."""
    base, extra = divmod(total_cents, people)
    return [base + 1 if i < extra else base for i in range(people)]