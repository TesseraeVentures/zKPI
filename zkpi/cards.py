"""The methodology cards: `configs/zkpi/cards.yaml`, read and checked.

A card says what an index is, where each input is read, the formula, the unit and the
rounding. Its hash goes into every value published under it, so a value names the card it
was made by.
"""

from __future__ import annotations

import hashlib
import json
import os
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import yaml

from zkpi.units import millionths

DEFAULT = Path(__file__).resolve().parent.parent / "configs" / "zkpi" / "cards.yaml"
KINDS = ("perp", "protocol", "binary", "options")
INDEX_KINDS = ("perp", "protocol")
MEASURES = ("burn", "tips", "apy")
QUOTING = ("risk_aversion", "fill_decay", "arrival", "min_half_spread_moves", "max_inventory",
           "convex_inventory", "slot_cap", "surge")
PROSE = ("summary", "formula", "missing", "replay")
# what the `binary` section may set for one card apart from its settings for all of them
BINARY_BY_CARD = ("min_samples", "half_spread", "least_price", "observation_lag_seconds",
                  "least_open_seconds", "timeout_epochs")
# the most contracts one index and one last epoch can hold of one kind: a contract's number
# on the chain is one byte
NUMBERS = 256


class CardError(ValueError):
    """The cards file says something the reader or the index cannot work from."""


@dataclass(frozen=True)
class Collar:
    floor: int
    cap: int
    status: str

    def hold(self, value: int) -> int:
        """A value held inside the collar."""
        return max(self.floor, min(self.cap, value))


@dataclass(frozen=True)
class Chain:
    """What a card of options says of its chains, apart from its words."""
    strikes: int                           # how many strikes a chain has, the middle one at the money
    cap_steps: int                         # how many strike steps beyond its strike an option is capped
    expiries: tuple[tuple[int, int], ...]  # each expiry: Fridays ahead, and how many epochs
                                           # before a chain's last epoch its strikes are set


@dataclass(frozen=True)
class Card:
    id: str
    version: int
    kind: str
    title: str
    unit: str
    measure: str
    collar: Collar | None
    window_epochs: int | None
    raw: dict[str, Any]
    # how many levels a contract of the card has: one for an over and under, two for a range
    # of three sides. Nothing for a perp
    levels: int | None = None
    # a card of options: its chains. Nothing for any other card
    option: Chain | None = None

    def sha256(self, shared: dict[str, Any]) -> str:
        """The hash of the card and of the rules it shares with the others: the chain, the
        index's step and the readings. A change to any of them is a new hash."""
        body = json.dumps({"card": self.raw, "shared": shared}, sort_keys=True,
                          separators=(",", ":"), ensure_ascii=True)
        return hashlib.sha256(body.encode()).hexdigest()


