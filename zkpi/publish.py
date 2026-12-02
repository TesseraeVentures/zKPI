"""The page's copy of the zKPI indices: one file a browser reads.

`python -m zkpi publish --public DIR` writes `DIR/zkpi.json` from the published indices, the
price file, the file for the chain services and the cards. Every figure in it is one of
those files' figures, a value measured from Solana or a setting of a card, or a score of the
house's price rule measured on those same published observations (`zkpi.binary.measure`).

Every contract card is in it, with whether it is listed or proposed, its contracts with
their levels and times, and how its price rule did on the index's history. No price of a
contract is in it: a price is the quote service's to give, from the chain, and a proposed
card has none.

It writes `DIR/markets.json` beside it: the list the perp terminal (`site/perps`) names its
markets from, with each index's card as the rows of "About this market". The terminal is
given no price file, so it draws the chain's prices and nothing of a model.

And `DIR/options.json`, for the options page (`site/zkpi/options`): every card of options,
whether it is listed or proposed, its chains with their strikes and times, and how its price
rule did on the index's history (`zkpi.option.measure`). No price of an option is in it.

It is for a test on Solana devnet with test tokens that are worth nothing. Nothing here
holds a key or sends a transaction.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any

from zkpi import binary, history, option
from zkpi.cards import Cards
from zkpi.units import decimal, millionths

# how many epochs of each index's history the page is given
HISTORY = 90
PROSE = ("summary", "formula", "includes", "excludes", "window", "level", "strike", "missing",
         "replay")


# the readings each measure is worked out from, by their names in the cards file
READS = {"burn": ("supply",), "tips": ("tips",),
         "apy": ("epoch_rewards", "stake_history", "clock", "tips")}


def _reads(cards: Cards, measure: str) -> list[str]:
    """Where a measure's inputs are read on the chain, one line for each reading."""
    if measure in READS:
        lines = []
        for name in READS[measure]:
            reading = cards.readings[name]
            if "method" in reading:
                lines.append(f"{reading['method']}, at {reading['commitment']} commitment")
            elif "account" in reading:
                lines.append(f"The account {reading['account']}")
            else:
                lines.append(f"Every account of the program {reading['program']}")
        return lines
    counted = (cards.collected.get("measures") or {}).get(measure)
    if not counted:
        raise KeyError(measure)
    lines = [f"Every transaction of {account}" for account in counted["listed"]]
    if counted.get("invokes"):
        lines.append(f"Filtered to transactions invoking {counted['invokes']}")
    if counted.get("signed_by"):
        signers = ", ".join(counted["signed_by"])
        lines.append(f"Signed by {signers}")
    return lines


def _card(cards: Cards, card_id: str) -> dict[str, Any]:
    card = cards.card(card_id)
    # a card's words as a person reads them: on one line, without the marks that set a name
    # in code type in the cards' own document
    words = {key: " ".join(str(card.raw[key]).replace("`", "").split())
             for key in PROSE if key in card.raw}
    return {"id": card.id, "version": card.version, "sha256": cards.hash_of(card_id),
            "title": card.title, "unit": card.unit, "kind": card.kind, "measure": card.measure,
            "reads": _reads(cards, card.measure), "read_from": cards.chain["name"],
            "rounding": f"{int(cards.index['decimals'])} decimals, rounded down",
            **words}


def _contracts(rule: binary.Settings, published: dict[str, Any],
               onchain: dict[str, Any] | None, cards: Cards) -> dict[str, Any]:
    """One contract card for the page: the card, whether it is listed or proposed, the
    contracts the chain services are given of it, and how its price rule did on the
    published history of its index. No price is here."""
    index = cards.card(rule.index)
    rows = published["indices"].get(rule.index, {}).get("rows", [])
    values = {row["epoch"]: millionths(row["observation"])
              for row in rows
              if row["observation"] is not None}
    priced = binary.cases(values, rule)
    named = []
    if onchain is not None:
        for contract in onchain["binaries"] + onchain.get("ranges", []):
            if contract["card"] != rule.card:
                continue
            # a file written before a range existed gives an over and under's level alone
            levels = contract.get("levels")
            if levels is None and contract.get("level") is not None:
                levels = [contract["level"]]
            named.append({
                "card": contract["card"], "index": contract["index"],
                "first_epoch": contract["first_epoch"], "last_epoch": contract["last_epoch"],
                "levels": None if levels is None else [decimal(level) for level in levels],
                "settles_on": contract["settles_on"], "closes_at": contract["closes_at"],
                "times_out_at": contract["times_out_at"]})
    return {
        "card": _card(cards, rule.card),
        "kind": rule.kind,
        "sides": list(rule.sides),
        "status": "listed" if rule.listed else "proposed",
        "sums": {"id": index.id, "title": index.title, "unit": index.unit},
        "measured": binary.summary(binary.measure(priced, rule)) if priced else None,
        "contracts": named,
    }


