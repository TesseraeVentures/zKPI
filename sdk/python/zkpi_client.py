"""Whether zKPI Markets Python SDK (zero third-party dependencies).

Supports all live Whether zKPI Solana devnet HTTP services:
- Privacy Ring Venue (`/ring/api/*`)
- Perps Relayer & Partner/Desk Bulk API (`/perps/api/*`, `/perps/api/partner/*`)
- KPI Contracts, Ranges, European Slope Options & 2-Leg Combos (`/api/*`)
- Strategy Vaults (`/vaults/api/*`)
- Deterministic Mainnet Index Telemetry & Local Integer Replay (`/data/*`)

Run directly for a read-only live verification against https://zkpi.whether.market:
    python3 sdk/python/zkpi_client.py
"""

from __future__ import annotations

import json
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from typing import Any

DEFAULT_BASE_URL = "https://zkpi.whether.market"
USDC_SCALE = 1_000_000
LOT_SCALE = 1_000


class ZKpiApiError(RuntimeError):
    """Structured error returned by a Whether zKPI HTTP service."""

    def __init__(self, status: int, code: str, message: str, payload: Any = None):
        super().__init__(f"HTTP {status} ({code}): {message}")
        self.status = status
        self.code = code
        self.message = message
        self.payload = payload


def maker_application_message(maker: str, name: str, quoter: str | None, at: int) -> str:
    """Canonical 5-line UTF-8 message signed by a desk's maker key for POST /perps/api/makers/apply."""
    return (
        "whether.market devnet maker application\n"
        f"maker: {maker}\n"
        f"name: {name}\n"
        f"quoter: {quoter or 'none'}\n"
        f"at: {int(at)}"
    )


def indicative_quote_message(
    maker: str,
    market: str,
    tenor: str,
    bid: int,
    ask: int,
    max_lots: int,
    expiry: int,
) -> str:
    """Canonical 8-line UTF-8 message signed by a maker or registered quoter for POST /perps/api/maker/quotes."""
    return (
        "whether.market devnet indicative quote\n"
        f"maker: {maker}\n"
        f"market: {market}\n"
        f"tenor: {tenor}\n"
        f"bid: {int(bid)}\n"
        f"ask: {int(ask)}\n"
        f"max_lots: {int(max_lots)}\n"
        f"expiry: {int(expiry)}"
    )


def kpi_quote_message(
    maker: str,
    contract: str,
    side: int,
    ask: int,
    max_units: int,
    expiry: int,
) -> str:
    """Canonical 7-line UTF-8 message signed by an admitted KPI maker for POST /api/maker/quotes."""
    return (
        "whether.market devnet kpi quote\n"
        f"maker: {maker}\n"
        f"contract: {contract}\n"
        f"side: {int(side)}\n"
        f"ask: {int(ask)}\n"
        f"max_units: {int(max_units)}\n"
        f"expiry: {int(expiry)}"
    )


