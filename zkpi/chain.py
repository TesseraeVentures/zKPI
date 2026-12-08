"""What the services beside `program/kpi` are given: each index's observations to post, and
each contract card's contracts with their levels and the house's prices.

`python -m zkpi onchain` writes it from the published indices. The attestor posts what it
says and nothing else. The platform's set-up lists the indices and the contracts it names.
The house quotes at its prices. Every value is a whole number of millionths, and every
moment a whole number of seconds since 1970.

**Two lists of contracts.** `binaries` holds every over and under, each with the fields it
has always had, so the services that read the file before a range existed read it still.
`ranges` holds every range of three, which those services never look at. Both carry the
fields a contract of any kind has: `kind`, `levels`, `probabilities` and `side_asks` by side
number, `as_of`, the last epoch of its index the price was made from, and `approved`.

**The options.** `options` holds every contract of every chain of every card of options
(`zkpi.option`): a slope with its number on the chain, its two levels, which of its two
sides is the option, and what each side is expected to be paid and is offered at.
`option_chains` holds each chain once, with its strikes, or with none while its strike epoch
is not observed. The services that were built before an option read neither list.

**The gate.** A contract of a card the cards file does not name as listed (`binary.listed`)
is proposed. It is priced, so its probabilities are here, and it is marked `approved: false`
and `listable: false` and every ask of it is empty. The set-up lists nothing of it and the
house quotes nothing of it. A card of options is held to the same list.

It is for a test on Solana devnet with test tokens that are worth nothing. Nothing here
holds a key or sends a transaction.
"""

from __future__ import annotations

import hashlib
import json
import os
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Any

from zkpi import binary, history, option
from zkpi.cards import Cards
from zkpi.observe import Observation
from zkpi.store import Store
from zkpi.units import ONE, millionths

# how many of an index's latest observations the file carries: more than the program keeps
ROWS = 24


class ChainError(ValueError):
    """The file cannot be made from what is kept."""


@dataclass(frozen=True)
class Timing:
    epoch: int       # an epoch that has ended
    ended_at: int    # when it ended, in seconds since 1970
    seconds: int     # how long it lasted


def inputs_sha256(card_id: str, row: dict[str, Any]) -> str:
    """The hash an attestor posts beside an observation: of the epoch, the value, where it
    was read and the hashes of the raw answers it was made from."""
    body = json.dumps({"card": card_id, "epoch": row["epoch"], "observation": row["observation"],
                       "source": row["source"], "inputs": list(row["inputs"])},
                      sort_keys=True, separators=(",", ":"), ensure_ascii=True)
    return hashlib.sha256(body.encode()).hexdigest()


def timing(store: Store, past: Path | str | None, epoch: int) -> Timing | None:
    """When `epoch` ended and how long it lasted: from the chain's own clock where the reader
    has it for that epoch and the next, and from the kept history otherwise."""
    started: dict[int, int] = {}
    for reading in store.readings():
        if reading.get("kind") == "clock":
            started.setdefault(int(reading["epoch"]),
                               int(reading["values"]["epoch_start_timestamp"]))
    if epoch in started and epoch + 1 in started and started[epoch + 1] > started[epoch]:
        return Timing(epoch, started[epoch + 1], started[epoch + 1] - started[epoch])
    if epoch + 1 in started:
        earlier = [e for e in started if e < epoch + 1]
        if earlier:
            prev = max(earlier)
            span = (started[epoch + 1] - started[prev]) // (epoch + 1 - prev)
            if span > 0:
                return Timing(epoch, started[epoch + 1], span)
    path = Path(past) / f"{epoch}.json" if past else None
    if path is not None and path.exists():
        kept = history.row(path.read_bytes(), epoch)
        first, last = kept.get("min_block_time"), kept.get("max_block_time")
        if first is not None and last is not None and last > first:
            return Timing(epoch, int(last), int(last) - int(first))
    return None


