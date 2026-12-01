"""Values are whole numbers of millionths, written as decimal strings."""

import pytest

from zkpi.units import decimal, micro_sol, millionths


@pytest.mark.parametrize("text, value", [("0", 0), ("1", 1_000_000), ("0.000001", 1),
                                         ("193.285894", 193_285_894), ("5.3", 5_300_000),
                                         ("-2.5", -2_500_000), ("2080", 2_080_000_000)])
def test_a_decimal_string_and_its_millionths(text, value):
    assert millionths(text) == value
    assert decimal(value) == text


def test_a_seventh_decimal_is_refused_not_rounded():
    with pytest.raises(ValueError, match="more than six decimals"):
        millionths("0.0000001")


@pytest.mark.parametrize("text", ["", "abc", "nan", "inf", None])
def test_what_is_not_a_number_is_refused(text):
    with pytest.raises(ValueError):
        millionths(text)


def test_lamports_round_down_to_millionths_of_a_sol():
    assert micro_sol(1_318_040_408_104) == 1_318_040_408
    assert micro_sol(999) == 0 and micro_sol(1_000) == 1
    with pytest.raises(ValueError):
        micro_sol(-1)
