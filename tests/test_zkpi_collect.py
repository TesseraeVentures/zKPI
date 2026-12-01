"""What a protocol collects is counted from every transaction of its account, exactly, and an
epoch that is not wholly read has no figure."""

import json

import pytest

from zkpi import collect
from zkpi.cards import CardError
from zkpi.collect import CollectError, Kept, Measure
from zkpi import rpc as rpc_module
from zkpi.rpc import READ_METHODS, Rpc, RpcError
from tests.zkpi_support import GENESIS, cards_with

SLOTS = 432_000
WSOL = "So11111111111111111111111111111111111111112"
USDC = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
FEE_PROGRAM = "pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ"
SYSTEM = "11111111111111111111111111111111"


def measure(**changed) -> Measure:
    made = dict(id="made", title="Made", unit="SOL", decimals=9, listed=("collector",),
                counted=frozenset({"collector"}), direction="in", native=True,
                mints=frozenset(), invokes=None, signed_by=frozenset())
    made.update(changed)
    return Measure(**made)


def transaction(keys, before, after, signers=1, programs=(SYSTEM,), err=None, slot=10,
                loaded=(), tokens_before=(), tokens_after=()):
    """A transaction as the RPC gives it with `encoding: json`: what it named, and every
    balance before and after it."""
    every = list(keys) + list(loaded)
    for program in programs:
        if program not in every:
            keys = list(keys) + [program]
            before, after = list(before) + [1], list(after) + [1]
            every = list(keys) + list(loaded)

    def token(entry):
        at, mint, owner, held = entry
        return {"accountIndex": at, "mint": mint, "owner": owner,
                "uiTokenAmount": {"amount": str(held), "decimals": 6}}

    return {
        "slot": slot, "blockTime": 1_700_000_000 + slot,
        "transaction": {"signatures": ["s"], "message": {
            "accountKeys": list(keys),
            "header": {"numRequiredSignatures": signers},
            "instructions": [{"programIdIndex": every.index(program), "accounts": [], "data": ""}
                             for program in programs]}},
        "meta": {"err": err, "preBalances": list(before), "postBalances": list(after),
                 "loadedAddresses": {"writable": list(loaded), "readonly": []},
                 "preTokenBalances": [token(entry) for entry in tokens_before],
                 "postTokenBalances": [token(entry) for entry in tokens_after]},
    }


# ─── what one transaction counts ─────────────────────────────────────────────

def test_a_gain_in_sol_is_counted_to_the_lamport():
    made = transaction(["payer", "collector"], [5_000_000, 100], [1_995_000, 3_000_100])
    assert collect.amount(made, measure()) == 3_000_000


def test_a_loss_counts_as_nothing_where_gains_are_counted():
    made = transaction(["collector", "elsewhere"], [9_000_000, 0], [1_000_000, 7_995_000])
    assert collect.amount(made, measure()) == 0


def test_a_failed_transaction_counts_as_nothing():
    made = transaction(["payer", "collector"], [5_000_000, 100], [4_995_000, 100],
                       err={"InstructionError": [0, "Custom"]})
    assert collect.amount(made, measure()) == 0


def test_only_a_transaction_signed_by_a_named_wallet_counts():
    by_wallets = measure(signed_by=frozenset({"wallet-1", "wallet-2"}))
    swept = transaction(["wallet-1", "collector"], [2_402_483_759, 50], [9_994_995, 2_392_483_809])
    gift = transaction(["stranger", "collector"], [9_000_000, 50], [3_995_000, 5_000_050])
    assert collect.amount(swept, by_wallets) == 2_392_483_759       # the wallet also paid the fee
    assert collect.amount(gift, by_wallets) == 0