def page(published: dict[str, Any], prices: dict[str, Any], onchain: dict[str, Any] | None,
         cards: Cards) -> dict[str, Any]:
    """The page's document."""
    by_market = {row["market"]: row for row in prices["rows"]}
    markets = []
    for card in cards.perps():
        made = published["indices"][card.id]
        if made["card_sha256"] != cards.hash_of(card.id):
            raise ValueError(f"{card.id}: the indices were made under another card")
        rows = made["rows"]
        newest = next((row for row in reversed(rows) if row["observation"] is not None), None)
        priced = by_market.get(card.id)
        markets.append({
            "card": _card(cards, card.id),
            "collar": {"floor": made["floor"], "cap": made["cap"],
                       "status": made["collar_status"]},
            "epoch": rows[-1]["epoch"] if rows else None,
            "index": rows[-1]["index"] if rows else None,
            "average": rows[-1]["average"] if rows else None,
            "observation": None if newest is None else newest["observation"],
            "observed_epoch": None if newest is None else newest["epoch"],
            "source": None if newest is None else newest["source"],
            "inputs": [] if newest is None else list(newest["inputs"]),
            "margin_move": None if priced is None else priced["margin_move"],
            "roll_per_step": None if priced is None else priced["roll_per_day"],
            "history": [{"epoch": row["epoch"], "index": row["index"],
                         "observation": row["observation"], "source": row["source"]}
                        for row in rows[-HISTORY:]],
        })
    contracts = []
    for rule in binary.rules(cards):
        if cards.card(rule.index).kind == "protocol":
            rows = published["indices"].get(rule.index, {}).get("rows", [])
            has_rows = any(row["observation"] is not None for row in rows)
            has_live = onchain is not None and any(
                c["card"] == rule.card for c in onchain["binaries"] + onchain.get("ranges", []))
            if not has_rows and not has_live:
                continue
        contracts.append(_contracts(rule, published, onchain, cards))
    uses_history = any(row["source"] == history.SOURCE
                       for market in markets for row in market["history"])
    return {
        "what": "zKPI indices, for a test on Solana devnet with test tokens worth nothing",
        "read_from": published["read_from"],
        "epoch": prices["epoch"],
        "code_sha256": published["code_sha256"],
        "index_steps": int(cards.index["ema_steps"]),
        "credits": ([{"name": history.CREDIT, "licence": history.LICENCE}]
                    if uses_history else []),
        "markets": markets,
        "contracts": contracts,
        "written_at": None if onchain is None else onchain["written_at"],
    }


def _chains(rule: option.Settings, published: dict[str, Any],
            onchain: dict[str, Any] | None, cards: Cards) -> dict[str, Any]:
    """One card of options for the page: the card, whether it is listed or proposed, its
    chains as the chain services are given them, and how its price rule did on the published
    history of its index. No price is here."""
    index = cards.card(rule.index)
    rows = published["indices"].get(rule.index, {}).get("rows", [])
    values = {row["epoch"]: millionths(row["observation"])
              for row in rows
              if row["observation"] is not None}
    priced = option.cases(values, rule)
    chains = []
    for chain in ([] if onchain is None else onchain.get("option_chains", [])):
        if chain["card"] != rule.card:
            continue
        named = [made for made in onchain.get("options", [])
                 if (made["card"], made["last_epoch"], made["weeks"]) == (
                     rule.card, chain["last_epoch"], chain["weeks"])]
        chains.append({
            "weeks": chain["weeks"], "name": option.expiry_name(chain["weeks"]),
            "index": chain["index"], "first_epoch": chain["first_epoch"],
            "last_epoch": chain["last_epoch"], "epochs": chain["epochs"],
            "strike_epoch": chain["strike_epoch"],
            "settles_on": chain["settles_on"], "closes_at": chain["closes_at"],
            "times_out_at": chain["times_out_at"],
            "step": None if chain["step"] is None else decimal(chain["step"]),
            "strikes": (None if chain["strikes"] is None
                        else [decimal(strike) for strike in chain["strikes"]]),
            "options": [{
                "number": made["number"], "option": made["option"],
                "position": made["position"], "strike": decimal(made["strike"]),
                "levels": [decimal(level) for level in made["levels"]], "side": made["side"],
            } for made in named],
        })
    return {
        "card": _card(cards, rule.card),
        "status": "listed" if rule.listed else "proposed",
        "sums": {"id": index.id, "title": index.title, "unit": index.unit},
        "terms": {"strikes": rule.strikes, "cap_steps": rule.cap_steps, "epochs": rule.epochs},
        "measured": option.summary(option.measure(priced, rule)) if priced else None,
        "chains": chains,
    }


