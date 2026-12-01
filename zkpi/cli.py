"""`python -m zkpi`: the reader, the index and what is made from it.

    python -m zkpi cards [--check]        write docs/zkpi_cards.md from the cards file
    python -m zkpi read                   one run of the reader against Solana mainnet
    python -m zkpi history --from N       keep past epochs from Trillium
    python -m zkpi collect --from N       what each protocol collects, counted from every
                                          transaction of its account, back to epoch N
    python -m zkpi index                  write the indices from what is kept
    python -m zkpi replay                 work the published indices out again
    python -m zkpi calibrate              collars, moves and margins from the history
    python -m zkpi fair                   the price file the perps services read
    python -m zkpi cases [--check]        the cases the program's copy is held to
    python -m zkpi binary                 each contract card's price, measured on history
    python -m zkpi option                 each card of options' price, measured on history
    python -m zkpi onchain                what the services beside the chain program read
    python -m zkpi publish --public DIR   the pages' copy: DIR/zkpi.json, DIR/markets.json and
                                          DIR/options.json

Nothing here holds a key or sends a transaction.
"""

from __future__ import annotations

import argparse
import os
import sys
from pathlib import Path

from zkpi import cards as cards_module
from zkpi import history, index, read, replay
from zkpi.rpc import HttpTransport, Rpc, RpcError
from zkpi.store import Store, StoreError
from zkpi.units import decimal

ROOT = Path(__file__).resolve().parent.parent
PUBLIC_RPC = "https://api.mainnet-beta.solana.com"
CASES = ROOT / "tests" / "fixtures" / "zkpi" / "index_cases.json"
# the cases of the fill rule on markets with a cap, made from the price file kept beside them
FILL_CASES = ROOT / "tests" / "fixtures" / "zkpi" / "fill_cases.json"
FILL_PRICES = ROOT / "tests" / "fixtures" / "zkpi" / "fair_values.json"
CARDS_DOC = ROOT / "docs" / "zkpi_cards.md"


def _write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(f"{path.name}.{os.getpid()}.part")
    partial.write_bytes(data)
    os.replace(partial, path)


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="python -m zkpi", description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cards", type=Path, default=cards_module.DEFAULT,
                        help="the methodology cards")
    parser.add_argument("--data", type=Path, default=ROOT / "data" / "zkpi",
                        help="where readings and history are kept")
    parser.add_argument("--reports", type=Path, default=ROOT / "reports" / "zkpi",
                        help="where the indices and the price file are written")
    commands = parser.add_subparsers(dest="command", required=True)

    made = commands.add_parser("cards", help="write the cards as a document")
    made.add_argument("--check", action="store_true",
                      help="fail if the document is not what the cards file gives")
    made.add_argument("--out", type=Path, default=CARDS_DOC)

    commands.add_parser("read", help="one run of the reader")

    past = commands.add_parser("history", help="keep past epochs from Trillium")
    past.add_argument("--from", dest="first", type=int, required=True, help="first epoch")
    past.add_argument("--to", dest="last", type=int, required=True, help="last epoch")
    past.add_argument("--pause", type=float, default=1.0, help="seconds between requests")

    counted = commands.add_parser("collect", help="what each protocol collects, counted exactly")
    counted.add_argument("--from", dest="first", type=int, required=True,
                         help="the epoch to be read back to")
    counted.add_argument("--measure", help="one measure only")
    counted.add_argument("--pause", type=float, default=0.4, help="seconds between requests")

    commands.add_parser("index", help="write the indices")
    rep = commands.add_parser("replay", help="work the published indices out again")
    rep.add_argument("--market", default=None,
                     help="Day 1 market ticker to replay (e.g. JITO-TIP, SOL-SOFR, PRIV-TX, or ALL)")
    rep.add_argument("--epoch", type=int, default=None,
                     help="target epoch for Day 1 market replay")
    rep.add_argument("--readings", type=Path, default=None,
                     help="raw L1 readings JSON for Day 1 market replay")

    d1 = commands.add_parser("day1", help="build or check all 9 Solana KPI markets and unified REST feed")
    d1.add_argument("--check", action="store_true",
                    help="fail if docs/zkpi_day1_markets.md or fixtures disagree with configs/zkpi/day1_markets.yaml")
    d1.add_argument("--public", type=Path, default=None,
                    help="also write day1_markets.json and market_feed.json into DIR")
    d1.add_argument("--readings", type=Path, default=None,
                    help="raw L1 readings JSON (defaults to tests/fixtures/zkpi/day1_readings.json)")

    measured = commands.add_parser("calibrate", help="collars, moves and margins")
    measured.add_argument("--from", dest="first", type=int, required=True,
                          help="the first epoch of the history the collars are set from")
    measured.add_argument("--regime", type=int, required=True,
                          help="the first epoch under today's rules: moves are measured from it")
    measured.add_argument("--markdown", type=Path, default=ROOT / "docs" / "zkpi_calibration.md")

    commands.add_parser("fair", help="the price file")

    priced = commands.add_parser("binary", help="each contract card's price on history")
    priced.add_argument("--markdown", type=Path, default=ROOT / "docs" / "zkpi_binary.md")
    priced.add_argument("--regime", type=int, default=None,
                        help="an epoch: the windows that begin at it or later are scored "
                             "apart as well")
    chains = commands.add_parser("option", help="each card of options' price on history")
    chains.add_argument("--markdown", type=Path, default=ROOT / "docs" / "zkpi_options.md")
    chains.add_argument("--regime", type=int, default=None,
                        help="an epoch: the chains whose window begins at it or later are "
                             "scored apart as well")
    commands.add_parser("onchain", help="observations to post and contracts to list")
    shown = commands.add_parser("publish", help="the page's copy of the indices")
    shown.add_argument("--public", type=Path, required=True, help="the folder the page reads")

    held = commands.add_parser("cases", help="the cases for the program's copy")
    held.add_argument("--check", action="store_true",
                      help="fail if the file is not what the code gives")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = _parser().parse_args(argv)
    try:
        return _run(args)
    except (cards_module.CardError, RpcError, StoreError, read.ReadingError,
            history.HistoryError) as error:
        print(f"zkpi {args.command}: {error}", file=sys.stderr)
        return 1