@dataclass(frozen=True)
class Cards:
    version: int
    chain: dict[str, Any]
    index: dict[str, Any]
    readings: dict[str, Any]
    quoting: dict[str, float]
    margin: dict[str, Any]
    cards: tuple[Card, ...]
    # the settings of the contracts' prices and which cards may be listed, and each index's
    # number on the chain. They are settings of the services and not of a card: no card's
    # hash covers them
    binary: dict[str, Any] = field(default_factory=dict)
    onchain: dict[str, Any] = field(default_factory=dict)
    # what a protocol collects, counted from every transaction of an account
    # (`zkpi.collect`). A setting of the reader too
    collected: dict[str, Any] = field(default_factory=dict)
    # the settings of the options' prices. Settings of the services too
    option: dict[str, Any] = field(default_factory=dict)

    @property
    def slots_in_epoch(self) -> int:
        return int(self.chain["slots_in_epoch"])

    @property
    def shared(self) -> dict[str, Any]:
        return {"chain": self.chain, "index": self.index, "readings": self.readings}

    def card(self, card_id: str) -> Card:
        for card in self.cards:
            if card.id == card_id:
                return card
        raise CardError(f"no card is called {card_id}")

    def perps(self) -> tuple[Card, ...]:
        return tuple(card for card in self.cards if card.kind == "perp")

    def protocols(self) -> tuple[Card, ...]:
        """Protocol revenue index cards: exact L1 collection indices for fully backed contracts."""
        return tuple(card for card in self.cards if card.kind == "protocol")

    def indices(self) -> tuple[Card, ...]:
        """Every index card: perps and protocol revenue indices."""
        return tuple(card for card in self.cards if card.kind in INDEX_KINDS)

    def binaries(self) -> tuple[Card, ...]:
        """The contract cards: an over and under, or a range of three."""
        return tuple(card for card in self.cards if card.kind == "binary")

    def options(self) -> tuple[Card, ...]:
        """The cards of options: each a chain of capped calls and puts on an index's measure."""
        return tuple(card for card in self.cards if card.kind == "options")

    def index_of(self, card_id: str) -> Card:
        """The index card whose observations a contract card sums: the one of its measure."""
        measure = self.card(card_id).measure
        for card in self.indices():
            if card.measure == measure:
                return card
        raise CardError(f"{card_id}: no index measures the {measure}")

    def listed(self, card_id: str) -> bool:
        """Whether a contract card, or a card of options, may be listed and quoted on chain.
        One that may not is proposed."""
        return card_id in (self.binary.get("listed") or ())

    def hash_of(self, card_id: str) -> str:
        return self.card(card_id).sha256(self.shared)

    def alpha(self) -> tuple[int, int]:
        """The average's weight on a new value, as a fraction: 2 / (steps + 1)."""
        return 2, int(self.index["ema_steps"]) + 1


def _whole(section: dict[str, Any], key: str, where: str, least: int = 0) -> int:
    value = section.get(key)
    if isinstance(value, bool) or not isinstance(value, int) or value < least:
        raise CardError(f"{where}: {key} must be a whole number of at least {least}")
    return value


def _collar(raw: Any, where: str) -> Collar:
    if not isinstance(raw, dict):
        raise CardError(f"{where}: a perp needs a collar")
    try:
        floor, cap = millionths(str(raw["floor"])), millionths(str(raw["cap"]))
    except (KeyError, ValueError) as error:
        raise CardError(f"{where}: its collar is not two numbers ({error})") from error
    if not 0 <= floor < cap:
        raise CardError(f"{where}: the floor must be at least zero and below the cap")
    status = raw.get("status")
    if status not in ("proposed", "approved"):
        raise CardError(f"{where}: a collar is proposed or approved")
    return Collar(floor, cap, status)


def _chain(raw: dict[str, Any], where: str, window: int) -> Chain:
    """What a card of options says of its chains, checked."""
    strikes = _whole(raw, "strikes", where, 1)
    if strikes % 2 == 0:
        raise CardError(f"{where}: a chain has an odd number of strikes, the middle one at the money")
    cap_steps = _whole(raw, "cap_steps", where, 1)
    given = raw.get("expiries")
    if not isinstance(given, list) or not given:
        raise CardError(f"{where}: `expiries` is a list of expiries, one at least")
    expiries = []
    for expiry in given:
        if not isinstance(expiry, dict) or set(expiry) != {"weeks", "lead_epochs"}:
            raise CardError(f"{where}: an expiry is `weeks` and `lead_epochs`")
        expiries.append((_whole(expiry, "weeks", where), _whole(expiry, "lead_epochs", where, window)))
    if any(first[0] >= second[0] or first[1] > second[1]
           for first, second in zip(expiries, expiries[1:])):
        raise CardError(f"{where}: its expiries are in order, each further off than the one before")
    if len(expiries) * strikes * 2 > NUMBERS:
        raise CardError(f"{where}: its chains would need more than {NUMBERS} numbers")
    return Chain(strikes, cap_steps, tuple(expiries))


