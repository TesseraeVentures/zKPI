"""Options on an index: a chain's strikes, its contracts' numbers, the house's price, the
backtest and what the chain services and the page are given (`zkpi/option.py`)."""

from __future__ import annotations

import json
from pathlib import Path

import pytest

from zkpi import binary, chain, option, publish, slope
from zkpi.chain import Timing
from zkpi.cli import CARDS_DOC, main
from zkpi.option import OptionError, Projected
from zkpi.units import ONE, millionths

from zkpi_support import FIXTURES, cards_with

CARDS = cards_with()
TIPS = option.settings(CARDS, "JITO-TIPS-OPT-7E")
APY = option.settings(CARDS, "SOL-APY-OPT-7E")
PUBLISHED = json.loads((FIXTURES / "index.json").read_bytes())
WHEN = Timing(1098, 1_795_829_273, 92_778)
NOW = 1_795_915_862
CONTRACTS = ["SOL-BURN-7E", "JITO-TIPS-7E", "SOL-APY-7E", "SOL-BURN-RANGE-7E"]
OPTIONS = ["JITO-TIPS-OPT-7E", "SOL-APY-OPT-7E"]
# every card as it was before a card of options existed
BEFORE = {
    "SOL-REV-PERP": "c08e5d7dd1341f6af917a74dcee73977f9bfe70860c6f0766509ce45f68ff954",
    "JITO-MEV-PERP": "5605efb435c3642b502f635beb9db46109f791583c63fbfec773bacd7c205652",
    "SOL-APY-PERP": "b3ed24b0f9240104f8ef8aad9e224d20e00f50b3d232a8c7e4e2049e7acfc2a8",
    "SOL-BURN-7E": "dfcd399a72a22fb0f987b808b07d462c12293cd360e4e40b340fafe62f81b53b",
    "JITO-TIPS-7E": "a9f8da6011a2e1cac6aebd3180755b285f2568424f1e2389ac0494498f37531d",
    "SOL-APY-7E": "db84bfe3c1682ed8e8e92d74d07146ba4b3689ba623a54c6feb8fdf8ca4d3458",
    "SOL-BURN-RANGE-7E": "69910a44fc8c476491e34c6a14c784de6a1b9736f9e15848b71c5b13e7d9b388",
}


def observed(card_id: str) -> dict[int, int]:
    """An index's observations of epochs 880 to 1098, in millionths of its unit."""
    return {row["epoch"]: millionths(row["observation"])
            for row in PUBLISHED["indices"][card_id]["rows"] if row["observation"] is not None}


JITO = observed("JITO-MEV-PERP")
RETURN = observed("SOL-APY-PERP")


def approve(*cards: str):
    def change(document):
        document["binary"]["listed"] = [*document["binary"]["listed"], *cards]
    return change


def everything(regime: int | None = 1064) -> dict[str, dict]:
    """Every card of options measured on the published history of its index."""
    return {rule.card: option.measure(option.cases(observed(rule.index), rule), rule, regime)
            for rule in option.rules(CARDS)}


# ─── the cards ───────────────────────────────────────────────────────────────

def test_a_card_of_options_changes_no_card_that_was_there():
    assert {card.id: CARDS.hash_of(card.id) for card in CARDS.cards
            if card.id in BEFORE} == BEFORE
    assert [card.id for card in CARDS.options()] == OPTIONS
    # the settings of the options are the services', and no card's hash covers them
    wider = cards_with(lambda doc: doc["option"].__setitem__("half_spread", "0.1"))
    for card in CARDS.cards:
        assert wider.hash_of(card.id) == CARDS.hash_of(card.id)
    # a card of options is a contract card to nothing that was built before it
    assert [card.id for card in CARDS.binaries() if card.id in CONTRACTS] == CONTRACTS
    assert [rule.card for rule in binary.rules(CARDS) if rule.card in CONTRACTS] == CONTRACTS


def test_the_settings_are_the_cards_terms_and_the_sections():
    assert (TIPS.card, TIPS.index, TIPS.measure, TIPS.epochs) == (
        "JITO-TIPS-OPT-7E", "JITO-MEV-PERP", "tips", 7)
    assert (APY.index, APY.measure) == ("SOL-APY-PERP", "apy")
    for rule in (TIPS, APY):
        assert (rule.strikes, rule.cap_steps) == (7, 4)
        assert rule.expiries == ((0, 7), (1, 14), (4, 35))
        assert (rule.half_spread, rule.least_price, rule.min_samples) == (60_000, 30_000, 20)
        # both need an epoch's tips, and a chain listed weeks ahead is given longer to settle
        assert (rule.observation_lag, rule.least_open, rule.timeout_epochs) == (72_000, 86_400, 10)
        assert not rule.listed
    assert option.settings(cards_with(approve("SOL-APY-OPT-7E")), "SOL-APY-OPT-7E").listed
    assert not option.settings(cards_with(approve("SOL-APY-OPT-7E")), "JITO-TIPS-OPT-7E").listed
    for change, said in (
        (lambda doc: doc.pop("option"), "no `option` section"),
        (lambda doc: doc["option"].__setitem__("half_spread", "0.6"), "below a half"),
        (lambda doc: doc["option"].__setitem__("least_price", "low"), "not a number"),
        (lambda doc: doc["option"].__setitem__("min_samples", 0), "whole number of 1 or more"),
        (lambda doc: doc["option"].__setitem__("timeout_epochs", True), "whole number"),
    ):
        with pytest.raises(OptionError, match=said):
            option.settings(cards_with(change), "JITO-TIPS-OPT-7E")
    with pytest.raises(OptionError, match="not a card of options"):
        option.settings(CARDS, "JITO-TIPS-7E")
    with pytest.raises(OptionError, match="no card is called"):
        option.settings(CARDS, "SOL-FEES-OPT")