def _run(args: argparse.Namespace) -> int:
    cards = cards_module.load(args.cards)
    store = Store(args.data / "readings")
    past = args.data / "history" / history.SOURCE
    published = args.reports / "index.json"

    if args.command == "cards":
        text = cards_module.markdown(cards).encode()
        if args.check:
            if not args.out.exists() or args.out.read_bytes() != text:
                print(f"{args.out} is not what the cards file gives: run `python -m zkpi cards`",
                      file=sys.stderr)
                return 1
            return 0
        _write(args.out, text)
        print(f"wrote {args.out}")
        return 0

    if args.command == "read":
        # the address may carry a key, so it is never printed
        rpc = Rpc(HttpTransport(os.environ.get("ZKPI_MAINNET_RPC") or PUBLIC_RPC))
        for line in read.take(rpc, store, cards):
            print(line)
        asked = ", ".join(f"{method} {count}" for method, count in sorted(rpc.asked.items()))
        print(f"the RPC was asked: {asked}")
        return 0

    if args.command == "collect":
        from zkpi import collect

        known = collect.measures(cards)
        if args.measure is not None and args.measure not in known:
            print(f"no measure is called {args.measure}", file=sys.stderr)
            return 1
        rpc = Rpc(HttpTransport(os.environ.get("ZKPI_MAINNET_RPC") or PUBLIC_RPC),
                  pause_seconds=args.pause)
        folder = args.data / "collected"
        try:
            for line in collect.take(rpc, folder, cards, args.first, args.measure):
                print(line)
        except collect.CollectError as error:
            # what was read before it stopped is kept, and the next run goes on from there
            print(f"zkpi collect: {error}", file=sys.stderr)
            return 1
        finally:
            asked = ", ".join(f"{method} {count}" for method, count in sorted(rpc.asked.items()))
            print(f"the RPC was asked: {asked}")
        for key, measure in known.items():
            if args.measure is not None and key != args.measure:
                continue
            made = collect.epochs(collect.Kept(folder, measure), cards.slots_in_epoch)
            for epoch in sorted(made)[-3:]:
                row = made[epoch]
                print(f"{key}: epoch {epoch}, {decimal(row['value'])} {measure.unit} "
                      f"from {row['transactions']} transactions")
        return 0

    if args.command == "history":
        if args.first > args.last:
            print("the first epoch is after the last", file=sys.stderr)
            return 1
        fetched = history.fetch(range(args.first, args.last + 1), past, history.HttpGetter(),
                                args.pause)
        print(f"kept {len(fetched)} epochs from {history.SOURCE} ({history.LICENCE}, "
              f"credit: {history.CREDIT})")
        return 0

    if args.command == "index":
        wrong = replay.check_readings(store, cards)
        if wrong:
            print("\n".join(wrong), file=sys.stderr)
            return 1
        document = replay.rebuild(store, past, cards, args.data / "collected")
        _write(published, index.dump(document))
        for card_id, made in document["indices"].items():
            last = made["rows"][-1] if made["rows"] else None
            if last:
                print(f"{card_id}: epoch {last['epoch']}, index {last['index']} {made['unit']}")
            else:
                print(f"{card_id}: no observation yet")
        return 0

    if args.command == "replay":
        if args.market is not None:
            import json
            from zkpi import day1

            spec = day1.load_spec()
            readings_path = args.readings or day1.DEFAULT_READINGS
            readings_doc = json.loads(readings_path.read_text())
            pub_board = (
                json.loads(day1.DEFAULT_PUBLISHED.read_text())
                if day1.DEFAULT_PUBLISHED.exists()
                else None
            )
            try:
                out = day1.replay_market(
                    spec, readings_doc, cards, args.market, args.epoch, pub_board
                )
            except day1.Day1Error as error:
                print(f"zkpi replay: {error}", file=sys.stderr)
                return 1
            for row in out["replayed"]:
                comp = ""
                if row["companion"]:
                    comp = f" | {row['companion']['ticker']}={row['companion']['index']}"
                print(
                    f"{row['market']} epoch {row['epoch']}: obs={row['observation']} "
                    f"ema={row['average']} index={row['index']} {row['unit']} "
                    f"collar=[{row['collar']['floor']}, {row['collar']['cap']}]{comp} "
                    f"input_sha256={row['input_sha256'][:16]}..."
                )
            if not out["verified"]:
                print("\n".join(out["differences"]), file=sys.stderr)
                return 1
            print(f"REPLAY VERIFIED ({len(out['replayed'])} market(s), 0 differences)")
            return 0
        if not published.exists():
            print(f"{published} is not there: run `python -m zkpi index` first", file=sys.stderr)
            return 1
        wrong = replay.differences(store, past, cards, published.read_bytes(),
                                   args.data / "collected")
        if wrong:
            print("\n".join(wrong), file=sys.stderr)
            return 1
        print("every published value replays from the kept inputs")
        return 0

    if args.command == "day1":
        import json
        from zkpi import day1

        try:
            spec = day1.load_spec()
            readings_path = args.readings or day1.DEFAULT_READINGS
            readings_doc = json.loads(readings_path.read_text())
            board = day1.build_board(spec, readings_doc, cards)
            feed = day1.market_feed(board, spec)
            doc_bytes = day1.markdown(spec).encode()
        except day1.Day1Error as error:
            print(f"zkpi day1: {error}", file=sys.stderr)
            return 1

        board_bytes = (json.dumps(board, sort_keys=True, separators=(",", ":")) + "\n").encode()
        feed_bytes = (json.dumps(feed, sort_keys=True, separators=(",", ":")) + "\n").encode()
        site_fixtures = ROOT / "site" / "test" / "fixtures"
        targets = [
            (day1.DEFAULT_DOC, doc_bytes),
            (day1.DEFAULT_PUBLISHED, board_bytes),
            (site_fixtures / "day1_markets.json", board_bytes),
            (site_fixtures / "market_feed.json", feed_bytes),
        ]
        if args.public is not None:
            targets.append((args.public / "day1_markets.json", board_bytes))
            targets.append((args.public / "market_feed.json", feed_bytes))
        if args.check:
            wrong = [path for path, expected in targets if not path.exists() or path.read_bytes() != expected]
            if wrong:
                for path in wrong:
                    print(f"{path} is out of sync: run `python -m zkpi day1`", file=sys.stderr)
                return 1
            print(f"OK: all 9 Solana KPI markets, docs, and unified REST feed are in sync.")
            return 0
        for path, data in targets:
            _write(path, data)
            print(f"wrote {path}")
        return 0

    if args.command == "calibrate":
        from zkpi import calibrate

        return calibrate.run(store, past, cards, args.first, args.regime,
                             args.reports / "calibration.json", args.markdown,
                             args.data / "collected")

    if args.command == "fair":
        from zkpi import fair

        return fair.run(cards, published, args.reports / "calibration.json",
                        args.reports / "fair_values.json")

    if args.command == "binary":
        from zkpi import binary

        return binary.run(store, past, cards, args.reports / "binary.json", args.markdown,
                          args.regime, args.data / "collected")

    if args.command == "option":
        from zkpi import option

        return option.run(store, past, cards, args.reports / "option.json", args.markdown,
                          args.regime)

    if args.command == "onchain":
        from zkpi import chain

        return chain.run(cards, store, past, published, args.reports / "onchain.json")

    if args.command == "publish":
        from zkpi import publish

        return publish.run(cards, args.reports, args.public, args.data / "collected")

    if args.command == "cases":
        import json

        from zkpi import fills

        text = (json.dumps(index.cases(), indent=1, sort_keys=True) + "\n").encode()
        filled = fills.cases(json.loads(FILL_PRICES.read_text()))
        if args.check:
            wrong = []
            if not CASES.exists() or CASES.read_bytes() != text:
                wrong.append(CASES)
            if not FILL_CASES.exists() or not fills.same(json.loads(FILL_CASES.read_text()),
                                                         filled):
                wrong.append(FILL_CASES)
            for path in wrong:
                print(f"{path} is not what the code gives: run `python -m zkpi cases`",
                      file=sys.stderr)
            return 1 if wrong else 0
        _write(CASES, text)
        _write(FILL_CASES, (json.dumps(filled, sort_keys=True, separators=(",", ":"))
                            .replace('},{"filled"', '},\n{"filled"') + "\n").encode())
        print(f"wrote {CASES} and {FILL_CASES}")
        return 0

    raise AssertionError(args.command)