def parse(document: Any) -> Cards:
    """The cards from the parsed file. Refuses anything the code would have to guess at."""
    if not isinstance(document, dict):
        raise CardError("the cards file is not a mapping")
    for section in ("chain", "index", "readings", "quoting", "margin"):
        if not isinstance(document.get(section), dict):
            raise CardError(f"the cards file has no `{section}`")
    version = _whole(document, "version", "the cards file", 1)
    chain, index, readings = document["chain"], document["index"], document["readings"]
    if not isinstance(chain.get("genesis"), str) or not chain["genesis"]:
        raise CardError("chain: no genesis hash")
    _whole(chain, "slots_in_epoch", "chain", 1)
    _whole(index, "ema_steps", "index", 1)
    _whole(index, "seconds_in_year", "index", 1)
    if index.get("decimals") != 6:
        raise CardError("index: values are held to six decimals")
    for name in ("supply", "clock", "epoch_rewards", "stake_history", "tips"):
        if not isinstance(readings.get(name), dict):
            raise CardError(f"readings: no `{name}`")
    slots = chain["slots_in_epoch"]
    supply = readings["supply"]
    start = _whole(supply, "from_slot_index", "readings.supply")
    span = _whole(supply, "min_span_slots", "readings.supply", 1)
    if start + span > slots:
        raise CardError("readings.supply: no two readings could be that far apart in an epoch")
    if _whole(readings["epoch_rewards"], "from_slot_index", "readings.epoch_rewards") >= slots:
        raise CardError("readings.epoch_rewards: from_slot_index is past the epoch's end")
    tips = readings["tips"]
    if _whole(tips, "from_slot_index", "readings.tips") >= slots:
        raise CardError("readings.tips: from_slot_index is past the epoch's end")
    _whole(tips, "back_epochs", "readings.tips", 1)
    for key in ("root_flag_offset", "claim_offset", "epoch_offset_with_root",
                "epoch_offset_without_root"):
        _whole(tips, key, "readings.tips")
    for name in ("clock", "epoch_rewards", "stake_history"):
        if not isinstance(readings[name].get("account"), str):
            raise CardError(f"readings.{name}: no account")
    if not isinstance(tips.get("program"), str):
        raise CardError("readings.tips: no program")

    quoting = {}
    for key in QUOTING:
        value = document["quoting"].get(key)
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise CardError(f"quoting: {key} must be a number")
        quoting[key] = float(value)
    margin = document["margin"]
    try:
        share = millionths(str(margin["move_share_of_index"]))
    except (KeyError, ValueError) as error:
        raise CardError(f"margin: move_share_of_index is not a number ({error})") from error
    if not 0 < share <= 1_000_000:
        raise CardError("margin: move_share_of_index is above 0 and at most 1")
    initial = _whole(margin, "initial_moves", "margin", 1)
    if not 1 <= _whole(margin, "maintenance_moves", "margin", 1) < initial:
        raise CardError("margin: maintenance is below initial")

    # a measure is one of the three the reader makes from Solana's own state, or one the
    # cards file names under `collected`: what a protocol collects, counted exactly
    counted = document.get("collected") or {}
    measures = MEASURES + tuple((counted.get("measures") or {}) if isinstance(counted, dict) else ())
    cards: list[Card] = []
    seen: set[str] = set()
    for raw in document.get("cards") or []:
        if not isinstance(raw, dict) or not isinstance(raw.get("id"), str):
            raise CardError("a card has no id")
        where = raw["id"]
        if where in seen:
            raise CardError(f"{where}: listed twice")
        seen.add(where)
        if raw.get("kind") not in KINDS:
            raise CardError(f"{where}: a card is a perp, a protocol index, a binary, or a chain "
                            "of options (`options`)")
        if raw.get("measure") not in measures:
            raise CardError(f"{where}: its measure is one of {', '.join(measures)}")
        for key in ("title", "unit") + PROSE:
            if not isinstance(raw.get(key), str) or not raw[key].strip():
                raise CardError(f"{where}: no {key}")
        is_index, chains = raw["kind"] in INDEX_KINDS, raw["kind"] == "options"
        if is_index and "levels" in raw:
            raise CardError(f"{where}: an index has no levels")
        if chains and "levels" in raw:
            raise CardError(f"{where}: an option's two levels are its chain's, and no setting")
        levels = None if is_index or chains else raw.get("levels", 1)
        if levels is not None and (isinstance(levels, bool) or levels not in (1, 2)):
            raise CardError(f"{where}: a contract has one level or two")
        window = None if is_index else _whole(raw, "window_epochs", where, 1)
        if chains and (not isinstance(raw.get("strike"), str) or not raw["strike"].strip()):
            raise CardError(f"{where}: no strike")
        cards.append(Card(
            id=where,
            version=_whole(raw, "version", where, 1),
            kind=raw["kind"],
            title=raw["title"],
            unit=raw["unit"],
            measure=raw["measure"],
            collar=_collar(raw.get("collar"), where) if is_index else None,
            window_epochs=window,
            raw=raw,
            levels=levels,
            option=_chain(raw, where, window) if chains and window is not None else None,
        ))
    if not cards:
        raise CardError("the cards file lists no card")
    extra = {}
    for section in ("binary", "onchain", "collected", "option"):
        extra[section] = {} if document.get(section) is None else document[section]
        if not isinstance(extra[section], dict):
            raise CardError(f"{section}: not a mapping")
    numbers = extra["onchain"].get("indices") or {}
    if not isinstance(numbers, dict):
        raise CardError("onchain: `indices` is not a mapping of card to number")
    index_ids = {card.id for card in cards if card.kind in INDEX_KINDS}
    contracts = {card.id: card for card in cards if card.kind == "binary"}
    chains = {card.id for card in cards if card.kind == "options"}
    for card in cards:
        if card.kind not in INDEX_KINDS and not any(
                idx.measure == card.measure for idx in cards if idx.kind in INDEX_KINDS):
            raise CardError(f"{card.id}: no index measures the {card.measure}")
    approved = extra["binary"].get("listed", [])
    if not isinstance(approved, list) or len(set(map(str, approved))) != len(approved):
        raise CardError("binary: `listed` is a list of contract cards, each once")
    by_card = extra["binary"].get("cards", {})
    if not isinstance(by_card, dict):
        raise CardError("binary: `cards` is a mapping of contract card to settings")
    for card_id in approved:
        if card_id not in contracts and card_id not in chains:
            raise CardError(f"binary: {card_id} is not a contract's card")
    for card_id in by_card:
        if card_id not in contracts:
            raise CardError(f"binary: {card_id} is not a contract's card")
    for card_id, own in by_card.items():
        if not isinstance(own, dict) or any(key not in BINARY_BY_CARD for key in own):
            raise CardError(f"binary: {card_id} may set only {', '.join(BINARY_BY_CARD)}")
    for card_id, number in numbers.items():
        if card_id not in index_ids:
            raise CardError(f"onchain: {card_id} is not an index's card")
        if isinstance(number, bool) or not isinstance(number, int) or not 0 < number < 65_536:
            raise CardError(f"onchain: {card_id}'s number is from 1 to 65,535")
    if len(set(numbers.values())) != len(numbers):
        raise CardError("onchain: two indices have one number")
    return Cards(version, chain, index, readings, quoting, margin, tuple(cards),
                 extra["binary"], extra["onchain"], extra["collected"], extra["option"])