def test_what_the_fee_program_takes_out_of_the_recipients_is_counted_in_sol_and_wrapped_sol():
    pump = measure(counted=frozenset({"recipient-1", "recipient-2"}), direction="out",
                   mints=frozenset({WSOL}), invokes=FEE_PROGRAM)
    swept = transaction(
        ["collector", "recipient-1", "recipient-2", "wsol-of-1", "wsol-of-collector"],
        [1_000_000, 5_654_253_246, 900_000_000, 2_039_280, 2_039_280],
        [6_553_547_206, 701_040, 0, 2_039_280, 2_039_280],
        programs=(FEE_PROGRAM,),
        tokens_before=[(3, WSOL, "recipient-1", 8_385_300_000), (4, WSOL, "collector", 0)],
        tokens_after=[(3, WSOL, "recipient-1", 0), (4, WSOL, "collector", 8_385_300_000)])
    assert collect.amount(swept, pump) == (5_654_253_246 - 701_040) + 900_000_000 + 8_385_300_000
    # the same movement by another program is not a collection
    other = transaction(["collector", "recipient-1"], [1_000_000, 5_000_000], [5_995_000, 0])
    assert collect.amount(other, pump) == 0
    # and what a recipient gains in a collector's transaction is not a loss
    paid = transaction(["collector", "recipient-1"], [9_000_000, 1], [3_995_000, 5_000_001],
                       programs=(FEE_PROGRAM,))
    assert collect.amount(paid, pump) == 0


def test_a_token_account_named_itself_is_counted_and_only_in_its_mint():
    treasury = measure(counted=frozenset({"treasury-usdc"}), native=False,
                       mints=frozenset({USDC}), unit="USDC", decimals=6)
    paid = transaction(["payer", "source", "treasury-usdc"], [5_000_000, 2_039_280, 2_039_280],
                       [4_995_000, 2_039_280, 2_039_280],
                       tokens_before=[(1, USDC, "fund", 900_000_000), (2, USDC, "multisig", 100)],
                       tokens_after=[(1, USDC, "fund", 100_000_000), (2, USDC, "multisig", 800_000_100)])
    assert collect.amount(paid, treasury) == 800_000_000
    wrong_mint = transaction(["payer", "treasury-usdc"], [5_000_000, 1], [4_995_000, 1],
                             tokens_before=[], tokens_after=[(1, WSOL, "multisig", 7)])
    assert collect.amount(wrong_mint, treasury) == 0
    out = transaction(["multisig", "treasury-usdc"], [5_000_000, 1], [4_995_000, 1],
                      tokens_before=[(1, USDC, "multisig", 900)], tokens_after=[(1, USDC, "multisig", 0)])
    assert collect.amount(out, treasury) == 0


def test_an_account_a_transaction_loaded_from_a_table_is_found_by_its_place():
    made = transaction(["payer", SYSTEM], [5_000_000, 1, 100], [1_995_000, 1, 3_000_100],
                       loaded=["collector"])
    assert collect.keys_of(made) == ["payer", SYSTEM, "collector"]
    assert collect.amount(made, measure()) == 3_000_000


def test_a_transaction_that_does_not_state_its_balances_is_refused():
    made = transaction(["payer", "collector"], [5_000_000, 100], [1_995_000, 3_000_100])
    made["meta"]["postBalances"].pop()
    with pytest.raises(CollectError, match="states a balance"):
        collect.amount(made, measure())
    with pytest.raises(CollectError, match="no record"):
        collect.amount({"transaction": made["transaction"], "meta": None}, measure())


# ─── reading an account's transactions ───────────────────────────────────────

class Chain:
    """An RPC that holds one account's transactions, newest first, and answers as Solana's
    does: a page of at most 1,000 signatures before one signature and after another."""

    def __init__(self, transactions, final_slot=None, page=1000):
        self.transactions = sorted(transactions, key=lambda made: -made["slot"])
        self.final_slot = final_slot
        self.page = page
        self.asked = []

    def signature(self, made):
        return made["transaction"]["signatures"][0]

    def post(self, body):
        request = json.loads(body)
        method, params = request["method"], request["params"]
        self.asked.append((method, params))
        if method == "getGenesisHash":
            result = GENESIS
        elif method == "getEpochInfo":
            result = {"absoluteSlot": self.final_slot, "epoch": self.final_slot // SLOTS,
                      "slotIndex": self.final_slot % SLOTS, "slotsInEpoch": SLOTS}
        elif method == "getSignaturesForAddress":
            options = params[1]
            assert options["commitment"] == "finalized"
            names = [self.signature(made) for made in self.transactions]
            rows = self.transactions
            if "before" in options:
                rows = rows[names.index(options["before"]) + 1:]
            if "until" in options:
                rows = rows[:[self.signature(made) for made in rows].index(options["until"])] \
                    if options["until"] in [self.signature(made) for made in rows] else rows
            result = [{"signature": self.signature(made), "slot": made["slot"],
                       "err": made["meta"]["err"], "blockTime": made["blockTime"]}
                      for made in rows[:min(self.page, options["limit"])]]
        elif method == "getTransaction":
            assert params[1]["commitment"] == "finalized"
            result = next((made for made in self.transactions
                           if self.signature(made) == params[0]), None)
        else:
            raise AssertionError(f"the reader asked {method}")
        return json.dumps({"jsonrpc": "2.0", "id": 1, "result": result}).encode()