def compute_fund_idx_basket(
    pump_values: list[int],
    jup_values: list[int],
    sol_rev_values: list[int],
    base_index: int = 0,
) -> list[int]:
    """Spec Sec. 4.6 equal-weight FUND-IDX-PERP basket normalized to 100.000000 (100_000_000) at base_index.

    Uses exact integer arithmetic matching Lean 4 `ZKPI.FeeIndexAndRisk.basket3` with zero price feeds.
    """
    n = min(len(pump_values), len(jup_values), len(sol_rev_values))
    if n == 0 or base_index < 0 or base_index >= n:
        return []
    b1, b2, b3 = int(pump_values[base_index]), int(jup_values[base_index]), int(sol_rev_values[base_index])
    if b1 <= 0 or b2 <= 0 or b3 <= 0:
        raise ValueError("All base-date component values must be positive")
    scale = 100 * USDC_SCALE
    out: list[int] = []
    for i in range(n):
        n1 = (int(pump_values[i]) * scale) // b1
        n2 = (int(jup_values[i]) * scale) // b2
        n3 = (int(sol_rev_values[i]) * scale) // b3
        out.append((n1 + n2 + n3) // 3)
    return out


def to_micros(value: str | int) -> int:
    """Parse an exact decimal string (up to 6 decimal places) or integer into millionths."""
    if isinstance(value, int):
        return value
    text = str(value).strip()
    neg = text.startswith("-")
    if neg:
        text = text[1:]
    whole, _, frac = text.partition(".")
    padded = (frac + "000000")[:6]
    micros = int(whole or "0") * USDC_SCALE + int(padded)
    return -micros if neg else micros


def replay_ema_series(
    observations: list[int],
    floor: int | None = None,
    cap: int | None = None,
    steps: int = 7,
) -> list[tuple[int, int]]:
    """Exact integer N-epoch EMA replay (`alpha = 2 / (steps + 1)`), returning (average, clamped_index)."""
    out: list[tuple[int, int]] = []
    den = steps + 1
    ema: int | None = None
    for obs in observations:
        val = int(obs)
        ema = val if ema is None else (val * 2 + ema * (den - 2)) // den
        clamped = ema
        if floor is not None and clamped < floor:
            clamped = floor
        if cap is not None and clamped > cap:
            clamped = cap
        out.append((ema, clamped))
    return out


def verify_day1_replay(day1_doc: dict[str, Any]) -> dict[str, Any]:
    """Deterministically replays all Day-1 markets from `/data/day1_markets.json` and returns diff summary."""
    steps = int(day1_doc.get("index_steps") or 7)
    markets = day1_doc.get("markets") or []
    checked_markets = 0
    checked_steps = 0
    mismatches: list[dict[str, Any]] = []
    for market in markets:
        history = market.get("history") or []
        if not history:
            continue
        checked_markets += 1
        collar = market.get("collar") or {}
        floor = to_micros(str(collar["floor"])) if "floor" in collar else None
        cap = to_micros(str(collar["cap"])) if "cap" in collar else None
        raw_obs = [to_micros(str(row["observation"])) for row in history]
        computed = replay_ema_series(raw_obs, floor=floor, cap=cap, steps=steps)
        for row, (got_avg, got_idx) in zip(history, computed):
            checked_steps += 1
            want_avg = to_micros(str(row["average"]))
            want_idx = to_micros(str(row["index"]))
            if got_avg != want_avg or got_idx != want_idx:
                mismatches.append({
                    "market": market.get("id"),
                    "epoch": row.get("epoch"),
                    "computed": got_idx,
                    "expected": want_idx,
                })
    return {
        "ok": len(mismatches) == 0 and checked_markets > 0,
        "markets": checked_markets,
        "steps": checked_steps,
        "mismatches": mismatches,
    }


@dataclass
class ZKpiClient:
    """Zero-dependency HTTP client for Whether zKPI Markets."""

    base_url: str = DEFAULT_BASE_URL
    api_key: str | None = None
    timeout: float = 30.0
    user_agent: str = "zkpi-python-sdk/1.1"

    def _request(
        self,
        method: str,
        path: str,
        *,
        params: dict[str, Any] | None = None,
        body: dict[str, Any] | None = None,
        auth: bool = False,
    ) -> Any:
        url = self.base_url.rstrip("/") + path
        if params:
            clean = {k: str(v) for k, v in params.items() if v is not None}
            if clean:
                url = f"{url}?{urllib.parse.urlencode(clean)}"
        headers = {
            "Accept": "application/json",
            "User-Agent": self.user_agent,
        }
        data: bytes | None = None
        if body is not None:
            data = json.dumps(body, separators=(",", ":")).encode("utf-8")
            headers["Content-Type"] = "application/json"
        if auth or (self.api_key and path.startswith("/perps/api/partner/")):
            if not self.api_key:
                raise ValueError("api_key is required for partner/desk endpoints")
            headers["Authorization"] = f"Bearer {self.api_key}"
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        try:
            with urllib.request.urlopen(req, timeout=self.timeout) as resp:
                raw = resp.read().decode("utf-8")
                return json.loads(raw) if raw else {}
        except urllib.error.HTTPError as err:
            raw = err.read().decode("utf-8", errors="replace")
            try:
                payload = json.loads(raw)
            except json.JSONDecodeError:
                payload = {"error": "http_error", "message": raw or err.reason}
            raise ZKpiApiError(
                err.code,
                str(payload.get("error", "http_error")),
                str(payload.get("message", err.reason)),
                payload,
            ) from err

    # ─── Privacy Ring (/ring/api/*) ───────────────────────────────────────────

    def ring_health(self) -> dict[str, Any]:
        return self._request("GET", "/ring/api/health")

    def ring_info(self) -> dict[str, Any]:
        return self._request("GET", "/ring/api/ring/info")

    def ring_kpi_info(self) -> dict[str, Any]:
        return self._request("GET", "/ring/api/kpi/info")

    def ring_kpi_accounts(
        self, contract: str, *, maker: str | None = None, quote_id: int | None = None
    ) -> dict[str, Any]:
        return self._request(
            "GET",
            "/ring/api/kpi/accounts",
            params={"contract": contract, "maker": maker, "quote_id": quote_id},
        )

    def ring_kpi_quote(
        self,
        contract: str,
        side: int,
        units: int,
        *,
        price: int = 500_000,
        maker: str | None = None,
    ) -> dict[str, Any]:
        return self._request(
            "GET",
            "/ring/api/kpi/quote",
            params={"contract": contract, "side": int(side), "units": int(units), "price": int(price), "maker": maker},
        )

    def ring_escape_hatch(self) -> dict[str, Any]:
        return self._request("GET", "/ring/api/escape-hatch")

    def ring_quote(
        self, market: str, tenor: str, side: str, lots: str, *, close: bool = False
    ) -> dict[str, Any]:
        return self._request(
            "GET",
            "/ring/api/quote",
            params={"market": market, "tenor": tenor, "side": side, "lots": lots, "close": "1" if close else None},
        )

    def ring_faucet(self, address: str) -> dict[str, Any]:
        return self._request("POST", "/ring/api/ring/faucet", body={"address": address})

    def ring_leaves(self, hashes: list[str]) -> dict[str, Any]:
        return self._request("POST", "/ring/api/ring/leaves", body={"hashes": hashes})

    def ring_submit_request(self, envelope: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/ring/api/ring/request", body=envelope)

    def ring_poll_request(self, request_id: str) -> dict[str, Any]:
        return self._request("GET", "/ring/api/ring/request", params={"id": request_id})

    def ring_positions(self, watch: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/ring/api/ring/positions", body=watch)

    def ring_audit(self, asked: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/ring/api/ring/audit", body=asked)

    # ─── Perps Relayer & Makers (/perps/api/*) ────────────────────────────────

    def perps_health(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/health")

    def perps_info(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/info")

    def perps_markets(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/markets")

    def perps_registry(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/registry")

    def perps_makers(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/makers")

    def perps_maker(self, address: str) -> dict[str, Any]:
        return self._request("GET", "/perps/api/maker", params={"address": address})

    def apply_as_maker(
        self, maker: str, name: str, quoter: str | None, at: int, signature: str
    ) -> dict[str, Any]:
        return self._request(
            "POST",
            "/perps/api/makers/apply",
            body={"maker": maker, "name": name, "quoter": quoter, "at": int(at), "signature": signature},
        )

    def indicative_quotes(
        self, *, market: str | None = None, tenor: str | None = None
    ) -> dict[str, Any]:
        return self._request(
            "GET",
            "/perps/api/maker/quotes",
            params={"market": market, "tenor": tenor},
        )

    def submit_indicative_quote(
        self,
        *,
        maker: str,
        market: str,
        tenor: str,
        bid: int,
        ask: int,
        max_lots: int,
        expiry: int,
        signature: str,
    ) -> dict[str, Any]:
        return self._request(
            "POST",
            "/perps/api/maker/quotes",
            body={
                "maker": maker,
                "market": market,
                "tenor": tenor,
                "bid": int(bid),
                "ask": int(ask),
                "max_lots": int(max_lots),
                "expiry": int(expiry),
                "signature": signature,
            },
        )

    def perps_telemetry(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/telemetry")

    def perps_risk(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/risk")

    def margin_offset(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/perps/api/margin-offset", body=payload)

    def perps_account(self, trader: str) -> dict[str, Any]:
        return self._request("GET", "/perps/api/account", params={"trader": trader})

    def perps_quote(
        self, trader: str, market: str, tenor: str, side: str, lots: int, *, maker: str | None = None
    ) -> dict[str, Any]:
        return self._request(
            "GET",
            "/perps/api/quote",
            params={"trader": trader, "market": market, "tenor": tenor, "side": side, "lots": int(lots), "maker": maker},
        )

    def perps_prepare(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/perps/api/prepare", body=payload)

    def perps_submit(self, prepared_id: str, signature: str) -> dict[str, Any]:
        return self._request("POST", "/perps/api/submit", body={"id": prepared_id, "signature": signature})

    def perps_landed(self, signature: str) -> dict[str, Any]:
        return self._request("GET", "/perps/api/landed", params={"signature": signature})

    def perps_faucet(self, trader: str) -> dict[str, Any]:
        return self._request("POST", "/perps/api/faucet", body={"trader": trader})

    # ─── Partner & Desk API (/perps/api/partner/*) ────────────────────────────

    def partner_me(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/partner/me", auth=True)

    def partner_accounts(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/partner/accounts", auth=True)

    def partner_statement(self) -> dict[str, Any]:
        return self._request("GET", "/perps/api/partner/statement", auth=True)

    def partner_bulk_prepare(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/perps/api/partner/bulk/prepare", body=payload, auth=True)

    def partner_bulk_submit(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/perps/api/partner/bulk/submit", body=payload, auth=True)

    def partner_bulk_status(self, batch_id: str) -> dict[str, Any]:
        return self._request("GET", "/perps/api/partner/bulk", params={"batch": batch_id}, auth=True)

    # ─── KPI Contracts, Ranges & Options RFQ (/api/*) ─────────────────────────

    def kpi_contracts(self) -> dict[str, Any]:
        return self._request("GET", "/api/contracts")

    def kpi_options(self) -> dict[str, Any]:
        return self._request("GET", "/api/options")

    def kpi_stakes(self, taker: str) -> dict[str, Any]:
        return self._request("GET", "/api/stakes", params={"taker": taker})

    def kpi_governance(self) -> dict[str, Any]:
        return self._request("GET", "/api/governance")

    def kpi_maker_quotes(self, *, contract: str | None = None) -> dict[str, Any]:
        return self._request("GET", "/api/maker/quotes", params={"contract": contract})

    def submit_kpi_maker_quote(
        self,
        *,
        maker: str,
        contract: str,
        side: int,
        ask: int,
        max_units: int,
        expiry: int,
        signature: str,
    ) -> dict[str, Any]:
        return self._request(
            "POST",
            "/api/maker/quotes",
            body={
                "maker": maker,
                "contract": contract,
                "side": int(side),
                "ask": int(ask),
                "max_units": int(max_units),
                "expiry": int(expiry),
                "signature": signature,
            },
        )

    def kpi_quote_single(self, taker: str, contract: str, side: str, units: int) -> dict[str, Any]:
        return self._request(
            "POST", "/api/quote", body={"taker": taker, "contract": contract, "side": side, "units": int(units)}
        )

    def kpi_quote_combo(self, taker: str, legs: list[dict[str, Any]]) -> dict[str, Any]:
        return self._request("POST", "/api/quote", body={"taker": taker, "legs": legs})

    def kpi_enter(
        self, quote_id: str, *, signature: str | None = None, signatures: list[str] | None = None
    ) -> dict[str, Any]:
        body: dict[str, Any] = {"id": quote_id}
        if signatures is not None:
            body["signatures"] = signatures
        elif signature is not None:
            body["signature"] = signature
        else:
            raise ValueError("Provide either signature or signatures")
        return self._request("POST", "/api/enter", body=body)

    # ─── Strategy Vaults (/vaults/api/*) ──────────────────────────────────────

    def vaults_health(self) -> dict[str, Any]:
        return self._request("GET", "/vaults/api/health")

    def vaults(self) -> dict[str, Any]:
        return self._request("GET", "/vaults/api/vaults")

    def vault_holdings(self, owner: str) -> dict[str, Any]:
        return self._request("GET", "/vaults/api/holdings", params={"owner": owner})

    def vault_prepare(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/vaults/api/prepare", body=payload)

    def vault_submit(self, payload: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/vaults/api/submit", body=payload)

    # ─── Public Telemetry & Replay (/data/*) ──────────────────────────────────

    def zkpi_indices(self) -> dict[str, Any]:
        return self._request("GET", "/data/zkpi.json")

    def day1_markets(self) -> dict[str, Any]:
        return self._request("GET", "/data/day1_markets.json")

    def market_feed(self) -> dict[str, Any]:
        return self._request("GET", "/data/market_feed.json")


def _demo() -> None:
    client = ZKpiClient()
    ring_info = client.ring_info()
    ring_kpi = client.ring_kpi_info()
    quote = client.ring_quote("SOL-REV-PERP", "7E", "buy", "1.000")
    markets = client.perps_markets()
    telemetry = client.perps_telemetry()
    contracts = client.kpi_contracts()
    vaults = client.vaults()
    day1 = client.day1_markets()
    replay = verify_day1_replay(day1)

    print(f"Privacy Ring program: {ring_info['ring_program']} ({ring_info['network']}, kpi_linked={ring_kpi.get('linked')})")
    print(f"Ring firm quote SOL-REV-PERP 1.000 buy: price={quote['price']} limit={quote['ring']['limit']} margin={quote['ring']['margin']}")
    print(f"Perps relayer markets: {len(markets.get('rows', []))} | Telemetry admitted_makers={telemetry.get('admitted_makers')} gross_oi={telemetry.get('total_gross_open_lots')}")
    print(f"KPI contracts: {len(contracts.get('contracts', []))} | Vaults: {len(vaults.get('vaults', []))}")
    print(f"Deterministic EMA replay: ok={replay['ok']} ({replay['markets']} markets, {replay['steps']} steps, {len(replay['mismatches'])} diffs)")


if __name__ == "__main__":
    _demo()