def _index(card_id: str, number: int, made: dict[str, Any], cards: Cards) -> dict[str, Any]:
    rows = [row for row in made["rows"] if row["observation"] is not None]
    if not rows:
        raise ChainError(f"{card_id} has no observation yet")
    return {
        "id": number,
        "card_sha256": made["card_sha256"],
        "floor": millionths(made["floor"]),
        "cap": millionths(made["cap"]),
        "steps": int(cards.index["ema_steps"]),
        "observations": [{
            "epoch": row["epoch"],
            "value": millionths(row["observation"]),
            "average": millionths(row["average"]),
            "index": millionths(row["index"]),
            "inputs_sha256": inputs_sha256(card_id, row),
        } for row in rows[-ROWS:]],
    }


def _last_observed(published: dict[str, Any], card_id: str) -> dict[int, int]:
    """An index's observations by epoch, in millionths."""
    made = published["indices"].get(card_id)
    if not made:
        return {}
    return {row["epoch"]: millionths(row["observation"])
            for row in made["rows"] if row["observation"] is not None}


def _contracts(rule: binary.Settings, number: int, values: dict[int, int],
               when: Timing, now: int) -> list[dict[str, Any]]:
    """One card's contracts: those of the next two Fridays, priced from its own index's
    observations up to the last one, which ended at `when`."""
    as_of = when.epoch
    history_of = {epoch: Observation(epoch, value, "published", ())
                  for epoch, value in values.items()}
    sides = len(rule.sides)
    out = []
    for window in binary.windows(as_of, when.ended_at, when.seconds, now, rule):
        levels = (binary.levels_of(history_of, window.first_epoch, rule)
                  if window.first_epoch <= as_of + 1 else None)
        rolled = False
        if (rule.listed and levels is None and window.first_epoch > as_of + 1
                and not any(item["listable"] for item in out)
                and window.closes_at - now >= rule.least_open and history_of):
            top = min(window.first_epoch - rule.epochs, as_of + 1)
            for anchor in range(top, min(history_of) - 1, -1):
                levels = binary.levels_of(history_of, anchor, rule)
                if levels is not None:
                    rolled = True
                    break
        made = (None if levels is None else
                binary.price(values, window.first_epoch, rule.epochs, levels, as_of,
                             rule.min_samples))
        # a card that is proposed has no ask, whatever its price
        offered = (binary.side_asks(made.sides, rule.half_spread, rule.least_price)
                   if made is not None and now < window.closes_at and rule.listed
                   else [None] * sides)
        can_list = (rule.listed and levels is not None
                    and (binary.listable(window, as_of, now, rule)
                         or (rolled and made is not None
                             and any(ask is not None for ask in offered)
                             and window.closes_at - now >= rule.least_open)))
        contract = {
            "card": rule.card,
            "kind": rule.kind,
            "approved": rule.listed,
            "index": number,
            "first_epoch": window.first_epoch,
            "last_epoch": window.last_epoch,
            "epochs": rule.epochs,
            "as_of": as_of,
            "levels": None if levels is None else list(levels),
            "settles_on": window.settles_on,
            "closes_at": window.closes_at,
            "times_out_at": window.times_out_at,
            "listable": can_list,
            "probabilities": None if made is None else list(made.sides),
            "samples": None if made is None else made.samples,
            "observed": None if made is None else made.observed,
            "side_asks": offered,
        }
        if rule.levels == 1:
            # what an over and under has always carried, under the names it has always had
            contract |= {
                "level": None if levels is None else levels[0],
                "probability_yes": None if made is None else made.yes,
                "asks": {"yes": offered[1], "no": offered[0]},
            }
        out.append(contract)
    return out