def paid(number, slot, lamports, signer="stranger", err=None):
    made = transaction([signer, "collector"], [10 ** 10, 100], [10 ** 10 - lamports - 5_000, 100 + lamports],
                       slot=slot, err=err)
    made["transaction"]["signatures"] = [f"sig-{number:05d}"]
    return made


def reader(chain):
    return Rpc(chain, pause_seconds=0, sleep=lambda seconds: None)


def test_a_first_run_reads_back_to_the_floor_and_a_later_run_only_what_is_new(tmp_path, monkeypatch):
    monkeypatch.setattr(collect, "PAGE", 3)
    made = [paid(number, 1_000 + 10 * number, 1_000_000 * (number + 1)) for number in range(8)]
    made.append(paid(99, 1_035, 5, err={"InstructionError": [0, "Custom"]}))
    chain = Chain(made, final_slot=1_100, page=3)
    kept = Kept(tmp_path, measure())
    counted = collect.forward(reader(chain), kept, "collector", 1_100, floor_slot=1_025)
    # slots 1,030 to 1,070 are in: five that counted and one that failed
    assert counted == 5
    assert sorted(row["slot"] for row in kept.rows().values()) == [1_030, 1_040, 1_050, 1_060, 1_070]
    marks = kept.marks()["collector"]
    assert marks == {"through_slot": 1_100, "back_to_slot": 1_025, "newest": "sig-00007",
                     "oldest": "sig-00003"}
    # the failed transaction was never asked for
    assert "sig-00099" not in [params[0] for method, params in chain.asked if method == "getTransaction"]

    chain.transactions = sorted(made + [paid(8, 1_120, 9), paid(9, 1_130, 11), paid(10, 1_300, 13)],
                                key=lambda row: -row["slot"])
    chain.asked = []
    assert collect.forward(reader(chain), kept, "collector", 1_200, floor_slot=1_025) == 2
    # nothing above the final slot it was given, and nothing it had read before
    assert [params[0] for method, params in chain.asked if method == "getTransaction"] == [
        "sig-00008", "sig-00009"]
    assert kept.marks()["collector"]["newest"] == "sig-00009"
    assert kept.marks()["collector"]["through_slot"] == 1_200
    assert kept.marks()["collector"]["back_to_slot"] == 1_025


def test_reading_back_goes_on_from_where_it_stopped_and_ends_at_the_floor(tmp_path, monkeypatch):
    monkeypatch.setattr(collect, "PAGE", 3)
    made = [paid(number, 1_000 + 10 * number, 1_000 + number) for number in range(12)]
    chain = Chain(made, final_slot=1_200, page=3)
    kept = Kept(tmp_path, measure())
    collect.forward(reader(chain), kept, "collector", 1_200, floor_slot=1_095)
    assert sorted(row["slot"] for row in kept.rows().values()) == [1_100, 1_110]

    # a read that stops partway, as when the RPC stops answering
    class Stops(Chain):
        def post(self, body):
            if json.loads(body)["method"] == "getTransaction" and len(
                    [1 for method, _ in self.asked if method == "getTransaction"]) >= 4:
                raise rpc_module._Refused(None, "dropped")
            return super().post(body)

    stopping = Stops(made, final_slot=1_200, page=3)
    with pytest.raises(RpcError):
        collect.back(Rpc(stopping, pause_seconds=0, retries=0, sleep=lambda seconds: None),
                     kept, "collector", floor_slot=1_025)
    after = kept.marks()["collector"]["back_to_slot"]
    assert 1_025 < after < 1_095                       # it kept its place, short of the floor

    collect.back(reader(chain), kept, "collector", floor_slot=1_025)
    assert kept.marks()["collector"]["back_to_slot"] == 1_025
    assert sorted(row["slot"] for row in kept.rows().values()) == [
        1_030, 1_040, 1_050, 1_060, 1_070, 1_080, 1_090, 1_100, 1_110]
    # With the floor below the account's first transaction, every transaction is read, and
    # the account is called read back to the slot after its oldest one only: where a list
    # ends may be where this RPC's history ends.
    collect.back(reader(chain), kept, "collector", floor_slot=10)
    assert kept.marks()["collector"]["back_to_slot"] == 1_001
    assert len(kept.rows()) == 12