def load(path: Path | str = DEFAULT) -> Cards:
    with open(path, encoding="utf-8") as handle:
        doc = yaml.safe_load(handle)
    extra = os.environ.get("WHETHER_ZKPI_EXTRA_LISTED", "").strip()
    if extra and isinstance(doc, dict):
        binary_cfg = doc.setdefault("binary", {})
        if isinstance(binary_cfg, dict):
            listed = list(binary_cfg.get("listed") or [])
            for item in (part.strip() for part in extra.split(",")):
                if item and item not in listed:
                    listed.append(item)
            binary_cfg["listed"] = listed
    return parse(doc)


def markdown(cards: Cards) -> str:
    """The cards as a document a person reads: `docs/zkpi_cards.md`."""
    lines = [
        "# The zKPI methodology cards",
        "",
        "Written from `configs/zkpi/cards.yaml` by `python -m zkpi cards`. Do not edit it by",
        "hand: change the file and write it again. A test fails when the two disagree.",
        "",
        "Every market here is a test on Solana devnet with test tokens that are worth nothing.",
        "The inputs are read from Solana mainnet by a program that holds no key and sends",
        "nothing.",
        "",
        "## What the cards share",
        "",
        f"- The chain read is {cards.chain['name']}, genesis `{cards.chain['genesis']}`.",
        f"- An epoch is {cards.slots_in_epoch:,} slots. Every index takes one step an epoch.",
        f"- The average weighs a new value at 2 / ({cards.index['ema_steps']} + 1). The first"
        " value seeds it.",
        "- Every value is a whole number of millionths, rounded down.",
        "- A collar marked proposed is not yet approved.",
        "",
        "## Where the reader looks",
        "",
    ]
    for name, reading in cards.readings.items():
        where = reading.get("account") or reading.get("program") or reading.get("method")
        lines.append(f"- **{name}** (`{where}`): {reading['why'].strip()}")
    for card in cards.cards:
        raw = card.raw
        lines += ["", f"## {card.id}: {card.title}", "",
                  f"Version {card.version}. Unit: {card.unit}. Card hash "
                  f"`{card.sha256(cards.shared)}`.", "", raw["summary"].strip(), ""]
        for key, label in (("formula", "Formula"), ("window", "Window"), ("level", "Level"),
                           ("strike", "Strikes"),
                           ("includes", "Includes"), ("excludes", "Excludes"),
                           ("missing", "A missing reading"), ("replay", "Replay")):
            if raw.get(key):
                lines.append(f"- **{label}.** {raw[key].strip()}")
        if card.collar is not None:
            lines.append(f"- **Collar.** {raw['collar']['floor']} to {raw['collar']['cap']}"
                         f" {card.unit}, {card.collar.status}.")
        if card.kind == "binary":
            lines.append("- **On chain.** " + (
                "Approved: its contracts may be listed and quoted." if cards.listed(card.id)
                else "Proposed: it is priced and measured on history, and no contract of it "
                     "is listed or quoted until it is approved."))
        if card.option is not None:
            terms = card.option
            ahead = ", ".join(
                f"{lead} for " + ("this Friday's chain" if weeks == 0 else "next Friday's"
                                  if weeks == 1 else f"the chain {weeks} weeks on")
                for weeks, lead in terms.expiries)
            lines.append(f"- **A chain.** {terms.strikes} strikes, a call and a put at each, "
                         f"each capped {terms.cap_steps} strike steps beyond its strike. The "
                         "epoch its strikes are set at is this many epochs before its last: "
                         f"{ahead}.")
            lines.append("- **Listing.** " + (
                "Approved: its chains may be listed and quoted." if cards.listed(card.id)
                else "Not approved: its chains are priced and measured on history, and none is "
                     "listed or quoted until the card is approved."))
    counted = (cards.collected or {}).get("measures") or {}
    if counted:
        lines += ["", "## What each protocol collects", "",
                  "Counted from every transaction of the account a protocol collects into,",
                  "so each figure is exact and anyone can count it again. Ready measures are",
                  "listed as fully backed contracts on `program/kpi`, never as leveraged perps.", ""]
        for key, raw in counted.items():
            way = "gain" if raw["direction"] == "in" else "lose"
            what = " and ".join((["SOL"] if raw["native"] else []) + list(raw.get("mints") or []))
            lines.append(f"- **{raw['title']}** (`{key}`, in {raw['unit']}): {raw['why'].strip()}"
                         f" Read: {', '.join(f'`{a}`' for a in raw['listed'])}."
                         f" Counted: what {len(raw['counted'])} account(s) {way} in {what}.")
    return "\n".join(lines) + "\n"