def _options(rule: option.Settings, number: int, values: dict[int, int], when: Timing,
             now: int) -> tuple[list[dict[str, Any]], list[dict[str, Any]]]:
    """One card of options: each of its chains, and each chain's contracts, priced from its
    own index's observations up to the last one, which ended at `when`."""
    as_of = when.epoch
    chains, contracts = [], []
    windows = binary.windows(as_of, when.ended_at, when.seconds, now, rule,
                             [weeks for weeks, _ in rule.expiries])
    for slot, ((weeks, lead), window) in enumerate(zip(rule.expiries, windows)):
        # a chain's strikes are set from its strike epoch, which must be one observed
        strikes = (option.strikes_of(values, window.last_epoch, lead, rule)
                   if window.last_epoch - lead <= as_of else None)
        made = (None if strikes is None else
                option.project(values, window.first_epoch, rule.epochs, as_of, rule.min_samples))
        named = [] if strikes is None else option.chain_of(rule, slot, strikes)
        open_long = window.closes_at - now >= rule.least_open
        shared = {
            "card": rule.card,
            "approved": rule.listed,
            "index": number,
            "weeks": weeks,
            "first_epoch": window.first_epoch,
            "last_epoch": window.last_epoch,
            "epochs": rule.epochs,
            "as_of": as_of,
            "strike_epoch": window.last_epoch - lead,
            "step": None if strikes is None else strikes.step * rule.epochs,
            "settles_on": window.settles_on,
            "closes_at": window.closes_at,
            "times_out_at": window.times_out_at,
            "listable": rule.listed and strikes is not None and open_long,
        }
        chains.append(shared | {
            "money": None if strikes is None else strikes.money,
            "move": None if strikes is None else strikes.move,
            "strikes": None if strikes is None else list(strikes.strikes),
            "numbers": [contract.number for contract in named],
            "samples": None if made is None else made.samples,
            "observed": None if made is None else made.observed,
        })
        for contract in named:
            high = None if made is None else option.share(made, contract.low, contract.high)
            # a card that is proposed has no ask, whatever its price
            offered = (option.side_asks(high, rule)
                       if high is not None and now < window.closes_at and rule.listed
                       else [None, None])
            contracts.append(shared | {
                "kind": "slope",
                "option": contract.kind,
                "number": contract.number,
                "position": contract.position,
                "strike": contract.strike,
                "levels": [contract.low, contract.high],
                "side": contract.side,
                "probabilities": None if high is None else [ONE - high, high],
                "samples": None if made is None else made.samples,
                "observed": None if made is None else made.observed,
                "side_asks": offered,
            })
    return chains, contracts


def document(published: dict[str, Any], cards: Cards,
             when: Timing | dict[int, Timing] | None, now: int) -> dict[str, Any]:
    """The file. `when` is the timing of the last epoch each contract's index has observed,
    by epoch: one timing serves every index whose last observation is of that epoch. A card
    whose index has no number on the chain, or whose last epoch has no timing, has no
    contract here."""
    numbers = cards.onchain.get("indices") or {}
    indices: dict[str, Any] = {}
    for card_id, number in numbers.items():
        made = published["indices"].get(card_id)
        is_protocol = cards.card(card_id).kind == "protocol"
        if made is None or not any(row["observation"] is not None for row in made["rows"]):
            if is_protocol:
                continue
        indices[card_id] = _index(card_id, number, published["indices"][card_id], cards)
    timings = {} if when is None else {when.epoch: when} if isinstance(when, Timing) else when
    rules = binary.rules(cards)
    if not rules:
        raise ChainError("the cards file has no contract card")
    contracts = []
    for rule in rules:
        if rule.index not in indices:
            continue
        values = _last_observed(published, rule.index)
        timed = timings.get(max(values)) if values else None
        if timed is not None:
            contracts += _contracts(rule, numbers[rule.index], values, timed, now)
    chains: list[dict[str, Any]] = []
    options: list[dict[str, Any]] = []
    for chosen in option.rules(cards):
        if chosen.index not in indices:
            continue
        values = _last_observed(published, chosen.index)
        timed = timings.get(max(values)) if values else None
        if timed is not None:
            made_chains, made_options = _options(chosen, numbers[chosen.index], values, timed,
                                                 now)
            chains += made_chains
            options += made_options
    # the newest epoch any index of the file has observed, and its timing if it is kept
    if not indices:
        raise ChainError("the cards file gives no index a number on the chain")
    newest = max(row["epoch"] for index in indices.values() for row in index["observations"])
    timed = timings.get(newest)
    return {
        "what": "zKPI on chain: observations to post and contracts to list and quote, for a "
                "test on Solana devnet with test tokens worth nothing",
        "written_at": now,
        "epoch": newest,
        "ended_at": None if timed is None else timed.ended_at,
        "epoch_seconds": None if timed is None else timed.seconds,
        "code_sha256": published["code_sha256"],
        "quote": {"units": rules[0].quote_units, "slots": rules[0].quote_slots},
        "indices": indices,
        "binaries": [contract for contract in contracts if contract["kind"] == "over_under"],
        "ranges": [contract for contract in contracts if contract["kind"] == "range"],
        "option_chains": chains,
        "options": options,
    }


