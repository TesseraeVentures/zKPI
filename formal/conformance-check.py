#!/usr/bin/env python3
"""Differential conformance harness for the compiled Lean 4 formal model.

Runs `formal/.lake/build/bin/zkpi-conformance` (compiled directly from the
kernel-proved `ZKPI.*` modules) against every golden cross-language fixture
in `tests/fixtures/`:
  1. `tests/fixtures/collateral_cases.json` (879 cases across 19 kinds)
  2. `tests/fixtures/zkpi/index_cases.json` (44 EMA series, 30 binaries, 20 levels)
  3. `tests/fixtures/zkpi/slope_cases.json` (51 entries, 82 splits, 24 contracts)
  4. `tests/fixtures/zkpi/fill_cases.json` (1,200 collared perp fill cases)
  5. `tests/fixtures/fills/fill_cases.json` (980 uncollared weather fill cases)

Exits 0 only if every single case matches the Rust/Python reference exactly
(or within 2 millionths for float-derived fill prices, matching Rust conformance).
"""

from __future__ import annotations

import json
import math
import pathlib
import subprocess
import sys
from typing import Any

ROOT = pathlib.Path(__file__).resolve().parent.parent
BIN = ROOT / "formal" / ".lake" / "build" / "bin" / "zkpi-conformance"

PRICE_ONE = 1_000_000
LOT_ONE = 1_000
RATIO_ONE = 1_000
CURVE_ONE = 1_000_000_000


def scaled(val: float, one: int) -> int:
    # Match Rust's f64::round() (round half away from zero)
    x = val * one
    return int(math.floor(x + 0.5)) if x >= 0 else int(math.ceil(x - 0.5))


def half_spread_f(daily_move: float, quoting: dict[str, Any]) -> float:
    gamma = float(quoting["risk_aversion"]) / daily_move
    k = float(quoting["fill_decay"]) / daily_move
    arrival = float(quoting["arrival"])
    min_half = float(quoting["min_half_spread_moves"]) * daily_move
    ratio = gamma / k
    base = math.log1p(ratio) / gamma
    slope = inventory_slope_f(daily_move, quoting)
    return max(base + slope / 2.0, min_half)


def inventory_slope_f(daily_move: float, quoting: dict[str, Any]) -> float:
    gamma = float(quoting["risk_aversion"]) / daily_move
    k = float(quoting["fill_decay"]) / daily_move
    arrival = float(quoting["arrival"])
    ratio = gamma / k
    return math.sqrt(
        daily_move * daily_move * gamma / (2.0 * k * arrival)
        * (1.0 + ratio) ** (1.0 + 1.0 / ratio)
    )


