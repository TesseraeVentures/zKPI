"""The contracts on an index: their windows, levels, prices and backtests (`zkpi/binary.py`)."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from zkpi import binary
from zkpi.binary import BinaryError, Settings, Window
from zkpi.index import level, range_levels, trailing_sums
from zkpi.observe import Observation
from zkpi.units import ONE

from zkpi_support import FIXTURES, cards_with

CARDS = cards_with()
RULE = binary.settings(CARDS, "SOL-BURN-7E")
RANGE = binary.settings(CARDS, "SOL-BURN-RANGE-7E")
PUBLISHED = json.loads((FIXTURES / "index.json").read_bytes())


def observed(card_id: str) -> dict[int, int]:
    """An index's observations of epochs 880 to 1098, in millionths of its unit."""
    return {row["epoch"]: int(round(float(row["observation"]) * ONE))
            for row in PUBLISHED["indices"][card_id]["rows"] if row["observation"]}


BURN = observed("SOL-REV-PERP")


def everything(regime: int | None = 1064) -> dict[str, dict]:
    """Every L1 contract card measured on the published history of its index."""
    return {rule.card: binary.measure(binary.cases(observed(rule.index), rule), rule, regime)
            for rule in binary.rules(CARDS) if rule.index in PUBLISHED["indices"]}


def test_the_settings_are_the_cards_and_a_bad_one_is_refused():
    assert (RULE.card, RULE.index, RULE.epochs) == ("SOL-BURN-7E", "SOL-REV-PERP", 7)
    assert (RULE.half_spread, RULE.least_price, RULE.min_samples) == (60_000, 30_000, 20)
    assert (RULE.quote_units, RULE.quote_slots, RULE.timeout_epochs) == (500, 150, 4)
    assert (RULE.levels, RULE.kind, RULE.sides) == (1, "over_under", ("no", "yes"))
    for change, said in (
        (lambda doc: doc.pop("binary"), "no `binary` section"),
        (lambda doc: doc["binary"].__setitem__("half_spread", "0.6"), "below a half"),
        (lambda doc: doc["binary"].__setitem__("half_spread", "wide"), "not a number"),
        (lambda doc: doc["binary"].__setitem__("min_samples", 0), "whole number of 1 or more"),
        (lambda doc: doc["binary"].__setitem__("quote_units", True), "whole number"),
    ):
        with pytest.raises(BinaryError, match=said):
            binary.settings(cards_with(change), "SOL-BURN-7E")
    with pytest.raises(BinaryError, match="not a contract's card"):
        binary.settings(CARDS, "SOL-REV-PERP")
    with pytest.raises(BinaryError, match="no card is called"):
        binary.settings(CARDS, "SOL-FEES-7E")
    # the settings are the services', not a card's: changing one changes no card's hash
    wider = cards_with(lambda doc: doc["binary"].__setitem__("half_spread", "0.1"))
    assert wider.hash_of("SOL-BURN-7E") == CARDS.hash_of("SOL-BURN-7E")


def test_each_contract_card_has_its_own_index_kind_and_timing():
    by_card = {rule.card: rule for rule in binary.rules(CARDS)}
    assert list(by_card) == [
        "SOL-BURN-7E", "JITO-TIPS-7E", "SOL-APY-7E", "SOL-BURN-RANGE-7E",
        "RAY-USDC-7E", "JUP-BUYBACK-7E"]
    assert [(rule.index, rule.measure, rule.levels) for rule in by_card.values()] == [
        ("SOL-REV-PERP", "burn", 1), ("JITO-MEV-PERP", "tips", 1), ("SOL-APY-PERP", "apy", 1),
        ("SOL-REV-PERP", "burn", 2), ("RAY-USDC-IDX", "raydium_usdc", 1),
        ("JUP-BUYBACK-IDX", "jupiter_jup", 1)]
    assert (RANGE.kind, RANGE.sides) == ("range", ("low", "mid", "high"))
    # an epoch's tips are final later than its burn, and the staking return needs the tips
    assert [rule.observation_lag for rule in by_card.values()] == [
        21_600, 72_000, 72_000, 21_600, 21_600, 21_600]
    # everything a card does not set apart is the section's
    for rule in by_card.values():
        assert (rule.half_spread, rule.least_price, rule.min_samples, rule.epochs) == (
            60_000, 30_000, 20, 7)
    # and a card may set its own
    def own(doc):
        doc["binary"]["cards"]["SOL-BURN-RANGE-7E"] = {"half_spread": "0.04", "min_samples": 30}
    changed = binary.settings(cards_with(own), "SOL-BURN-RANGE-7E")
    assert (changed.half_spread, changed.min_samples, changed.least_price) == (40_000, 30, 30_000)
    assert binary.settings(cards_with(own), "SOL-BURN-7E") == RULE