def _said(contract: dict[str, Any]) -> str:
    """One contract of the file, as the command prints it."""
    asks = ", ".join("none" if ask is None else str(ask) for ask in contract["side_asks"])
    state = ("proposed, not to be listed" if not contract["approved"]
             else "to be listed" if contract["listable"] else "not to be listed now")
    return (f"{contract['card']} epochs {contract['first_epoch']} to {contract['last_epoch']}: "
            f"levels {contract['levels']}, probabilities {contract['probabilities']}, "
            f"asks {asks} ({state})")


def _said_chain(chain: dict[str, Any]) -> str:
    """One chain of options of the file, as the command prints it."""
    state = ("a proposed card: no chain of it is listed" if not chain["approved"]
             else "to be listed" if chain["listable"] else "not to be listed now")
    if chain["strikes"] is None:
        return (f"{chain['card']} epochs {chain['first_epoch']} to {chain['last_epoch']}: no "
                f"strikes until epoch {chain['strike_epoch']} is observed ({state})")
    return (f"{chain['card']} epochs {chain['first_epoch']} to {chain['last_epoch']}: "
            f"{len(chain['numbers'])} options at strikes {chain['strikes'][0]} to "
            f"{chain['strikes'][-1]} by {chain['step']} ({state})")


def run(cards: Cards, store: Store, past: Path, published: Path, out: Path,
        now: int | None = None) -> int:
    if not published.exists():
        print(f"zkpi onchain: {published} is not there: run `python -m zkpi index` first")
        return 1
    doc = json.loads(published.read_bytes())
    # Hold back observations for the current in-progress epoch: intra-epoch supply readings
    # can still shift `burn` until the next epoch begins, so only completed epochs are attested.
    live_epochs = [int(r["epoch"]) for r in store.readings() if r.get("kind") in ("clock", "supply")]
    if live_epochs:
        in_progress = max(live_epochs)
        for made_index in doc.get("indices", {}).values():
            if isinstance(made_index, dict) and isinstance(made_index.get("rows"), list):
                made_index["rows"] = [r for r in made_index["rows"] if int(r["epoch"]) < in_progress]
    try:
        # each index's own last epoch: an epoch's tips are final later than its burn
        timings: dict[int, Timing] = {}
        asked: set[int] = set()
        for rule in [*binary.rules(cards), *option.rules(cards)]:
            epochs = _last_observed(doc, rule.index)
            if not epochs:
                if cards.card(rule.index).kind == "protocol":
                    continue
                raise ChainError(f"{rule.index} has no observation yet")
            last = max(epochs)
            if last in asked:
                continue
            asked.add(last)
            timed = timing(store, past, last)
            if timed is None:
                print(f"no timing is kept for epoch {last}, the last of {rule.index}: "
                      "no contract is named on it")
            else:
                timings[last] = timed
        made = document(doc, cards, timings, int(time.time()) if now is None else now)
    except (ChainError, binary.BinaryError, option.OptionError, KeyError) as error:
        print(f"zkpi onchain: {error}")
        return 1
    out.parent.mkdir(parents=True, exist_ok=True)
    partial = out.with_name(f"{out.name}.{os.getpid()}.part")
    partial.write_bytes((json.dumps(made, indent=1, sort_keys=True) + "\n").encode())
    os.replace(partial, out)
    for contract in made["binaries"] + made["ranges"]:
        print(_said(contract))
    for chain in made["option_chains"]:
        print(_said_chain(chain))
    print(f"wrote {out}")
    return 0