def test_an_epoch_has_a_figure_only_when_it_is_wholly_read(tmp_path):
    kept = Kept(tmp_path, measure())
    kept.add([{"signature": "a", "slot": 2 * SLOTS + 5, "time": 1, "amount": 1_500_000_999},
              {"signature": "b", "slot": 3 * SLOTS - 1, "time": 2, "amount": 2_000_000_000},
              {"signature": "c", "slot": 3 * SLOTS, "time": 3, "amount": 7_000_000_000},
              {"signature": "c", "slot": 3 * SLOTS, "time": 3, "amount": 7_000_000_000}])
    assert collect.epochs(kept, SLOTS) == {}                       # nothing is marked as read
    kept.mark("collector", through_slot=4 * SLOTS - 2, back_to_slot=2 * SLOTS)
    made = collect.epochs(kept, SLOTS)
    # epoch 3 is not read to its last slot, so it has no figure. Epoch 2 is exact to the
    # lamport, and its value is rounded down to six decimals
    assert made == {2: {"raw": 3_500_000_999, "value": 3_500_000, "transactions": 2}}
    kept.mark("collector", through_slot=4 * SLOTS - 1)
    assert collect.epochs(kept, SLOTS)[3] == {"raw": 7_000_000_000, "value": 7_000_000,
                                              "transactions": 1}
    kept.mark("collector", back_to_slot=2 * SLOTS + 1)
    assert sorted(collect.epochs(kept, SLOTS)) == [3]


def test_a_measure_with_two_accounts_waits_for_both(tmp_path):
    two = measure(listed=("one", "two"), counted=frozenset({"one", "two"}))
    kept = Kept(tmp_path, two)
    kept.mark("one", through_slot=5 * SLOTS, back_to_slot=0)
    assert collect.epochs(kept, SLOTS) == {}
    kept.mark("two", through_slot=3 * SLOTS - 1, back_to_slot=SLOTS)
    assert sorted(collect.epochs(kept, SLOTS)) == [1, 2]


def test_a_transaction_the_rpc_no_longer_keeps_stops_the_read(tmp_path):
    made = [paid(1, 1_010, 5), paid(2, 1_020, 6)]
    chain = Chain(made, final_slot=1_100)
    chain.transactions[1]["transaction"]["signatures"] = ["sig-gone"]
    original = chain.post

    def post(body):
        request = json.loads(body)
        if request["method"] == "getTransaction" and request["params"][0] == "sig-gone":
            return json.dumps({"jsonrpc": "2.0", "id": 1, "result": None}).encode()
        return original(body)

    chain.post = post
    kept = Kept(tmp_path, measure())
    with pytest.raises(CollectError, match="no longer keeps"):
        collect.forward(reader(chain), kept, "collector", 1_100, floor_slot=0)
    assert kept.marks() == {}                                      # nothing is marked as read