def test_only_the_cards_named_as_listed_may_be_listed_and_quoted():
    assert {rule.card: rule.listed for rule in binary.rules(CARDS)} == {
        "SOL-BURN-7E": True, "JITO-TIPS-7E": False, "SOL-APY-7E": False,
        "SOL-BURN-RANGE-7E": False, "RAY-USDC-7E": True, "JUP-BUYBACK-7E": True}
    # the owner approves a card by adding it to the list
    more = cards_with(lambda doc: doc["binary"]["listed"].append("JITO-TIPS-7E"))
    assert binary.settings(more, "JITO-TIPS-7E").listed
    assert not binary.settings(more, "SOL-APY-7E").listed
    none = cards_with(lambda doc: doc["binary"].pop("listed"))
    assert not any(rule.listed for rule in binary.rules(none))


def test_a_ranges_levels_are_the_third_points_of_the_sums_the_median_is_of():
    history = {epoch: Observation(epoch, value, "case", ()) for epoch, value in BURN.items()}
    sums = trailing_sums(history, 1097, 7)
    assert len(sums) == 22 and sums == sorted(sums)
    # the 7th and 8th of the 22 in rising order, and the 15th and 16th, each mean rounded down
    lower, upper = (sums[6] + sums[7]) // 2, (sums[14] + sums[15]) // 2
    assert range_levels(history, 1097, 7) == (lower, upper) == (3_000_598_682, 3_053_752_522)
    assert binary.levels_of(history, 1097, RANGE) == (lower, upper)
    # the over and under's level is between them: the median of the same sums
    assert binary.levels_of(history, 1097, RULE) == (level(history, 1097, 7),) == (3_011_907_401,)
    assert lower < level(history, 1097, 7) < upper
    # about a third of the sums on each side
    assert [binary.side_of(value, (lower, upper)) for value in sums] == [0] * 7 + [1] * 8 + [2] * 7
    # nothing with an epoch missing before the window, and nothing where the levels are equal
    assert range_levels(history, 1100, 7) is None and binary.levels_of(history, 1100, RANGE) is None
    flat = {epoch: Observation(epoch, 5, "case", ()) for epoch in range(100, 128)}
    assert level(flat, 128, 7) == 35 and range_levels(flat, 128, 7) is None
    rising = {epoch: Observation(epoch, epoch, "case", ()) for epoch in range(100, 128)}
    # sums of 7 in a row from 100: 721, 728, and so on by sevens
    assert range_levels(rising, 128, 7) == (721 + 7 * 6 + 3, 721 + 7 * 14 + 3)
    # a value pays the side of how many levels it reaches
    assert [binary.side_of(value, (10, 20)) for value in (9, 10, 19, 20, 21)] == [0, 1, 1, 2, 2]
    assert [binary.side_of(value, (10,)) for value in (9, 10)] == [0, 1]


