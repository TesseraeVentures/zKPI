"""The calibration measures and proposes. Nothing it writes is on the path of an index."""

import random

import pytest

from zkpi import calibrate
from zkpi.calibrate import card_differences, collar, measure, round_figures
from zkpi.cli import ROOT
from zkpi.observe import Observation
from zkpi.units import millionths
from tests.zkpi_support import cards_with


def seen(values, first=100):
    return {epoch: Observation(epoch, value, "case", ()) for epoch, value in
            enumerate(values, first)}


def test_rounding_to_two_figures_goes_the_way_it_is_asked():
    assert round_figures(2_355_000_000, 2, up=True) == 2_400_000_000
    assert round_figures(2_355_000_000, 2, up=False) == 2_300_000_000
    assert round_figures(2_400_000_000, 2, up=True) == 2_400_000_000
    assert round_figures(41, 2, up=True) == 41
    assert round_figures(0, 2, up=False) == 0 and round_figures(-5, 2, up=True) == 0


def test_a_collar_holds_twice_the_range_and_never_goes_below_zero():
    # the three ranges measured on 28 November 2026
    assert collar(millionths("419.188295"), millionths("1711.264658")) == (
        0, millionths("2400"))
    assert collar(millionths("1175.761013"), millionths("7210.957038")) == (
        0, millionths("11000"))
    assert collar(millionths("4.930041"), millionths("6.393249")) == (
        millionths("4.1"), millionths("7.2"))
    for low, high in ((100, 200), (5_000_000, 5_000_001), (7, 7)):
        floor, cap = collar(low, high)
        assert floor <= low and cap >= high and cap > floor
        assert cap - floor >= 2 * (high - low) or floor == 0


def series(kind, length=80, seed=3, size=20_000_000):
    rng = random.Random(seed)
    level, values = 500_000_000, []
    for _ in range(length):
        if kind == "walk":
            level = max(1, level + rng.randrange(-size, size + 1))
            values.append(level)
        else:
            values.append(level + rng.randrange(-size, size + 1))
    return seen(values)


def test_persistence_is_used_where_the_observations_wander_and_not_where_they_scatter():
    cards = cards_with()
    card = cards.card("SOL-REV-PERP")
    wander = measure(card, series("walk"), cards, 100, 120)
    scatter = measure(card, series("noise"), cards, 100, 120)
    assert wander["roll"]["rule"] == "persistence"
    assert wander["roll"]["share_cancelled_by_persistence"] > 0
    assert scatter["roll"]["rule"] == "none"
    assert scatter["roll"]["share_cancelled_by_persistence"] < 0


def test_the_move_is_measured_only_since_the_regime_began_on_a_fresh_average():
    cards = cards_with()
    card = cards.card("SOL-REV-PERP")
    # a fall to a third at epoch 150, and nothing moving after it
    values = [1_500_000_000] * 50 + [500_000_000] * 30
    made = measure(card, seen(values), cards, 100, 150)
    assert made["move"] == "0" and made["step_largest"] == "0"
    assert made["regime"] == {"first_epoch": 150, "steps": 29}
    # the collar still sees the whole history
    assert made["range"]["high"] == "1500"
    # with no move measured, the margin move is the share of the index
    assert made["margin_move_from"] == "the share of the index"
    assert made["maintenance_share_of_index"] == pytest.approx(0.05, abs=1e-3)
    assert made["initial_share_of_index"] == pytest.approx(0.20, abs=1e-3)


def test_a_market_that_moves_more_than_the_share_gets_more_margin():
    cards = cards_with()
    made = measure(cards.card("SOL-REV-PERP"), series("walk", size=80_000_000), cards, 100,
                   120)
    assert made["margin_move_from"] == "the measured move"
    assert made["initial_share_of_index"] > 0.20
    assert made["maintenance_covers_99th"] is True
    assert millionths(made["step_largest"]) >= millionths(made["step_99th"])


def test_too_little_history_is_refused():
    cards = cards_with()
    card = cards.card("SOL-REV-PERP")
    with pytest.raises(ValueError, match="too little history"):
        measure(card, seen([5]), cards, 100, 100)
    with pytest.raises(ValueError, match="fewer than eight steps"):
        measure(card, series("walk", length=20), cards, 100, 115)
    with pytest.raises(ValueError, match="too little history"):
        measure(card, series("walk", length=20), cards, 100, 500)


def test_a_card_whose_collar_is_not_the_historys_is_said_so():
    cards = cards_with()
    observations = {m: series("walk", seed=n) for n, m in enumerate(("burn", "tips", "apy"))}
    result = calibrate.calibrate(observations, cards, 100, 120)
    wrong = card_differences(result, cards)
    assert len(wrong) == 3 and wrong[0].startswith("SOL-REV-PERP: the card says 0 to 2400")
    text = calibrate.markdown(result, cards)
    # the cards' collars are approved, and the report says so and not that they wait for Ben
    assert "which Ben has approved" in text and "proposals for Ben" not in text
    assert "worth nothing" in text

    def propose(document):
        document["cards"][0]["collar"]["status"] = "proposed"
    waiting = calibrate.markdown(result, cards_with(propose))
    assert "proposals for Ben" in waiting and "has approved" not in waiting
    assert "—" not in text and "–" not in text
    for card in cards.perps():
        assert text.count(f"| {card.id} |") == 3


def test_the_report_in_the_repository_is_of_the_cards_collars():
    # docs/zkpi_calibration.md is made from the history kept on the Mac, which is not in
    # the repository. This holds it to the cards: every proposed collar it shows is the one
    # the card carries.
    text = (ROOT / "docs" / "zkpi_calibration.md").read_text()
    assert "—" not in text and "–" not in text
    for card in cards_with().perps():
        row = next(line for line in text.splitlines() if line.startswith(f"| {card.id} |")
                   and "of the way up" in line)
        cells = [cell.strip() for cell in row.strip("|").split("|")]
        assert (cells[4], cells[5]) == (card.raw["collar"]["floor"], card.raw["collar"]["cap"])
