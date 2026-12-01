"""Whole numbers of millionths, and the decimal strings they are written as.

No value of an index is ever a float. A file holds each as a decimal string, and the sums
run on Python's whole numbers, so the program's copy in Rust can agree to the last digit.
"""

from __future__ import annotations

from decimal import Decimal, InvalidOperation

ONE = 1_000_000
LAMPORTS_IN_SOL = 1_000_000_000
# a lamport is a thousandth of a millionth of a SOL
LAMPORTS_IN_MICRO = LAMPORTS_IN_SOL // ONE


def millionths(text: str) -> int:
    """A decimal string as a whole number of millionths. Refuses more than six decimals,
    so nothing is rounded without being said."""
    try:
        value = Decimal(text)
    except (InvalidOperation, TypeError) as error:
        raise ValueError(f"`{text}` is not a number") from error
    if not value.is_finite():
        raise ValueError(f"`{text}` is not a finite number")
    scaled = value * ONE
    if scaled != scaled.to_integral_value():
        raise ValueError(f"`{text}` has more than six decimals")
    return int(scaled)


def decimal(value: int) -> str:
    """A whole number of millionths as a decimal string, with no trailing zeros."""
    sign = "-" if value < 0 else ""
    whole, part = divmod(abs(value), ONE)
    if part == 0:
        return f"{sign}{whole}"
    return f"{sign}{whole}.{part:06d}".rstrip("0")


def micro_sol(lamports: int) -> int:
    """Lamports as millionths of a SOL, rounded down."""
    if lamports < 0:
        raise ValueError("an amount of lamports is never negative")
    return lamports // LAMPORTS_IN_MICRO