def _opt_card(document):
    return next(card for card in document["cards"] if card["id"] == "SOL-APY-OPT-7E")


def _card(document, key, value):
    _opt_card(document)[key] = value


@pytest.mark.parametrize("change, says", [
    (lambda doc: _card(doc, "strikes", 6), "an odd number of strikes"),
    (lambda doc: _card(doc, "strikes", 0), "strikes must be a whole number"),
    (lambda doc: _card(doc, "cap_steps", 0), "cap_steps must be a whole number"),
    (lambda doc: _card(doc, "expiries", []), "a list of expiries"),
    (lambda doc: _card(doc, "expiries", [{"weeks": 0}]), "`weeks` and `lead_epochs`"),
    # a chain's strikes are set before its window begins
    (lambda doc: _card(doc, "expiries", [{"weeks": 0, "lead_epochs": 6}]), "lead_epochs"),
    (lambda doc: _card(doc, "expiries", [{"weeks": 1, "lead_epochs": 14},
                                         {"weeks": 0, "lead_epochs": 7}]), "in order"),
    (lambda doc: _card(doc, "expiries", [{"weeks": 0, "lead_epochs": 14},
                                         {"weeks": 1, "lead_epochs": 7}]), "in order"),
    # a contract's number is one byte
    (lambda doc: _card(doc, "strikes", 43), "more than 256 numbers"),
    (lambda doc: _opt_card(doc).pop("strike"), "no strike"),
    (lambda doc: _opt_card(doc).pop("window_epochs"), "window_epochs"),
    (lambda doc: _card(doc, "levels", 2), "no setting"),
    (lambda doc: _card(doc, "measure", "pump_sol"), "no index measures the pump_sol"),
    (lambda doc: doc["binary"].__setitem__("cards", {"SOL-APY-OPT-7E": {}}),
     "SOL-APY-OPT-7E is not a contract's card"),
    (lambda doc: doc.__setitem__("option", []), "option: not a mapping"),
])
def test_a_card_of_options_the_code_would_have_to_guess_at_is_refused(change, says):
    with pytest.raises(Exception, match=says):
        cards_with(change)


def test_the_cards_document_states_the_strike_rule_and_that_no_chain_is_listed():
    text = CARDS_DOC.read_text()
    assert text.count("- **Listing.** Not approved: its chains are priced and measured") == 2
    assert text.count("the 8th smallest of the 15 differences") == 2
    assert "rounded down to a millionth and then to its two leading digits" in text
    assert "7 for this Friday's chain, 14 for next Friday's, 35 for the chain 4 weeks on" in text
    # the contract cards are said as they were
    assert text.count("- **On chain.** Proposed:") == 3


# ─── the strikes ─────────────────────────────────────────────────────────────

def test_a_number_is_rounded_down_to_its_two_leading_digits():
    assert [option.two_digits(value) for value in (0, 7, 99, 100, 109, 199, 181_531_045, 27_589)] == [
        0, 7, 99, 100, 100, 190, 180_000_000, 27_000]