def test_a_price_is_the_share_of_past_cases_that_reach_the_level():
    # a burn that doubles every epoch: from 1, each next epoch is twice the last
    values = {epoch: 2 ** (epoch - 100) for epoch in range(100, 131)}
    # seen from epoch 130, the next epoch is always twice it: 2 * 2^30
    high, low = 2 ** 31, 2 ** 31 + 1
    made = binary.price(values, 131, 1, high, 130, 5)
    assert (made.samples, made.reached, made.observed, made.counted) == (30, 30, 0, 0)
    # every case reaches the level, and the price is still short of 1
    assert made.yes == 61 * ONE // 62 and made.sides == (ONE - made.yes, made.yes)
    assert binary.price(values, 131, 1, low, 130, 5).yes == ONE // 62
    # one epoch of the window observed: its value counts, and one more is projected
    made = binary.price(values, 130, 2, 2 ** 30 + 2 ** 31, 130, 5)
    assert (made.observed, made.counted, made.reached) == (1, 2 ** 30, 30)
    # a window that begins after a gap: the cases are the same distance ahead
    made = binary.price(values, 133, 2, 2 ** 33 + 2 ** 34, 130, 5)
    assert (made.samples, made.reached) == (27, 27)
    assert binary.price(values, 133, 2, 2 ** 33 + 2 ** 34 + 1, 130, 5).reached == 0

    # nothing is priced once the window is over, with too few cases, from an epoch that was
    # not observed, or when an epoch of the window was missed
    assert binary.price(values, 124, 7, 1, 130, 5) is None
    assert binary.price(values, 131, 1, high, 130, 31) is None
    assert binary.price(values, 131, 1, high, 131, 5) is None
    gone = {epoch: value for epoch, value in values.items() if epoch != 129}
    assert binary.price(gone, 128, 7, 1, 130, 5) is None
    # and it never looks past the epoch it is priced from
    later = dict(values) | {131: 10 ** 30, 132: 10 ** 30}
    assert binary.price(later, 131, 1, high, 130, 5) == binary.price(values, 131, 1, high, 130, 5)