def options(published: dict[str, Any], onchain: dict[str, Any] | None, cards: Cards
            ) -> dict[str, Any]:
    """The options page's document: every card of options with its chains."""
    rules = option.rules(cards)
    # the measured figures are made from each index's whole history, kept history included
    uses_history = any(row["source"] == history.SOURCE for rule in rules
                       for row in published["indices"][rule.index]["rows"])
    return {
        "what": "zKPI options, for a test on Solana devnet with test tokens worth nothing",
        "read_from": published["read_from"],
        "written_at": None if onchain is None else onchain["written_at"],
        "credits": ([{"name": history.CREDIT, "licence": history.LICENCE}]
                    if uses_history else []),
        "cards": [_chains(rule, published, onchain, cards) for rule in rules],
    }


# a card's words as the rows the terminal shows under "About this market"
FACTS = (("summary", "What is measured"), ("formula", "How it is worked out"),
         ("includes", "What is in it"), ("excludes", "What is not"),
         ("missing", "A missing input"), ("replay", "To check it"))


def catalogue(made: dict[str, Any]) -> dict[str, Any]:
    """The terminal's list of markets, from the page's document."""
    markets = []
    for market in made["markets"]:
        card, collar = market["card"], market["collar"]
        facts = [{"label": label, "text": card[key]} for key, label in FACTS if key in card]
        held = "" if collar["status"] == "approved" else f" The collar is {collar['status']}."
        facts.insert(2, {
            "label": "The index",
            "text": (f"An average over {made['index_steps']} steps of one observation an epoch, "
                     f"held between {collar['floor']} and {collar['cap']} {card['unit']}.{held}")})
        facts.append({
            "label": "What sets the price",
            "text": ("The house's fair value is the index, and it quotes around it. No "
                     "observation settles a position: it is valued at the mark.")})
        markets.append({"id": card["id"], "place": card["title"], "region": made["read_from"],
                        "measure_name": "Index", "facts": facts})
    return {"what": made["what"], "markets": markets}


def _write(out: Path, document: dict[str, Any]) -> None:
    partial = out.with_name(f"{out.name}.{os.getpid()}.part")
    partial.write_bytes((json.dumps(document, sort_keys=True, separators=(",", ":"))
                         + "\n").encode())
    # a page's file is for anyone to read, whatever the job's umask
    os.chmod(partial, 0o644)
    os.replace(partial, out)
    print(f"wrote {out}")


def run(cards: Cards, reports: Path, public: Path, collected: Path | None = None) -> int:
    from zkpi import protocols as protocol_markets

    needed = {"index.json": "`python -m zkpi index`", "fair_values.json": "`python -m zkpi fair`"}
    for name, what in needed.items():
        if not (reports / name).exists():
            print(f"zkpi publish: {reports / name} is not there: run {what} first")
            return 1
    onchain = reports / "onchain.json"
    try:
        indices = json.loads((reports / "index.json").read_bytes())
        services = json.loads(onchain.read_bytes()) if onchain.exists() else None
        made = page(indices, json.loads((reports / "fair_values.json").read_bytes()), services,
                    cards)
        chains = options(indices, services, cards)
        proto_doc = protocol_markets.document(collected, cards)
    except (ValueError, KeyError) as error:
        # a file the page cannot be made from, or settings the price rule cannot work from
        print(f"zkpi publish: {error}")
        return 1
    public.mkdir(parents=True, exist_ok=True)
    _write(public / "zkpi.json", made)
    cat = catalogue(made)
    from zkpi import day1
    if day1.DEFAULT_CONFIG.exists() and day1.DEFAULT_READINGS.exists():
        spec = day1.load_spec()
        readings_doc = json.loads(day1.DEFAULT_READINGS.read_bytes())
        board = day1.build_board(spec, readings_doc, cards)
        _write(public / "day1_markets.json", board)
        _write(public / "market_feed.json", day1.market_feed(board, spec))
        seen_ids = {entry["id"] for entry in cat["markets"]}
        for m in board.get("markets") or []:
            if (m.get("linked_card") and m["linked_card"] in seen_ids) or m["id"] in seen_ids:
                continue
            collar = m.get("collar") or {}
            cat["markets"].append({
                "id": m["id"],
                "place": m["title"],
                "region": made["read_from"],
                "measure_name": "Index",
                "facts": [
                    {"label": "What is measured", "text": m.get("thesis") or m["title"]},
                    {"label": "How it is worked out", "text": m.get("formula") or ""},
                    {
                        "label": "The index",
                        "text": (
                            f"An average over {made['index_steps']} steps of one observation an epoch, "
                            f"held between {collar.get('floor')} and {collar.get('cap')} {m.get('unit')}."
                        ),
                    },
                    {"label": "To check it", "text": m.get("replay_command") or ""},
                    {
                        "label": "What sets the price",
                        "text": "The house's fair value is the index, and it quotes around it. No observation settles a position: it is valued at the mark.",
                    },
                ],
            })
            seen_ids.add(m["id"])
    _write(public / "markets.json", cat)
    _write(public / "options.json", chains)
    _write(public / "protocols.json", proto_doc)
    return 0