def test_the_strikes_of_this_fridays_chain_of_tips_by_hand():
    # the 28 epochs that end at 1096, seven before the last epoch, 1103
    made = option.strikes_of(JITO, 1103, 7, TIPS)
    seen = [JITO[epoch] for epoch in range(1069, 1097)]
    sums = [sum(seen[start:start + 7]) for start in range(22)]
    # the money is the newest sum: the seven epochs that end at the strike epoch
    assert made.anchor == 1096 and made.money == sums[-1] == 11_418_478_040
    assert sums[-1] == sum(JITO[epoch] for epoch in range(1090, 1097))
    # the move is the 8th smallest of the 15 differences between a sum and the one a window on
    moves = sorted(abs(sums[at + 7] - sums[at]) for at in range(15))
    assert len(moves) == 15 and made.move == moves[7] == 1_270_717_320
    # the step: the move as a mean an epoch, 181.531045, rounded down to two leading digits
    assert made.move // 7 == 181_531_045 and made.step == 180_000_000
    # the middle strike: 1,631.21 an epoch is nearest to nine steps, 1,620
    assert made.money // 7 == 1_631_211_148 and made.middle == 1_620_000_000
    assert [strike // 7 for strike in made.strikes] == [
        1_080_000_000, 1_260_000_000, 1_440_000_000, 1_620_000_000, 1_800_000_000,
        1_980_000_000, 2_160_000_000]
    # every strike is a mean times seven, so a mean is written with nothing rounded
    assert all(strike % 7 == 0 and strike // 7 % made.step == 0 for strike in made.strikes)
    # the same sums the over and under of that window takes its level from
    from zkpi.index import trailing_sums
    from zkpi.observe import Observation
    history = {epoch: Observation(epoch, value, "case", ()) for epoch, value in JITO.items()}
    assert trailing_sums(history, 1097, 7) == sorted(sums)


def test_a_chains_strikes_are_a_rule_on_its_last_epoch_alone():
    # the same chain whenever it is made: nothing after its strike epoch enters it
    early = {epoch: value for epoch, value in RETURN.items() if epoch <= 1095}
    assert option.strikes_of(early, 1109, 14, APY) == option.strikes_of(RETURN, 1109, 14, APY)
    made = option.strikes_of(RETURN, 1109, 14, APY)
    assert (made.anchor, made.step, made.middle) == (1095, 27_000, 5_022_000)
    # the far chain and the near chain of one last epoch are set at different epochs
    assert option.strikes_of(RETURN, 1109, 35, APY).anchor == 1074
    assert option.strikes_of(RETURN, 1109, 35, APY) != made
    # nothing while the strike epoch is not observed, or with an epoch of the lookback missing
    assert option.strikes_of(RETURN, 1109, 7, APY) is None
    assert option.strikes_of(RETURN, 880 + 27 + 13, 14, APY) is None
    assert option.strikes_of(RETURN, 880 + 27 + 14, 14, APY) is not None
    gone = {epoch: value for epoch, value in RETURN.items() if epoch != 1080}
    assert option.strikes_of(gone, 1109, 14, APY) is None
    # an index that does not move has no step, and so no chain
    flat = {epoch: 5_000_000 for epoch in range(100, 140)}
    assert option.strikes_of(flat, 146, 7, APY) is None
    # An index that rises by 1,000 an epoch: every sum is 49,000 above the one a window
    # before, so the step is 7,000, and the money is 175,000, a mean of 25,000, which is
    # nearest to 28,000.
    rising = {epoch: 1_000 * (epoch - 99) for epoch in range(100, 128)}
    made = option.strikes_of(rising, 134, 7, APY)
    assert (made.move, made.step, made.money, made.middle) == (49_000, 7_000, 175_000, 28_000)
    # With the newest seven epochs 500 lower each, the money's mean is 24,500: as near to
    # 21,000 as to 28,000, and the upper one is taken. One millionth lower and it is 21,000.
    def lowered(by: int) -> dict[int, int]:
        return {epoch: value - (by if epoch >= 121 else 0) for epoch, value in rising.items()}
    tied = option.strikes_of(lowered(500), 134, 7, APY)
    assert (tied.step, tied.money, tied.middle) == (7_000, 171_500, 28_000)
    below = option.strikes_of(lowered(501), 134, 7, APY)
    assert (below.step, below.money, below.middle) == (7_000, 171_493, 21_000)
    assert [strike // 7 for strike in below.strikes] == [0, 7_000, 14_000, 21_000, 28_000,
                                                         35_000, 42_000]


def test_each_contract_has_its_own_number_and_an_even_one_is_a_call():
    numbers = {}
    for slot in range(3):
        for position in range(7):
            for kind in (option.CALL, option.PUT):
                numbers[option.number_of(TIPS, slot, position, kind)] = (slot, position, kind)
    assert sorted(numbers) == list(range(42))
    assert numbers[0] == (0, 0, "call") and numbers[1] == (0, 0, "put")
    assert numbers[13] == (0, 6, "put") and numbers[14] == (1, 0, "call")
    assert numbers[41] == (2, 6, "put")
    assert all((number % 2 == 0) == (kind == "call") for number, (_, _, kind) in numbers.items())


def test_a_chain_is_a_call_and_a_put_at_each_strike_each_capped_four_steps_on():
    made = option.strikes_of(JITO, 1103, 7, TIPS)
    named = option.chain_of(TIPS, 0, made)
    assert [contract.number for contract in named] == list(range(14))
    width = 4 * made.step * 7
    for contract in named:
        assert contract.strike == made.strikes[contract.position]
        if contract.kind == "call":
            # the high side of the slope from the strike up to its cap
            assert (contract.low, contract.high, contract.side) == (
                contract.strike, contract.strike + width, slope.HIGH)
            assert contract.far == contract.high
        else:
            # the low side of the slope from its floor up to the strike
            assert (contract.low, contract.high, contract.side) == (
                contract.strike - width, contract.strike, slope.LOW)
            assert contract.far == contract.low
    # the second expiry's chain has the next fourteen numbers
    assert [contract.number for contract in option.chain_of(TIPS, 1, made)] == list(range(14, 28))
    # a put whose floor would be below nothing is not made
    low = option.Strikes(1, 0, 0, 10, 30, tuple(7 * 10 * place for place in range(0, 7)))
    kinds = [(contract.position, contract.kind) for contract in option.chain_of(TIPS, 0, low)]
    assert (3, "put") not in kinds and (4, "put") in kinds and (0, "call") in kinds


# ─── the price ───────────────────────────────────────────────────────────────

def test_a_price_is_the_mean_share_the_past_cases_would_pay():
    # an index that goes 1, 2, 3, 1, 2, 3: seen from an epoch, the next is twice it, half
    # again as much, or a third of it, each a third of the time
    values = {epoch: 1_000 * (1 + (epoch - 100) % 3) for epoch in range(100, 161)}
    made = option.project(values, 161, 1, 160, 5)
    # from 1,000: 333 (a third, rounded down), 1,500 and 2,000 in equal number
    assert made.samples == 60 and made.observed == 0 and made.counted == 0
    assert made.values == (333,) * 20 + (1_500,) * 20 + (2_000,) * 20
    # the slope from 1,000 to 2,000: nothing, a half and the whole, so a half on average
    assert option.share(made, 1_000, 2_000) == (2 * 30 * ONE + ONE) // 122 == ONE // 2
    # every case at or below the low level: still above nothing, as a binary's price is
    assert option.share(made, 2_000, 3_000) == ONE // 122
    # every case at or above the high level: still short of the whole
    assert option.share(made, 100, 333) == 121 * ONE // 122
    # one case's share is rounded down to a millionth: (1,500 - 333) / 2,667 of a unit
    assert option.share(made, 333, 3_000) == (2 * 20 * (437_570 + 625_046) + ONE) // 122
    with pytest.raises(OptionError, match="levels rise"):
        option.share(made, 5, 5)
    # an epoch of the window observed counts as it is, and the rest is projected
    made = option.project(values, 160, 2, 160, 5)
    assert (made.observed, made.counted, made.values[0]) == (1, 1_000, 1_333)
    # a window that begins after a gap takes the cases the same distance ahead
    ahead = option.project(values, 163, 2, 160, 5)
    assert ahead.samples == 57 and ahead.observed == 0
    # nothing once the window is over, with too few cases, or from an epoch not observed
    assert option.project(values, 154, 7, 160, 5) is None
    assert option.project(values, 161, 1, 160, 61) is None
    assert option.project(values, 161, 1, 161, 5) is None
    # and it never looks past the epoch it is priced from
    later = dict(values) | {161: 10 ** 12, 162: 10 ** 12}
    assert option.project(later, 161, 1, 160, 5) == made.__class__(
        (333,) * 20 + (1_500,) * 20 + (2_000,) * 20, 0, 0)


def test_the_price_takes_the_cases_the_contracts_price_takes():
    # the same past cases as the over and under: where every case is on one side of a
    # level, the two rules agree to the half counts they add
    this = option.project(JITO, 1097, 7, 1098, TIPS.min_samples)
    over = binary.price(JITO, 1097, 7, 10_240_946_975, 1098, 20)
    assert (this.samples, this.observed, this.counted) == (over.samples, over.observed, over.counted)
    assert this.samples == 214 and this.counted == JITO[1097] + JITO[1098]
    reach = sum(1 for value in this.values if value >= 10_240_946_975)
    assert reach == over.reached
    # a slope one millionth wide at the level is that over and under
    narrow = option.share(this, 10_240_946_974, 10_240_946_975)
    assert narrow == (2 * reach * ONE + ONE) // (2 * 214 + 2)
    assert abs(narrow - over.yes) < 3_000
    # a call struck lower is worth more, and a wider cap makes a unit pay less of itself
    made = option.strikes_of(JITO, 1103, 7, TIPS)
    shares = [option.share(this, contract.low, contract.high)
              for contract in option.chain_of(TIPS, 0, made) if contract.kind == "call"]
    assert shares == sorted(shares, reverse=True) and shares[0] == 387_877
    assert option.share(this, made.strikes[0], made.strikes[0] + 10 ** 12) < shares[0]
    # what a slope pays is the settlement rule's own split of one unit
    assert option.paid(10, 10, 20) == 0 and option.paid(15, 10, 20) == ONE // 2
    assert option.paid(25, 10, 20) == ONE and option.paid(11, 10, 13) == 333_333
    for value, low, high in ((7, 3, 11), (10 ** 10, 9 * 10 ** 9, 2 * 10 ** 10)):
        assert option.paid(value, low, high) == slope.split(1, value, low, high)[0]


def test_each_side_is_offered_at_its_expected_share_and_the_half_spread():
    assert option.side_asks(387_877, TIPS) == [672_123, 447_877]
    # a side too sure to be worth offering is not offered
    assert option.side_asks(986_905, TIPS) == [73_095, None]
    assert option.side_asks(2_325, TIPS) == [None, 62_325]


# ─── the backtest ────────────────────────────────────────────────────────────

def test_the_backtest_prices_each_chain_from_what_was_known_then():
    priced = option.cases(JITO, TIPS)
    assert len(priced) == 42_925
    chains = {(case["slot"], case["last_epoch"]) for case in priced}
    assert len(chains) == 505
    by_slot = {slot: sorted({last for at, last in chains if at == slot}) for slot in range(3)}
    # each expiry's chains end at every epoch the history lets its strikes be set for
    assert [(len(ends), ends[0], ends[-1]) for ends in by_slot.values()] == [
        (185, 914, 1098), (178, 921, 1098), (142, 957, 1098)]
    lead = dict(enumerate(lead for _, lead in TIPS.expiries))
    for case in priced[::97]:
        last, as_of = case["last_epoch"], case["as_of"]
        # priced on the eve of one of the seven epochs after its strike epoch
        assert last - lead[case["slot"]] <= as_of < last - lead[case["slot"]] + 7
        assert as_of < last and case["samples"] >= TIPS.min_samples
        assert 0 < case["share"] < ONE and 0 <= case["paid"] <= ONE
        # a price is made from the observations up to its epoch and nothing later
        known = {epoch: value for epoch, value in JITO.items() if epoch <= as_of}
        made = option.strikes_of(known, last, lead[case["slot"]], TIPS)
        contract = next(found for found in option.chain_of(TIPS, case["slot"], made)
                        if (found.kind, found.position) == (case["option"], case["position"]))
        house = option.project(known, last - 6, 7, as_of, TIPS.min_samples)
        assert case["share"] == option.share(house, contract.low, contract.high)
        total = sum(JITO[epoch] for epoch in range(last - 6, last + 1))
        assert case["paid"] == option.paid(total, contract.low, contract.high)
        assert case["inside"] == (made.strikes[0] <= total <= made.strikes[-1])
        if as_of == last - 1:
            # on the eve of the last epoch, the taker who knows it knows what is paid
            assert case["ahead"] == case["paid"]


def test_the_measurement_of_29_november_2026():
    results = everything()
    tips, rate = results["JITO-TIPS-OPT-7E"], results["SOL-APY-OPT-7E"]
    assert (tips["cases"], tips["chains"], tips["epochs"]) == (42_925, 505, [908, 1098])
    assert (rate["cases"], rate["chains"], rate["epochs"]) == (48_734, 505, [908, 1098])
    # far better than a half every time on both, and it leans: high on the tips
    assert (tips["error"], tips["error_of_a_half"], tips["bias"]) == (0.0678, 0.1737, 0.0676)
    assert (rate["error"], rate["error_of_a_half"], rate["bias"]) == (0.0429, 0.1889, -0.014)
    # the sum landed among the strikes in most chains of tips, and fewer of the return
    assert (tips["inside"], rate["inside"]) == (0.8416, 0.7109)
    for made in results.values():
        assert not made["listed"]
        # the further off a chain's strikes are set, the worse its prices
        errors = [row["error"] for row in made["by_expiry"]]
        assert errors == sorted(errors) and len(errors) == 3
        assert [row["lead_epochs"] for row in made["by_expiry"]] == [7, 14, 35]
        assert sum(row["cases"] for row in made["by_expiry"]) == made["cases"]
        assert sum(row["cases"] for row in made["by_option"]) == made["cases"]
        assert sum(row["cases"] for row in made["calibration"]) == made["cases"]
        # the taker who knows the next observation gains at every half spread tried, and
        # takes less the wider it is
        taken = [row["taken"] for row in made["spreads"]]
        assert taken == sorted(taken, reverse=True)
        assert all(row["house_per_unit_taken"] < 0 for row in made["spreads"])
    # the staking return has fallen all year: four weeks on, the sum is seldom among the strikes
    assert [row["inside"] for row in rate["by_expiry"]] == [0.8919, 0.7809, 0.3873]
    assert [row["inside"] for row in tips["by_expiry"]] == [0.8649, 0.8371, 0.8169]
    # and on its newest chains the rule is little better than a half every time
    assert rate["since_regime"] == {"from_epoch": 1064, "cases": 8_526, "error": 0.1491,
                                    "error_of_a_half": 0.1783, "bias": -0.2463}
    assert option.summary(tips)["by_expiry"] == tips["by_expiry"]
    assert set(option.summary(tips)) == {"chains", "cases", "epochs", "error", "error_of_a_half",
                                         "bias", "inside", "by_expiry"}
    with pytest.raises(OptionError, match="no chain"):
        option.measure([], TIPS)


def test_the_report_has_a_section_for_each_card_and_states_the_risk_once():
    report = option.markdown(everything(), CARDS)
    assert "—" not in report and "–" not in report
    sections = [line for line in report.splitlines() if line.startswith("## ")]
    assert sections == [
        "## The rule", "## How to read a card's figures",
        "## JITO-TIPS-OPT-7E: Options on Jito tips over seven epochs",
        "## SOL-APY-OPT-7E: Options on the Solana staking return over seven epochs"]
    assert report.count("Proposed: priced and measured here, and not listed or quoted.") == 2
    assert report.count("This is the options' main weakness as built") == 1
    assert report.count("No half spread in the table stops the taker") == 2
    assert "| the Friday 4 weeks on | 35 | 142 |" in report
    assert "0.0676 above what the high side was paid" in report
    assert "0.014 below what the high side was paid" in report


def test_the_report_in_the_repository_is_of_this_history():
    report = (Path(__file__).parents[1] / "docs" / "zkpi_options.md").read_text()
    assert report == option.markdown(everything(), CARDS)


# ─── the file for the chain services ─────────────────────────────────────────

def test_the_file_names_three_chains_a_card_and_every_contract_of_each():
    made = chain.document(PUBLISHED, CARDS, WHEN, NOW)
    assert made == json.loads((FIXTURES / "onchain.json").read_bytes())
    chains, options = made["option_chains"], made["options"]
    assert [(row["card"], row["weeks"]) for row in chains] == [
        (card, weeks) for card in OPTIONS for weeks in (0, 1, 4)]
    tips = chains[:3]
    # the windows of the over and under of tips for this Friday and the next, and the one
    # of the Friday four weeks on, each with its strike epoch
    assert [(row["first_epoch"], row["last_epoch"], row["strike_epoch"]) for row in tips] == [
        (1097, 1103, 1096), (1103, 1109, 1095), (1123, 1129, 1094)]
    over = [row for row in made["binaries"] if row["card"] == "JITO-TIPS-7E"]
    for row, binary_row in zip(tips, over):
        for key in ("first_epoch", "last_epoch", "settles_on", "closes_at", "index", "as_of"):
            assert row[key] == binary_row[key], key
    assert tips[2]["settles_on"] == tips[0]["settles_on"] + 4 * 7 * 86_400
    # a chain pays back ten epochs after its window, where a contract pays back after four
    assert tips[0]["times_out_at"] == over[0]["times_out_at"] + 6 * 92_778
    assert tips[0]["strikes"] == [7 * mean for mean in range(1_080_000_000, 2_160_000_001,
                                                             180_000_000)]
    assert (tips[0]["step"], tips[0]["money"], tips[0]["move"]) == (
        7 * 180_000_000, 11_418_478_040, 1_270_717_320)
    assert (tips[0]["samples"], tips[1]["samples"], tips[2]["samples"]) == (214, 208, 188)
    assert [row["numbers"] for row in tips] == [list(range(14)), list(range(14, 28)),
                                                list(range(28, 42))]
    # fourteen contracts a chain, each a slope with its number, its two levels and which
    # side is the option
    assert len(options) == 2 * 3 * 14
    for row in options:
        assert row["kind"] == "slope" and row["epochs"] == 7
        assert row["number"] % 2 == (0 if row["option"] == "call" else 1)
        assert row["side"] == (1 if row["option"] == "call" else 0)
        low, high = row["levels"]
        assert 0 <= low < high and high - low == 4 * row["step"]
        assert row["strike"] == (low if row["option"] == "call" else high)
        assert sum(row["probabilities"]) == ONE and min(row["probabilities"]) > 0
        assert row["number"] == option.number_of(
            TIPS, (0, 1, 4).index(row["weeks"]), row["position"], row["option"])
    first = options[0]
    assert (first["card"], first["index"], first["number"], first["option"]) == (
        "JITO-TIPS-OPT-7E", 2, 0, "call")
    assert first["levels"] == [7_560_000_000, 12_600_000_000]
    assert first["probabilities"] == [612_123, 387_877]
    # no two contracts of the file are one contract on the chain
    places = {(row["index"], row["last_epoch"], row["number"]) for row in options}
    assert len(places) == len(options)


def test_a_proposed_card_of_options_has_nothing_to_list_and_no_ask():
    made = chain.document(PUBLISHED, CARDS, WHEN, NOW)
    for row in made["option_chains"] + made["options"]:
        assert row["approved"] is False and row["listable"] is False
    assert all(row["side_asks"] == [None, None] for row in made["options"])
    # whatever the moment, and whatever contract cards are approved
    for moment in (NOW, NOW + 86_400, 1_796_200_385):
        later = chain.document(PUBLISHED, cards_with(approve(*CONTRACTS[1:])), WHEN, moment)
        assert not any(row["listable"] or any(row["side_asks"]) for row in later["options"])
    # and the file with every contract card approved names no option to list either
    approved = json.loads((FIXTURES / "onchain_approved.json").read_bytes())
    assert approved == chain.document(
        PUBLISHED, cards_with(approve(*CONTRACTS[1:])), WHEN, NOW)
    assert approved["options"] == made["options"]
    assert approved["option_chains"] == made["option_chains"]


def test_the_owner_approves_a_card_of_options_by_naming_it_and_then_it_lists_and_quotes():
    made = chain.document(PUBLISHED, cards_with(approve(*CONTRACTS[1:], *OPTIONS)), WHEN, NOW)
    assert made == json.loads((FIXTURES / "onchain_options.json").read_bytes())
    plain = chain.document(PUBLISHED, CARDS, WHEN, NOW)
    assert all(row["approved"] and row["listable"] for row in made["option_chains"])
    assert all(row["approved"] and row["listable"] for row in made["options"])
    # each side at its expected share and the half spread: the low side, then the high side
    by_number = {row["number"]: row for row in made["options"] if row["card"] == OPTIONS[0]
                 and row["weeks"] == 0}
    assert by_number[0]["side_asks"] == [672_123, 447_877]
    assert by_number[1]["side_asks"] == [73_095, None]
    assert by_number[12]["side_asks"] == [None, 62_325]
    for was, now in zip(plain["options"], made["options"]):
        low, high = was["probabilities"]
        assert now["side_asks"] == binary.side_asks((low, high), 60_000, 30_000)
        assert {**now, "approved": False, "listable": False, "side_asks": [None, None]} == was
    # approving one card of options changes nothing of the other's, or of a contract's
    one = chain.document(PUBLISHED, cards_with(approve("SOL-APY-OPT-7E")), WHEN, NOW)
    assert one["binaries"] == plain["binaries"] and one["ranges"] == plain["ranges"]
    assert [row for row in one["options"] if row["card"] == OPTIONS[0]] == [
        row for row in plain["options"] if row["card"] == OPTIONS[0]]
    assert all(row["listable"] for row in one["options"] if row["card"] == OPTIONS[1])
    # past the moment a chain's entries stop it has no ask and is not listed, and the
    # chains further off still are
    late = chain.document(PUBLISHED, cards_with(approve(*OPTIONS)), WHEN, 1_796_200_385)
    front = [row for row in late["options"] if row["weeks"] == 0]
    assert not any(row["listable"] or any(row["side_asks"]) for row in front)
    assert all(row["listable"] for row in late["options"] if row["weeks"] == 4)


def test_a_chain_whose_strike_epoch_is_not_observed_has_no_strikes_and_no_contract():
    # were the far chain's strikes set 20 epochs before its last, epoch 1109 would set them
    def sooner(document):
        for card in document["cards"]:
            if card["kind"] == "options":
                card["expiries"][2]["lead_epochs"] = 20
    made = chain.document(PUBLISHED, cards_with(sooner), WHEN, NOW)
    far = [row for row in made["option_chains"] if row["weeks"] == 4]
    assert [(row["strike_epoch"], row["strikes"], row["numbers"]) for row in far] == [
        (1109, None, [])] * 2
    assert not any(row["weeks"] == 4 for row in made["options"])
    assert len(made["options"]) == 2 * 2 * 14
    # with no timing kept, no chain is named at all
    bare = chain.document(PUBLISHED, CARDS, None, NOW)
    assert bare["option_chains"] == [] and bare["options"] == []


def test_the_command_says_each_chain_and_writes_the_report(tmp_path, capsys, monkeypatch):
    monkeypatch.setattr(chain.time, "time", lambda: NOW)
    reports = tmp_path / "reports"
    reports.mkdir()
    (reports / "index.json").write_bytes((FIXTURES / "index.json").read_bytes())
    past = tmp_path / "data" / "history" / "trillium"
    past.mkdir(parents=True)
    (past / "1098.json").write_bytes((FIXTURES / "trillium" / "1098.json").read_bytes())
    args = ["--data", str(tmp_path / "data"), "--reports", str(reports)]
    assert main(args + ["onchain"]) == 0
    said = capsys.readouterr().out
    assert said.count("14 options at strikes") == 6
    assert said.count("(a proposed card: no chain of it is listed)") == 6
    assert "JITO-TIPS-OPT-7E epochs 1123 to 1129" in said
    # the report's command needs the history itself, which this folder has one epoch of
    assert main(args + ["option", "--markdown", str(tmp_path / "options.md")]) == 1
    assert "the history holds no chain the rule can price" in capsys.readouterr().out


# ─── the page's copy ─────────────────────────────────────────────────────────

def test_the_page_is_given_every_chain_with_its_strikes_and_no_price():
    onchain = json.loads((FIXTURES / "onchain.json").read_bytes())
    page = publish.options(PUBLISHED, onchain, CARDS)
    assert page == json.loads((Path(__file__).parents[1] / "site" / "test" / "fixtures"
                               / "zkpi-options.json").read_bytes())
    assert [entry["card"]["id"] for entry in page["cards"]] == OPTIONS
    for entry, rule in zip(page["cards"], option.rules(CARDS)):
        assert entry["status"] == "proposed" and entry["card"]["kind"] == "options"
        assert entry["card"]["sha256"] == CARDS.hash_of(rule.card)
        assert entry["terms"] == {"strikes": 7, "cap_steps": 4, "epochs": 7}
        assert entry["sums"]["id"] == rule.index
        # the card's own words reach the page: the formula and the rule for the strikes
        assert "the 8th smallest of the 15 differences" in entry["card"]["strike"]
        assert entry["measured"] == option.summary(everything(None)[rule.card])
        assert [chain_["weeks"] for chain_ in entry["chains"]] == [0, 1, 4]
        assert [chain_["name"] for chain_ in entry["chains"]] == [
            "this Friday", "next Friday", "the Friday 4 weeks on"]
        for chain_ in entry["chains"]:
            assert len(chain_["strikes"]) == 7 and len(chain_["options"]) == 14
    tips = page["cards"][0]["chains"][0]
    assert tips["strikes"][0] == "7560" and tips["step"] == "1260"
    assert tips["options"][0] == {"number": 0, "option": "call", "position": 0, "strike": "7560",
                                  "levels": ["7560", "12600"], "side": 1}
    # no price, no probability and no ask is anywhere in it
    def names(value) -> set[str]:
        if isinstance(value, dict):
            return set(value) | {name for inner in value.values() for name in names(inner)}
        if isinstance(value, list):
            return {name for inner in value for name in names(inner)}
        return set()
    assert not names(page) & {"probabilities", "side_asks", "asks", "price", "samples",
                              "money", "move"}
    assert not any("probabilit" in name or "ask" in name for name in names(page))
    # approving a card changes its status on the page and nothing else
    approved = publish.options(PUBLISHED, onchain, cards_with(approve("SOL-APY-OPT-7E")))
    assert [entry["status"] for entry in approved["cards"]] == ["proposed", "listed"]
    approved["cards"][1]["status"] = "proposed"
    assert approved == page
    # with no file for the chain services yet, the cards are shown with no chain
    bare = publish.options(PUBLISHED, None, CARDS)
    assert [entry["chains"] for entry in bare["cards"]] == [[], []]
    assert bare["written_at"] is None
    # a file written before an option existed gives the page the cards and no chain
    old = {key: value for key, value in onchain.items() if not key.startswith("option")}
    assert [entry["chains"] for entry in publish.options(PUBLISHED, old, CARDS)["cards"]] == [[], []]


def test_publish_writes_the_options_file_beside_the_others(tmp_path):
    reports, public = tmp_path / "reports", tmp_path / "public"
    reports.mkdir()
    for name in ("index.json", "fair_values.json", "onchain.json"):
        (reports / name).write_bytes((FIXTURES / name).read_bytes())
    assert main(["--reports", str(reports), "publish", "--public", str(public)]) == 0
    onchain = json.loads((FIXTURES / "onchain.json").read_bytes())
    assert json.loads((public / "options.json").read_bytes()) == publish.options(
        PUBLISHED, onchain, CARDS)
    assert (public / "options.json").stat().st_mode & 0o777 == 0o644
    # the board's file is what it was: no chain of options is in it
    assert "OPT-7E" not in (public / "zkpi.json").read_text()


def test_the_windows_of_other_fridays_are_the_schedules_own():
    # the next two Fridays unless told otherwise, as every contract card has them
    rule = binary.settings(CARDS, "JITO-TIPS-7E")
    usual = binary.windows(1098, 1_795_829_273, 92_778, NOW, rule)
    assert binary.windows(1098, 1_795_829_273, 92_778, NOW, rule, (0, 1)) == usual
    assert binary.windows(1098, 1_795_829_273, 92_778, NOW, rule, [1]) == usual[1:]
    far, = binary.windows(1098, 1_795_829_273, 92_778, NOW, TIPS, [4])
    assert far.settles_on == usual[0].settles_on + 28 * 86_400
    # the latest epoch whose observation is final, 20 hours after it ends, before that Friday
    ends = 1_795_829_273 + (far.last_epoch - 1098) * 92_778
    assert ends + 72_000 <= far.settles_on < ends + 92_778 + 72_000
    assert (far.first_epoch, far.last_epoch) == (1123, 1129)
    assert far.closes_at == ends - 92_778 and far.times_out_at == ends + 10 * 92_778
    assert isinstance(option.project(JITO, far.first_epoch, 7, 1098, 20), Projected)