def test_one_run_reads_every_measure_and_refuses_another_chain(tmp_path):
    def only_one(document):
        measures = document["collected"]["measures"]
        document["collected"]["measures"] = {"axiom_sol": measures["axiom_sol"]}
        # Drop cards tied to removed collected measures so the fixture stays valid
        document["cards"] = [c for c in document["cards"]
                             if c["measure"] not in ("raydium_usdc", "jupiter_jup")]
        document["binary"]["listed"] = [c for c in document["binary"]["listed"]
                                        if c not in ("RAY-USDC-7E", "JUP-BUYBACK-7E")]
        for k in ("RAY-USDC-IDX", "JUP-BUYBACK-IDX"):
            document["onchain"]["indices"].pop(k, None)

    cards = cards_with(only_one)
    axiom = collect.measures(cards)["axiom_sol"]
    wallet = sorted(axiom.signed_by)[0]
    collector = axiom.listed[0]
    made = []
    for number in range(3):
        swept = transaction([wallet, collector], [3_000_000_000, 100],
                            [9_994_995, 100 + 2_990_000_005], slot=1099 * SLOTS + 100 + number)
        swept["transaction"]["signatures"] = [f"sweep-{number}"]
        made.append(swept)
    chain = Chain(made, final_slot=1100 * SLOTS + 50)
    lines = collect.take(reader(chain), tmp_path, cards, floor_epoch=1099)
    assert lines == ["axiom_sol: 3 more transactions counted, 3 kept"]
    # the list ended at the account's first transaction, above the floor: the epoch it is
    # in is not called read
    assert collect.epochs(Kept(tmp_path, axiom), SLOTS) == {}
    older = transaction([wallet, collector], [3_000_000_000, 100], [9_994_995, 2_990_000_105],
                        slot=1098 * SLOTS + 7)
    older["transaction"]["signatures"] = ["sweep-older"]
    chain = Chain(made + [older], final_slot=1100 * SLOTS + 50)
    assert collect.take(reader(chain), tmp_path / "again", cards, floor_epoch=1099) == [
        "axiom_sol: 3 more transactions counted, 3 kept"]
    figures = collect.epochs(Kept(tmp_path / "again", axiom), SLOTS)
    assert figures == {1099: {"raw": 3 * 2_990_000_005, "value": 8_970_000_015 // 1000,
                              "transactions": 3}}
    assert {method for method, _ in chain.asked} <= READ_METHODS

    elsewhere = Chain(made, final_slot=5)
    elsewhere_post = elsewhere.post
    elsewhere.post = lambda body: (json.dumps({"jsonrpc": "2.0", "id": 1, "result": "another"}).encode()
                                   if json.loads(body)["method"] == "getGenesisHash"
                                   else elsewhere_post(body))
    with pytest.raises(RpcError, match="not the chain"):
        collect.take(reader(elsewhere), tmp_path / "other", cards, floor_epoch=0)


# ─── the cards ───────────────────────────────────────────────────────────────

def test_the_cards_name_four_measures_and_each_counts_something():
    made = collect.measures(cards_with())
    assert {"axiom_sol", "jupiter_jup", "pump_sol", "raydium_usdc"} <= set(made) and len(made) == 25
    assert made["pump_sol"].direction == "out" and made["pump_sol"].invokes == FEE_PROGRAM
    assert len(made["pump_sol"].counted) == 8 and made["pump_sol"].mints == {WSOL}
    assert len(made["axiom_sol"].signed_by) == 20 and made["axiom_sol"].native
    assert made["raydium_usdc"].mints == {USDC} and not made["raydium_usdc"].native
    assert made["raydium_usdc"].decimals == 6 and made["pump_sol"].decimals == 9
    for one in made.values():
        assert set(one.listed) and one.counted


def test_the_measures_change_no_live_cards_hash():
    def without(document):
        del document["collected"]
        document["cards"] = [c for c in document["cards"]
                             if c["measure"] in ("burn", "tips", "apy")]
        document["binary"]["listed"] = [c for c in document["binary"]["listed"]
                                        if c not in ("RAY-USDC-7E", "JUP-BUYBACK-7E")]
        for k in ("RAY-USDC-IDX", "JUP-BUYBACK-IDX"):
            document["onchain"]["indices"].pop(k, None)

    with_them, bare = cards_with(), cards_with(without)
    for card in bare.cards:
        assert with_them.hash_of(card.id) == bare.hash_of(card.id)
    assert collect.measures(bare) == {}