def test_a_ranges_three_probabilities_sum_to_one_and_none_is_nothing():
    # an index that goes 1, 2, 3, 1, 2, 3: seen from an epoch, the next is twice it, half
    # again as much, or a third of it, each a third of the time
    values = {epoch: 1_000 * (1 + (epoch - 100) % 3) for epoch in range(100, 161)}
    assert values[160] == 1_000
    # from 1,000: the past cases give 2,000, 1,500 and 333.33 in equal number
    made = binary.price(values, 161, 1, (500, 1_800), 160, 5)
    assert (made.samples, made.counts) == (60, (20, 20, 20))
    assert made.sides == (333_334, 333_333, 333_333) and sum(made.sides) == ONE
    with pytest.raises(BinaryError, match="only an over and under"):
        made.yes
    # levels every case is below, or above: each side still has a price above nothing
    under = binary.price(values, 161, 1, (10_000, 20_000), 160, 5)
    assert under.counts == (60, 0, 0) and under.sides == (ONE - 2 * (ONE // 123), ONE // 123,
                                                          ONE // 123)
    over = binary.price(values, 161, 1, (1, 2), 160, 5)
    assert over.counts == (0, 0, 60) and over.sides[2] == 121 * ONE // 123
    assert sum(under.sides) == sum(over.sides) == ONE and min(under.sides + over.sides) > 0
    # one level given as a number or as a list of one is the same over and under
    assert binary.price(values, 161, 1, 1_800, 160, 5) == binary.price(values, 161, 1, (1_800,),
                                                                       160, 5)
    # the top side of a range is the YES of an over and under at its upper level, to the
    # half counts added
    yes = binary.price(values, 161, 1, 1_800, 160, 5)
    assert yes.counts == (40, 20) and abs(yes.yes - made.sides[2]) < 6_000
    # on the real burn, with two of this week's epochs observed
    levels = (3_000_598_682, 3_053_752_522)
    real = binary.price(BURN, 1097, 7, levels, 1098, RANGE.min_samples)
    assert real.sides == (948_957, 20_881, 30_162) and sum(real.sides) == ONE
    assert (real.samples, real.observed, sum(real.counts)) == (214, 2, 214)


def test_each_side_is_offered_at_its_probability_and_the_half_spread():
    assert binary.asks(500_000, 60_000, 30_000) == {"yes": 560_000, "no": 560_000}
    assert binary.asks(44_186, 60_000, 30_000) == {"yes": 104_186, "no": None}
    assert binary.asks(950_000, 60_000, 30_000) == {"yes": None, "no": 110_000}
    # a side nearly sure to lose is still offered, at no less than the half spread
    assert binary.asks(1, 60_000, 30_000)["yes"] == 60_001
    assert binary.asks(1, 20_000, 30_000)["yes"] is None
    # a range's three sides by the same rule, lowest side first
    assert binary.side_asks((333_334, 333_333, 333_333), 60_000, 30_000) == [
        393_334, 393_333, 393_333]
    assert binary.side_asks((948_957, 20_881, 30_162), 60_000, 30_000) == [None, 80_881, 90_162]
    assert binary.side_asks((999_000, 500, 500), 20_000, 30_000) == [None, None, None]
    # the sides of an over and under are NO then YES
    assert binary.side_asks((955_814, 44_186), 60_000, 30_000) == [None, 104_186]


def test_a_window_ends_with_the_last_epoch_final_before_a_friday_at_16():
    # 28 November 2026 is a Saturday. The Friday after is 4 December.
    saturday = 1_795_915_862
    friday = binary.friday_after(saturday)
    assert friday == 1_796_400_000 and friday % 86_400 == 16 * 3_600
    assert binary.friday_after(friday) == friday + 7 * 86_400
    assert binary.friday_after(friday - 1) == friday
    # epoch 1098 ended at 01:27 that Saturday, and an epoch lasts 92,778 seconds
    this, following = binary.windows(1098, 1_795_829_273, 92_778, saturday, RULE)
    assert this == Window(1097, 1103, friday, 1_796_200_385, 1_796_664_275)
    # the last epoch ends with six hours to spare before the Friday, and the next would not
    ends = 1_795_829_273 + 5 * 92_778
    assert ends + RULE.observation_lag <= friday < ends + 92_778 + RULE.observation_lag
    # entries stop when the last epoch begins, and it pays back four epochs after it ends
    assert this.closes_at == ends - 92_778 and this.times_out_at == ends + 4 * 92_778
    assert (following.first_epoch, following.last_epoch) == (1104, 1110)
    assert following.settles_on == friday + 7 * 86_400
    # This week's may be listed: every epoch before it is observed, and it stays open for
    # days. Next week's may not yet, since epochs before its window are still to come.
    assert binary.listable(this, 1098, saturday, RULE)
    assert not binary.listable(following, 1098, saturday, RULE)
    # nor a contract whose entries stop within a day
    assert not binary.listable(this, 1098, this.closes_at - 86_399, RULE)
    with pytest.raises(BinaryError, match="more than no time"):
        binary.windows(1098, 1_795_829_273, 0, saturday, RULE)


def test_the_range_is_on_the_over_and_unders_epochs_and_the_tips_may_end_one_earlier():
    saturday = 1_795_915_862
    burn = binary.windows(1098, 1_795_829_273, 92_778, saturday, RULE)
    assert binary.windows(1098, 1_795_829_273, 92_778, saturday, RANGE) == burn
    # tips need 20 hours to be final where the burn needs 6: the second Friday's window ends
    # an epoch earlier than the burn's
    tips = binary.settings(CARDS, "JITO-TIPS-7E")
    this, following = binary.windows(1098, 1_795_829_273, 92_778, saturday, tips)
    assert (this.first_epoch, this.last_epoch) == (1097, 1103)
    assert (following.first_epoch, following.last_epoch) == (1103, 1109)
    ends = 1_795_829_273 + 11 * 92_778
    assert ends + tips.observation_lag <= following.settles_on < ends + 92_778 + tips.observation_lag
    # while the tips of the newest epoch are still to come, the window is worked out from
    # the epoch before, which ended one epoch earlier: the same epochs
    behind = binary.windows(1097, 1_795_829_273 - 92_778, 92_778, saturday, tips)
    assert [(w.first_epoch, w.last_epoch, w.closes_at) for w in behind] == [
        (w.first_epoch, w.last_epoch, w.closes_at) for w in (this, following)]


def test_the_backtest_prices_each_window_from_what_was_known_then():
    priced = binary.cases(BURN, RULE)
    assert len(priced) == 1295 and len({case["first_epoch"] for case in priced}) == 185
    by_window: dict[int, list[dict]] = {}
    for case in priced:
        by_window.setdefault(case["first_epoch"], []).append(case)
        # priced from the eve of an epoch of its window, with that many epochs observed
        assert case["observed"] == case["as_of"] - case["first_epoch"] + 1
        assert sum(case["sides"]) == ONE and min(case["sides"]) > 0
        assert case["samples"] >= RULE.min_samples
    for first, cases in by_window.items():
        assert [case["observed"] for case in cases] == list(range(7))
        total = sum(BURN[epoch] for epoch in range(first, first + 7))
        # every price of a window has the window's one outcome
        assert {case["outcome"] for case in cases} in ({0}, {1})
        # and a price made with the last epoch still to come is what the house would quote
        again = binary.price({e: v for e, v in BURN.items() if e <= first + 5}, first, 7,
                             _level(first), first + 5, RULE.min_samples)
        assert list(again.sides) == cases[-1]["sides"]
        assert (total >= _level(first)) == bool(cases[0]["outcome"])
        # on the eve of the last epoch, the taker who knows it knows the outcome
        assert cases[-1]["ahead"] in ([ONE, 0], [0, ONE])


def test_the_backtest_of_a_range_has_three_sides_and_one_of_them_is_paid():
    priced = binary.cases(BURN, RANGE)
    assert len(priced) == 1295 and len({case["first_epoch"] for case in priced}) == 185
    history = {epoch: Observation(epoch, value, "case", ()) for epoch, value in BURN.items()}
    for case in priced:
        assert len(case["sides"]) == len(case["ahead"]) == 3
        assert sum(case["sides"]) == sum(case["ahead"]) == ONE and min(case["sides"]) > 0
        first = case["first_epoch"]
        total = sum(BURN[epoch] for epoch in range(first, first + 7))
        assert case["outcome"] == binary.side_of(total, range_levels(history, first, 7))
        if case["observed"] == 6:
            assert sorted(case["ahead"]) == [0, 0, ONE] and case["ahead"][case["outcome"]] == ONE


def _level(first: int) -> int:
    sums = sorted(sum(BURN[epoch] for epoch in range(start, start + 7))
                  for start in range(first - 28, first - 6))
    return (sums[10] + sums[11]) // 2


def test_the_measurement_of_28_november_2026():
    result = binary.measure(binary.cases(BURN, RULE), RULE, regime=1064)
    assert (result["cases"], result["windows"], result["epochs"]) == (1295, 185, [908, 1098])
    assert (result["card"], result["kind"], result["listed"]) == ("SOL-BURN-7E", "over_under", True)
    # far better than a half every time, and better with each epoch observed
    assert result["brier"] == 0.0686 and result["brier_of_even_odds"] == 0.25
    assert result["shares"] == [0.5514, 0.4486]
    scores = [row["brier"] for row in result["by_observed"]]
    assert scores == sorted(scores, reverse=True) and scores[0] == 0.1217
    # on the newest windows alone it is less good, on few windows
    assert result["since_regime"] == {"from_epoch": 1064, "cases": 203, "brier": 0.1133,
                                      "shares": [0.7586, 0.2414]}
    # A taker who knows the next observation gains at every half spread tried. The spread
    # narrows what they take and does not stop it.
    taken = [row["taken"] for row in result["spreads"]]
    assert taken == sorted(taken, reverse=True)
    assert all(row["house_per_unit_taken"] < -0.1 for row in result["spreads"])
    with pytest.raises(BinaryError, match="no window"):
        binary.measure([], RULE)


def test_every_card_is_measured_on_its_own_index():
    results = everything()
    assert {card: (made["brier"], made["brier_of_even_odds"]) for card, made in results.items()} == {
        "SOL-BURN-7E": (0.0686, 0.25), "JITO-TIPS-7E": (0.0691, 0.25),
        "SOL-APY-7E": (0.0397, 0.25), "SOL-BURN-RANGE-7E": (0.216, 0.6667)}
    for made in results.values():
        assert (made["cases"], made["windows"], made["epochs"]) == (1295, 185, [908, 1098])
        assert abs(sum(made["shares"]) - 1) < 0.001
        # the taker who knows the next observation gains from every card at every half spread
        assert all(row["house_per_unit_taken"] < -0.1 for row in made["spreads"])
        scores = [row["brier"] for row in made["by_observed"]]
        assert scores == sorted(scores, reverse=True)
    wide = results["SOL-BURN-RANGE-7E"]
    assert (wide["kind"], wide["listed"], wide["sides"]) == ("range", False, ["low", "mid", "high"])
    # the burn has kept moving: the middle of the trailing sums is where it lands least
    assert wide["shares"] == [0.4919, 0.1459, 0.3622]
    assert wide["since_regime"]["brier"] == 0.2899
    # every side of every price is in the range's table of probabilities
    assert sum(row["cases"] for row in wide["calibration"]) == 3 * 1295
    assert sum(row["cases"] for row in results["SOL-BURN-7E"]["calibration"]) == 1295
    assert binary.summary(wide) == {
        "windows": 185, "cases": 1295, "epochs": [908, 1098], "shares": [0.4919, 0.1459, 0.3622],
        "brier": 0.216, "brier_of_even_odds": 0.6667}


def test_the_report_has_a_section_for_each_card_and_says_which_are_proposed():
    report = binary.markdown(everything(), CARDS)
    assert "—" not in report and "–" not in report
    sections = [line for line in report.splitlines() if line.startswith("## ")]
    assert sections == [
        "## The rule", "## How to read a card's figures",
        "## SOL-BURN-7E: Solana fee burn over seven epochs",
        "## JITO-TIPS-7E: Jito tips over seven epochs",
        "## SOL-APY-7E: Solana staking return over seven epochs",
        "## SOL-BURN-RANGE-7E: Solana fee burn over seven epochs, a range of three"]
    assert report.count("Approved: its contracts are listed and quoted.") == 1
    assert report.count("Proposed: priced and measured here, and not listed or quoted.") == 3
    assert "0.0686" in report and "epoch 1064 or later" in report
    assert "LOW was paid in 49%, MID in 15% and HIGH in 36%" in report
    assert report.count("No half spread in the table stops the taker") == 4
    # the burn's change of rules is said of the burn's cards alone
    assert report.count("when the burn fell to a third") == 2


def test_the_report_says_what_the_table_shows_and_no_more():
    result = everything()["SOL-BURN-7E"]
    rows = result["spreads"]

    def said(change) -> str:
        made = json.loads(json.dumps(result))
        change(made["spreads"])
        return binary.markdown({"SOL-BURN-7E": made}, CARDS)

    def one_holds(spreads):
        spreads[-1]["house_per_unit_taken"] = 0.01

    def none_taken(spreads):
        for row in spreads:
            row["taken"], row["house_per_unit_taken"] = 0, None

    assert f"between {-rows[-1]['house_per_unit_taken']} and 0.19 of the payout" in said(
        lambda spreads: None)
    assert "does not lose to the taker who knows the next observation at a half\nspread of 0.15" \
        in said(one_holds)
    assert "That taker takes nothing at any half spread in the table." in said(none_taken)


def test_the_report_in_the_repository_is_of_this_history():
    report = (Path(__file__).parents[1] / "docs" / "zkpi_binary.md").read_text()
    assert report == binary.markdown(everything(), CARDS)


def test_settings_are_plain_values():
    assert isinstance(RULE, Settings) and RULE.observation_lag == 21_600
    assert RULE.least_open == 86_400