class LeanOracle:
    def __init__(self, binary: pathlib.Path) -> None:
        if not binary.exists():
            raise FileNotFoundError(
                f"Lean conformance binary not built: {binary}. Run `lake build zkpi-conformance`."
            )
        self.proc = subprocess.Popen(
            [str(binary)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )

    def call(self, *parts: Any) -> list[str]:
        assert self.proc.stdin is not None and self.proc.stdout is not None
        line = "\t".join(str(p) for p in parts)
        self.proc.stdin.write(line + "\n")
        self.proc.stdin.flush()
        resp = self.proc.stdout.readline()
        if not resp:
            err = self.proc.stderr.read() if self.proc.stderr else ""
            raise RuntimeError(f"Lean oracle exited unexpectedly on {line!r}: {err}")
        return resp.rstrip("\n").split("\t")

    def close(self) -> None:
        if self.proc.stdin:
            self.proc.stdin.close()
        self.proc.wait(timeout=5)


def pos_args(p: dict[str, Any] | None) -> list[Any]:
    if p is None:
        return [0, 0, 0, 0]
    return [p["lots"], p["entry"], p["margin"], p["funding_entry"]]


def terms_args(t: dict[str, Any]) -> list[Any]:
    return [
        t["point_value"],
        t["initial_per_lot"],
        t["maintenance_per_lot"],
        t["penalty_per_lot"],
        t["min_close_share"],
        t["min_left"],
    ]


def parse_pos(fields: list[str], off: int) -> tuple[dict[str, int] | None, int]:
    if fields[off] == "none":
        return None, off + 1
    assert fields[off] == "some", fields
    return (
        {
            "lots": int(fields[off + 1]),
            "entry": int(fields[off + 2]),
            "margin": int(fields[off + 3]),
            "funding_entry": int(fields[off + 4]),
        },
        off + 5,
    )


def parse_flows(fields: list[str], off: int) -> tuple[dict[str, int], int]:
    keys = [
        "from_trader",
        "to_trader",
        "to_pool",
        "to_keeper",
        "to_insurance",
        "from_insurance",
        "maker_bears",
        "unpaid",
    ]
    return {k: int(fields[off + i]) for i, k in enumerate(keys)}, off + 8


def check_collateral(oracle: LeanOracle) -> int:
    cases = json.loads((ROOT / "tests/fixtures/collateral_cases.json").read_text())
    for idx, case in enumerate(cases):
        kind = case["kind"]
        inp = case["in"]
        expected = case["out"]

        if kind == "per_lot":
            resp = oracle.call("per_lot", inp["multiple"], inp["daily_move"], inp["point_value"])
        elif kind == "mark":
            fairs = inp["maker_fairs"]
            prev = "none" if inp["previous"] is None else inp["previous"]
            resp = oracle.call("mark", inp["reference"], prev, inp["max_move"], len(fairs), *fairs)
        elif kind == "mark_over_roll":
            prev = "none" if inp["previous"] is None else inp["previous"]
            resp = oracle.call("mark_over_roll", prev, inp["roll"])
        elif kind == "equity":
            resp = oracle.call(
                "equity",
                *pos_args(inp["position"]),
                inp["mark"],
                inp["funding_now"],
                *terms_args(inp["terms"]),
            )
        elif kind == "increase":
            has_pos = 0 if inp["position"] is None else 1
            resp = oracle.call(
                "increase",
                has_pos,
                *pos_args(inp["position"]),
                inp["lots"],
                inp["price"],
                inp["mark"],
                inp["funding_now"],
                *terms_args(inp["terms"]),
            )
        elif kind == "decrease":
            resp = oracle.call(
                "decrease",
                *pos_args(inp["position"]),
                inp["closed"],
                inp["price"],
                inp["funding_now"],
                inp["fund"],
                *terms_args(inp["terms"]),
            )
        elif kind == "remove_margin":
            resp = oracle.call(
                "remove_margin",
                *pos_args(inp["position"]),
                inp["amount"],
                inp["mark"],
                inp["funding_now"],
                *terms_args(inp["terms"]),
            )
        elif kind == "liquidate":
            resp = oracle.call(
                "liquidate",
                *pos_args(inp["position"]),
                inp["mark"],
                inp["exit_price"],
                inp["funding_now"],
                inp["fund"],
                *terms_args(inp["terms"]),
            )
        elif kind == "cover":
            resp = oracle.call(
                "cover",
                inp["inventory"],
                inp["net_lots"],
                inp["basis"],
                inp["mark"],
                *terms_args(inp["terms"]),
            )
        elif kind == "reduce":
            resp = oracle.call(
                "reduce",
                *pos_args(inp["position"]),
                inp["mark"],
                inp["funding_now"],
                inp["pool"],
                inp["fund"],
                inp["owed_total"],
                *terms_args(inp["terms"]),
            )
        elif kind == "funding":
            resp = oracle.call(
                "funding",
                inp["index"],
                inp["last_day"],
                inp["day"],
                inp["roll"],
                inp["net_lots"],
                inp["scale"],
                inp["cap"],
            )
        elif kind == "revenue_share":
            resp = oracle.call(
                "revenue_share",
                inp["revenue"],
                inp["fund"],
                inp["target"],
                inp["share"],
                inp["share_above"],
            )
        elif kind == "ahead":
            has_pos = 0 if inp["position"] is None else 1
            resp = oracle.call(
                "ahead",
                has_pos,
                *pos_args(inp["position"]),
                inp["mark"],
                inp["funding_now"],
                inp["point_value"],
            )
        elif kind == "ahead_moved":
            resp = oracle.call(
                "ahead_moved",
                inp["net_lots"],
                inp["mark_before"],
                inp["mark_after"],
                inp["funding_before"],
                inp["funding_after"],
                inp["point_value"],
            )
        elif kind == "pool_value":
            resp = oracle.call("pool_value", inp["pool"], inp["ahead"])
        elif kind == "vault_open":
            resp = oracle.call("vault_open", inp["pool"], inp["ahead"])
        elif kind == "vault_deposit":
            resp = oracle.call(
                "vault_deposit",
                inp["amount"],
                inp["pool"],
                inp["ahead"],
                inp["total_shares"],
                inp["tier_held"],
                inp["tier_cap"],
            )
        elif kind == "vault_withdraw":
            resp = oracle.call(
                "vault_withdraw",
                inp["shares"],
                inp["held_shares"],
                inp["cost"],
                inp["pool"],
                inp["ahead"],
                inp["total_shares"],
                inp["depositor_share"],
                inp["required"],
            )
        elif kind == "vault_lock":
            resp = oracle.call(
                "vault_lock",
                inp["unlock"],
                inp["now"],
                inp["lockup"],
                1 if inp["admitted"] else 0,
            )
        else:
            raise ValueError(f"Unknown collateral case kind: {kind}")

        if resp[0] == "err":
            got: Any = {"error": resp[1]}
        else:
            assert resp[0] == "ok", resp
            if kind in ("per_lot", "mark", "revenue_share"):
                got = {"value": int(resp[1])}
            elif kind == "mark_over_roll":
                got = {"value": None if resp[1] == "none" else int(resp[1])}
            elif kind == "equity":
                got = {"equity": int(resp[1]), "liquidatable": resp[2] == "1"}
            elif kind in ("increase", "decrease", "remove_margin"):
                pos, off = parse_pos(resp, 1)
                flows, _ = parse_flows(resp, off)
                got = {"position": pos, "flows": flows}
            elif kind == "liquidate":
                pos, off = parse_pos(resp, 1)
                flows, off = parse_flows(resp, off)
                got = {"position": pos, "flows": flows, "closed": int(resp[off])}
            elif kind == "cover":
                got = {"owed": int(resp[1]), "required": int(resp[2]), "floor": int(resp[3])}
            elif kind == "reduce":
                flows, _ = parse_flows(resp, 1)
                got = {"flows": flows}
            elif kind == "funding":
                got = {"skew": int(resp[1]), "index": int(resp[2]), "day": int(resp[3])}
            elif kind in ("ahead", "ahead_moved"):
                got = {"value": resp[1]}
            elif kind == "pool_value":
                got = {"buying": int(resp[1]), "selling": int(resp[2])}
            elif kind in ("vault_open", "vault_deposit"):
                got = {"shares": int(resp[1])}
            elif kind == "vault_withdraw":
                got = {
                    "paid": int(resp[1]),
                    "cost": int(resp[2]),
                    "to_depositor": int(resp[3]),
                    "to_treasury": int(resp[4]),
                }
            elif kind == "vault_lock":
                got = {"unlock": int(resp[1]), "locked": resp[2] == "1"}
            else:
                raise AssertionError(kind)

        if got != expected:
            raise AssertionError(
                f"collateral_cases[{idx}] ({kind}) mismatch:\n"
                f"  in:  {inp}\n  got: {got}\n  exp: {expected}"
            )
    return len(cases)


def check_index(oracle: LeanOracle) -> tuple[int, int, int, int]:
    data = json.loads((ROOT / "tests/fixtures/zkpi/index_cases.json").read_text())
    ema_steps = 0
    for idx, series in enumerate(data["averages"]):
        assert series["alpha"][0] == 2
        steps = series["alpha"][1] - 1
        fl = int(series["floor"])
        cp = int(series["cap"])
        avg: int | None = None
        for step_i, (obs, exp) in enumerate(zip(series["observations"], series["expect"])):
            if obs is not None:
                resp = oracle.call(
                    "ema_step",
                    "none" if avg is None else avg,
                    int(obs),
                    steps,
                    fl,
                    cp,
                )
                assert resp[0] == "ok", resp
                avg = int(resp[1])
                idx_val = int(resp[2])
                ema_steps += 1
            else:
                assert avg is not None
                idx_val = max(fl, min(cp, avg))
            if avg != int(exp["average"]) or idx_val != int(exp["index"]):
                raise AssertionError(
                    f"index_cases averages[{idx}][{step_i}]: got ({avg}, {idx_val}), exp {exp}"
                )

    for idx, b in enumerate(data["binaries"]):
        obs = [int(x) for x in b["observations"]]
        lvl = int(b["level"])
        resp = oracle.call("kpi_outcome", 1, lvl, 0, len(obs), *obs)
        assert resp[0] == "ok", resp
        total, side = int(resp[1]), int(resp[2])
        exp_side = 1 if b["outcome"] == "yes" else 0
        if total != int(b["value"]) or side != exp_side:
            raise AssertionError(f"index_cases binaries[{idx}]: got ({total}, {side}), exp {b}")

    for idx, lv in enumerate(data["levels"]):
        obs = [int(x) for x in lv["observations"]]
        resp = oracle.call("kpi_level", lv["epochs"], len(obs), *obs)
        assert resp[0] == "ok", resp
        if int(resp[1]) != int(lv["level"]):
            raise AssertionError(f"index_cases levels[{idx}]: got {resp[1]}, exp {lv['level']}")

    return len(data["averages"]), ema_steps, len(data["binaries"]), len(data["levels"])


def check_slope(oracle: LeanOracle) -> tuple[int, int, int]:
    data = json.loads((ROOT / "tests/fixtures/zkpi/slope_cases.json").read_text())
    for idx, e in enumerate(data["entries"]):
        resp = oracle.call("enter_as", 1, int(e["units"]), int(e["price"]), int(e["fee_bps"]))
        assert resp[0] == "ok", resp
        got = (int(resp[1]), int(resp[2]), int(resp[3]))
        exp = (int(e["taker"]), int(e["maker"]), int(e["fee"]))
        if got != exp:
            raise AssertionError(f"slope_cases entries[{idx}]: got {got}, exp {exp}")

    for idx, s in enumerate(data["splits"]):
        resp = oracle.call(
            "slope_split", int(s["units"]), int(s["value"]), int(s["low"]), int(s["high"])
        )
        assert resp[0] == "ok", resp
        got = (int(resp[1]), int(resp[2]))
        exp = (int(s["to_high"]), int(s["to_low"]))
        if got != exp:
            raise AssertionError(f"slope_cases splits[{idx}]: got {got}, exp {exp}")

    for idx, c in enumerate(data["contracts"]):
        obs = [int(x) for x in c["observations"]]
        low, high = int(c["low"]), int(c["high"])
        fee_bps = int(c["fee_bps"])
        resp = oracle.call("kpi_outcome", 2, low, high, len(obs), *obs)
        assert resp[0] == "ok", resp
        val = int(resp[1])
        assert val == int(c["value"]), f"slope contract[{idx}] value mismatch"
        for st_i, st in enumerate(c["stakes"]):
            taker_sum = maker_sum = fee_sum = units_sum = 0
            for ent in st["entries"]:
                r = oracle.call("enter_as", 1, int(ent["units"]), int(ent["price"]), fee_bps)
                assert r[0] == "ok", r
                taker_sum += int(r[1])
                maker_sum += int(r[2])
                fee_sum += int(r[3])
                units_sum += int(ent["units"])
            assert (units_sum, taker_sum, maker_sum, fee_sum) == (
                int(st["units"]),
                int(st["taker_paid"]),
                int(st["maker_locked"]),
                int(st["fees"]),
            ), f"slope contract[{idx}] stake[{st_i}] entry mismatch"
            sp = oracle.call("slope_split", units_sum, val, low, high)
            assert sp[0] == "ok", sp
            hi_pay, lo_pay = int(sp[1]), int(sp[2])
            if int(st["side"]) == 1:
                to_taker, to_maker = hi_pay, lo_pay
            else:
                to_taker, to_maker = lo_pay, hi_pay
            assert (to_taker, to_maker) == (
                int(st["to_taker"]),
                int(st["to_maker"]),
            ), f"slope contract[{idx}] stake[{st_i}] payout mismatch"

    return len(data["entries"]), len(data["splits"]), len(data["contracts"])


def check_collared_fills(oracle: LeanOracle) -> tuple[int, int]:
    data = json.loads((ROOT / "tests/fixtures/zkpi/fill_cases.json").read_text())
    quoting = data["quoting"]
    by_name = {m["market"]: m for m in data["markets"]}
    convex = scaled(float(quoting["convex_inventory"]), LOT_ONE)
    slot_cap = scaled(float(quoting["slot_cap"]), LOT_ONE)
    surge = scaled(float(quoting["surge"]), RATIO_ONE)
    max_inv = scaled(float(quoting["max_inventory"]), LOT_ONE)
    worst = 0
    for idx, case in enumerate(data["cases"]):
        m = by_name[case["market"]]
        fl = "none" if m["floor"] is None else scaled(float(m["floor"]), PRICE_ONE)
        cp = scaled(float(m["cap"]), PRICE_ONE)
        fair = scaled(float(m["fair"]), PRICE_ONE)
        hs = scaled(half_spread_f(float(m["daily_move"]), quoting), CURVE_ONE)
        sl = scaled(inventory_slope_f(float(m["daily_move"]), quoting), CURVE_ONE)
        inv = scaled(float(case["inventory"]), LOT_ONE)
        is_buy = 1 if float(case["size"]) > 0.0 else 0
        lots = scaled(abs(float(case["size"])), LOT_ONE)
        resp = oracle.call(
            "quote_fill", convex, slot_cap, surge, max_inv, fl, cp, fair, hs, sl, inv, is_buy, lots
        )
        assert resp[0] == "ok", resp
        if case["price"] is None:
            if resp[1] != "none":
                raise AssertionError(f"collared_fills[{idx}] expected none, got {resp}")
            assert float(case["filled"]) == 0.0
        else:
            if resp[1] != "some":
                raise AssertionError(f"collared_fills[{idx}] expected some, got {resp}")
            got_lots, got_refused, got_price = int(resp[2]), int(resp[3]), int(resp[4])
            exp_lots = scaled(abs(float(case["filled"])), LOT_ONE)
            exp_refused = scaled(float(case["refused"]), LOT_ONE)
            assert got_lots == exp_lots, f"collared_fills[{idx}] lots {got_lots} != {exp_lots}"
            assert got_refused == exp_refused, f"collared_fills[{idx}] refused {got_refused} != {exp_refused}"
            exp_price = scaled(float(case["price"]), PRICE_ONE)
            gap = abs(got_price - exp_price)
            if gap > 2:
                raise AssertionError(
                    f"collared_fills[{idx}] ({case['market']} inv={case['inventory']} size={case['size']}): "
                    f"got {got_price}, exp {exp_price}, gap={gap}"
                )
            worst = max(worst, gap)
            assert got_price <= cp
            if float(case["price"]) == float(m["cap"]):
                assert got_price == cp
            if m["floor"] is not None:
                assert got_price >= int(fl)
                if float(case["price"]) == float(m["floor"]):
                    assert got_price == int(fl)
    return len(data["cases"]), worst


def check_weather_fills(oracle: LeanOracle) -> tuple[int, int]:
    prices = json.loads((ROOT / "tests/fixtures/fills/prices.json").read_text())
    cases = json.loads((ROOT / "tests/fixtures/fills/fill_cases.json").read_text())
    quoting = prices["quoting"]
    by_name = {m["market"]: m for m in prices["markets"]}
    convex = scaled(float(quoting["convex_inventory"]), LOT_ONE)
    slot_cap = scaled(float(quoting["slot_cap"]), LOT_ONE)
    surge = scaled(float(quoting["surge"]), RATIO_ONE)
    max_inv = scaled(float(quoting["max_inventory"]), LOT_ONE)
    worst = 0
    for idx, case in enumerate(cases):
        listed = by_name[case["market"]]
        tenor = next(t for t in listed["tenors"] if t["tenor"] == case["tenor"])
        fl_val = listed.get("floor")
        fl = "none" if fl_val is None else scaled(float(fl_val), PRICE_ONE)
        fair = scaled(float(tenor["fair"]), PRICE_ONE)
        hs = scaled(half_spread_f(float(tenor["daily_move"]), quoting), CURVE_ONE)
        sl = scaled(inventory_slope_f(float(tenor["daily_move"]), quoting), CURVE_ONE)
        inv = scaled(float(case["inventory"]), LOT_ONE)
        is_buy = 1 if float(case["size"]) > 0.0 else 0
        lots = scaled(abs(float(case["size"])), LOT_ONE)
        resp = oracle.call(
            "quote_fill", convex, slot_cap, surge, max_inv, fl, "none", fair, hs, sl, inv, is_buy, lots
        )
        assert resp[0] == "ok", resp
        if case["price"] is None:
            if resp[1] != "none":
                raise AssertionError(f"weather_fills[{idx}] expected none, got {resp}")
            assert float(case["filled"]) == 0.0
        else:
            if resp[1] != "some":
                raise AssertionError(f"weather_fills[{idx}] expected some, got {resp}")
            got_lots, got_refused, got_price = int(resp[2]), int(resp[3]), int(resp[4])
            exp_lots = scaled(abs(float(case["filled"])), LOT_ONE)
            exp_refused = scaled(float(case["refused"]), LOT_ONE)
            assert got_lots == exp_lots
            assert got_refused == exp_refused
            price = float(case["price"])
            expected = price + (fair / PRICE_ONE - float(tenor["fair"]))
            floored = fl_val is not None and price <= float(fl_val) and float(case["size"]) < 0.0
            if floored:
                expected = price
            gap = abs(got_price - scaled(expected, PRICE_ONE))
            if gap > 2:
                raise AssertionError(
                    f"weather_fills[{idx}] ({case['market']} {case['tenor']}): got {got_price}, exp {expected}, gap={gap}"
                )
            worst = max(worst, gap)
    return len(cases), worst


def main() -> int:
    oracle = LeanOracle(BIN)
    try:
        n_coll = check_collateral(oracle)
        n_series, n_ema, n_bin, n_lvl = check_index(oracle)
        n_ent, n_spl, n_con = check_slope(oracle)
        n_cfill, worst_c = check_collared_fills(oracle)
        n_wfill, worst_w = check_weather_fills(oracle)
    finally:
        oracle.close()

    total_cases = n_coll + n_series + n_bin + n_lvl + n_ent + n_spl + n_con + n_cfill + n_wfill
    print(f"OK: collateral_cases.json       {n_coll:4d} cases (exact match, all 19 kinds)")
    print(
        f"OK: zkpi/index_cases.json       {n_series + n_bin + n_lvl:4d} cases "
        f"({n_series} EMA series / {n_ema} steps, {n_bin} binaries, {n_lvl} levels, exact match)"
    )
    print(
        f"OK: zkpi/slope_cases.json       {n_ent + n_spl + n_con:4d} cases "
        f"({n_ent} entries, {n_spl} splits, {n_con} contracts, exact match)"
    )
    print(
        f"OK: zkpi/fill_cases.json        {n_cfill:4d} cases "
        f"(exact lots/refused/edges, max price gap {worst_c} millionths <= 2)"
    )
    print(
        f"OK: fills/fill_cases.json       {n_wfill:4d} cases "
        f"(exact lots/refused, max price gap {worst_w} millionths <= 2)"
    )
    print(f"PASS: Lean 4 executable model matched all {total_cases} golden cross-language cases.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