@pytest.mark.parametrize("change, said", [
    (lambda m: m.update(direction="both"), "direction is in or out"),
    (lambda m: m.update(mints=["DOGE"]), "no mint is called DOGE"),
    (lambda m: m.update(listed=[]), "an account to read"),
    (lambda m: m.update(native=False, mints=[]), "neither SOL nor a token"),
    (lambda m: m.update(decimals=40), "decimals"),
    (lambda m: m.update(counted=["a", "a"]), "twice"),
])
def test_a_measure_the_reader_would_have_to_guess_at_is_refused(change, said):
    def edit(document):
        change(document["collected"]["measures"]["pump_sol"])

    with pytest.raises(CardError, match=said):
        collect.measures(cards_with(edit))


# ─── a measure in the index, and a market that waits for its collar ──────────

def with_a_market_on_axiom(status="proposed"):
    def change(document):
        document["cards"].append({
            "id": "AXIOM-SOL-PERP", "version": 1, "kind": "perp",
            "title": "SOL collected by Axiom", "unit": "SOL an epoch", "measure": "axiom_sol",
            "summary": "What Axiom's fee wallets send to their collector in an epoch.",
            "formula": "The sum of what the collector gains in each such transaction.",
            "missing": "An epoch that is not wholly read has no observation.",
            "replay": "Read the collector's transactions again and add them up.",
            "collar": {"floor": "0", "cap": "40000", "status": status}})

    return cards_with(change)


def test_a_wholly_read_epoch_becomes_an_observation_and_its_input_names_every_transaction(tmp_path):
    from zkpi import observe

    cards = with_a_market_on_axiom()
    axiom = collect.measures(cards)["axiom_sol"]
    kept = Kept(tmp_path, axiom)
    rows = [{"signature": "b", "slot": 1099 * SLOTS + 9, "time": 1, "amount": 2_500_000_000},
            {"signature": "a", "slot": 1099 * SLOTS + 4, "time": 1, "amount": 1_500_000_999},
            {"signature": "c", "slot": 1100 * SLOTS + 1, "time": 1, "amount": 9}]
    kept.add(rows)
    kept.mark(axiom.listed[0], through_slot=1100 * SLOTS + 5, back_to_slot=1099 * SLOTS)
    made = observe.collected(tmp_path, cards)
    assert sorted(made) == ["axiom_sol"] and sorted(made["axiom_sol"]) == [1099]
    seen = made["axiom_sol"][1099]
    assert seen.value == 4_000_000 and seen.source == "chain"      # 4.000000999 SOL, rounded down
    # another amount in one transaction is another input
    again = tmp_path / "again"
    other = Kept(again, axiom)
    other.add([dict(rows[0], amount=2_500_000_001), rows[1], rows[2]])
    other.mark(axiom.listed[0], through_slot=1100 * SLOTS + 5, back_to_slot=1099 * SLOTS)
    assert observe.collected(again, cards)["axiom_sol"][1099].inputs != seen.inputs
    assert observe.collected(None, cards) == {}

    # and the index of a card on that measure is made from it
    from zkpi import index, replay
    from zkpi.store import Store
    from tests.zkpi_support import RECORDED
    doc = replay.rebuild(Store(RECORDED), None, cards, tmp_path)
    assert index.latest(doc, "AXIOM-SOL-PERP") == {
        "epoch": 1099, "observation": "4", "average": "4", "index": "4",
        "source": "chain", "inputs": list(seen.inputs)}
    assert doc["indices"]["AXIOM-SOL-PERP"]["collar_status"] == "proposed"


def test_a_market_whose_collar_is_not_approved_is_published_and_never_priced():
    from zkpi import index
    from zkpi.fair import price_file
    from zkpi.observe import Observation

    def seen(values, first=1097):
        return {epoch: Observation(epoch, value, "chain", ("in",))
                for epoch, value in enumerate(values, first)}

    calibration = {"markets": {
        "SOL-REV-PERP": {"move": "11.022502", "roll": {"rule": "none"}},
        "JITO-MEV-PERP": {"move": "56.902942", "roll": {"rule": "none"}},
        "SOL-APY-PERP": {"move": "0.006674", "roll": {"rule": "persistence"}},
        "AXIOM-SOL-PERP": {"move": "200", "roll": {"rule": "none"}}}}
    observations = {"burn": seen([400_000_000, 440_000_000, 430_000_000]),
                    "tips": seen([1_300_000_000, 1_500_000_000, 1_400_000_000]),
                    "apy": seen([5_000_000, 5_100_000, 5_050_000]),
                    # the new measure has one epoch, and it is an older one
                    "axiom_sol": seen([4_100_000_000], first=1097)}
    waiting = with_a_market_on_axiom("proposed")
    made = price_file(index.document(observations, waiting), calibration, waiting, "0" * 64)
    assert [row["target"] for row in made["rows"]] == ["SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP"]
    assert made["epoch"] == 1099                       # it does not hold the others back
    assert {"target": "AXIOM-SOL-PERP", "why": "its collar is not approved"} in made["unpriced"]

    approved = with_a_market_on_axiom("approved")
    observations["axiom_sol"] = seen([4_100_000_000, 4_300_000_000, 4_200_000_000])
    made = price_file(index.document(observations, approved), calibration, approved, "0" * 64)
    assert "AXIOM-SOL-PERP" in [row["target"] for row in made["rows"]]


# ─── a measure calibrated on its own history ─────────────────────────────────

def test_a_measure_is_calibrated_on_its_own_epochs_once_it_has_nine_in_a_row():
    from zkpi import calibrate
    from zkpi.observe import Observation

    def seen(values, first=1090):
        return {epoch: Observation(epoch, value, "chain", ("in",))
                for epoch, value in enumerate(values, first)}

    live = {"burn": seen([400_000_000 + 7_000_000 * (n % 5) for n in range(40)], 1060),
            "tips": seen([1_300_000_000 + 30_000_000 * (n % 7) for n in range(40)], 1060),
            "apy": seen([5_000_000 + 9_000 * (n % 4) for n in range(40)], 1060)}
    cards = cards_with()
    few = calibrate.calibrate({**live, "axiom_sol": seen([4_000_000_000] * 8)}, cards, 1060, 1064)
    assert few["measures"]["axiom_sol"] == {"waiting": {"epochs": 8, "needed": 9}}
    assert sorted(few["markets"]) == ["JITO-MEV-PERP", "SOL-APY-PERP", "SOL-REV-PERP"]

    values = [3_900_000_000, 5_300_000_000, 5_500_000_000, 4_800_000_000, 4_500_000_000,
              3_900_000_000, 3_600_000_000, 4_100_000_000, 4_400_000_000]
    made = calibrate.calibrate({**live, "axiom_sol": seen(values)}, cards, 1060, 1064)
    axiom = made["measures"]["axiom_sol"]
    assert axiom["history"] == {"first_epoch": 1090, "last_epoch": 1098, "epochs": 9,
                                "sources": ["chain"]}
    assert axiom["regime"] == {"first_epoch": 1090, "steps": 8}
    low, high = float(axiom["range"]["low"]), float(axiom["range"]["high"])
    assert float(axiom["collar"]["floor"]) <= low < high <= float(axiom["collar"]["cap"])
    assert "`axiom_sol` has no card." in calibrate.markdown(made, cards)
    # an epoch missing in the middle is not a history to measure a step on
    holed = seen(values)
    del holed[1094]
    assert "waiting" in calibrate.calibrate({**live, "axiom_sol": holed}, cards, 1060, 1064)[
        "measures"]["axiom_sol"]

    # with a card, the market itself is calibrated or waits, and its collar is compared
    carded = with_a_market_on_axiom()
    made = calibrate.calibrate({**live, "axiom_sol": seen(values)}, carded, 1060, 1064)
    assert "AXIOM-SOL-PERP" in made["markets"] and "axiom_sol" not in made["measures"]
    assert any(line.startswith("AXIOM-SOL-PERP: the card says")
               for line in calibrate.card_differences(made, carded))
    waits = calibrate.calibrate({**live, "axiom_sol": seen(values[:4])}, carded, 1060, 1064)
    assert waits["waiting"] == {"AXIOM-SOL-PERP": {"epochs": 4, "needed": 9}}
    assert calibrate.card_differences(waits, carded) == [
        line for line in calibrate.card_differences(waits, carded) if "AXIOM" not in line]
    assert "AXIOM-SOL-PERP waits: 4 whole epochs of 9." in calibrate.markdown(waits, carded)
