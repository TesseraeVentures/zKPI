// Whether zKPI Markets JavaScript / TypeScript SDK (ESM, zero dependencies, Node 20+ & browsers).
// Type declarations live alongside this file in `zkpi-client.d.ts`.

export const DEFAULT_BASE_URL = "https://zkpi.whether.market";
export const USDC_SCALE = 1_000_000;
export const LOT_SCALE = 1_000;

export class ZKpiApiError extends Error {
  constructor(status, code, message, payload = null) {
    super(`HTTP ${status} (${code}): ${message}`);
    this.name = "ZKpiApiError";
    this.status = status;
    this.code = code;
    this.payload = payload;
  }
}

/**
 * Canonical 5-line UTF-8 message signed by a desk's maker Ed25519 key for
 * `POST /perps/api/makers/apply`.
 */
export function makerApplicationMessage({ maker, name, quoter = null, at }) {
  return [
    "whether.market devnet maker application",
    `maker: ${maker}`,
    `name: ${name}`,
    `quoter: ${quoter ?? "none"}`,
    `at: ${Math.trunc(Number(at))}`,
  ].join("\n");
}

/**
 * Canonical 8-line UTF-8 message signed by an admitted maker (or registered quoter)
 * for `POST /perps/api/maker/quotes`.
 */
export function indicativeQuoteMessage({ maker, market, tenor, bid, ask, maxLots, expiry }) {
  return [
    "whether.market devnet indicative quote",
    `maker: ${maker}`,
    `market: ${market}`,
    `tenor: ${tenor}`,
    `bid: ${Math.trunc(Number(bid))}`,
    `ask: ${Math.trunc(Number(ask))}`,
    `max_lots: ${Math.trunc(Number(maxLots))}`,
    `expiry: ${Math.trunc(Number(expiry))}`,
  ].join("\n");
}

/**
 * Canonical 7-line UTF-8 message signed by an admitted KPI maker for `POST /api/maker/quotes`.
 */
export function kpiQuoteMessage({ maker, contract, side, ask, maxUnits, expiry }) {
  return [
    "whether.market devnet kpi quote",
    `maker: ${maker}`,
    `contract: ${contract}`,
    `side: ${Math.trunc(Number(side))}`,
    `ask: ${Math.trunc(Number(ask))}`,
    `max_units: ${Math.trunc(Number(maxUnits))}`,
    `expiry: ${Math.trunc(Number(expiry))}`,
  ].join("\n");
}

/**
 * Spec Sec. 4.6 equal-weight FUND-IDX-PERP basket normalized to 100.000000 (100_000_000n) at baseIndex.
 */
export function computeFundIdxBasket(pumpValues, jupValues, solRevValues, baseIndex = 0) {
  const n = Math.min(pumpValues.length, jupValues.length, solRevValues.length);
  if (n === 0 || baseIndex < 0 || baseIndex >= n) return [];
  const b1 = BigInt(pumpValues[baseIndex]);
  const b2 = BigInt(jupValues[baseIndex]);
  const b3 = BigInt(solRevValues[baseIndex]);
  if (b1 <= 0n || b2 <= 0n || b3 <= 0n) {
    throw new Error("All base-date component values must be positive");
  }
  const scale = 100_000_000n;
  const out = [];
  for (let i = 0; i < n; i += 1) {
    const n1 = (BigInt(pumpValues[i]) * scale) / b1;
    const n2 = (BigInt(jupValues[i]) * scale) / b2;
    const n3 = (BigInt(solRevValues[i]) * scale) / b3;
    out.push((n1 + n2 + n3) / 3n);
  }
  return out;
}

function floorDivBigInt(a, b) {
  const q = a / b;
  const r = a % b;
  return r !== 0n && (r < 0n) !== (b < 0n) ? q - 1n : q;
}

export function toMicros(value) {
  if (typeof value === "bigint") return value;
  const text = String(value).trim();
  const neg = text.startsWith("-");
  const body = neg ? text.slice(1) : text;
  const [whole, frac = ""] = body.split(".");
  const padded = (frac + "000000").slice(0, 6);
  const micros = BigInt(whole || "0") * 1_000_000n + BigInt(padded);
  return neg ? -micros : micros;
}

/**
 * Exact BigInt N-epoch integer EMA replay (`alpha = 2 / (steps + 1)`), matching
 * `program/kpi` and the browser verifier.
 */
export function replayEmaSeries(observations, { floor = null, cap = null, steps = 7 } = {}) {
  const floorBig = floor === null || floor === undefined ? null : toMicros(floor);
  const capBig = cap === null || cap === undefined ? null : toMicros(cap);
  const den = BigInt(steps + 1);
  const out = [];
  let ema = null;
  for (const raw of observations) {
    const val = typeof raw === "bigint" ? raw : toMicros(raw);
    ema = ema === null ? val : floorDivBigInt(val * 2n + ema * (den - 2n), den);
    let clamped = ema;
    if (floorBig !== null && clamped < floorBig) clamped = floorBig;
    if (capBig !== null && clamped > capBig) clamped = capBig;
    out.push({ average: ema, index: clamped });
  }
  return out;
}

/**
 * Deterministically verifies all Day-1 markets in `/data/day1_markets.json`.
 */
export function verifyDay1Replay(day1Doc) {
  const steps = Number(day1Doc?.index_steps ?? 7);
  const markets = Array.isArray(day1Doc?.markets) ? day1Doc.markets : [];
  let checkedMarkets = 0;
  let checkedSteps = 0;
  const mismatches = [];
  for (const market of markets) {
    const history = Array.isArray(market.history) ? market.history : [];
    if (history.length === 0) continue;
    checkedMarkets += 1;
    const computed = replayEmaSeries(
      history.map((row) => String(row.observation)),
      { floor: market.collar?.floor ?? null, cap: market.collar?.cap ?? null, steps },
    );
    for (let i = 0; i < history.length; i += 1) {
      checkedSteps += 1;
      const expectedAvg = toMicros(String(history[i].average));
      const expectedIdx = toMicros(String(history[i].index));
      if (computed[i].average !== expectedAvg || computed[i].index !== expectedIdx) {
        mismatches.push({
          market: market.id,
          epoch: history[i].epoch,
          computed: computed[i].index.toString(),
          expected: expectedIdx.toString(),
        });
      }
    }
  }
  return {
    ok: mismatches.length === 0 && checkedMarkets > 0,
    markets: checkedMarkets,
    steps: checkedSteps,
    mismatches,
  };
}

export class ZKpiClient {
  constructor({ baseUrl = DEFAULT_BASE_URL, apiKey = null, fetchImpl = globalThis.fetch } = {}) {
    this.baseUrl = baseUrl.replace(/\/$/, "");
    this.apiKey = apiKey;
    this.fetchImpl = fetchImpl;
  }

  async #request(method, path, { params = null, body = null, auth = false } = {}) {
    const url = new URL(this.baseUrl + path);
    if (params) {
      for (const [k, v] of Object.entries(params)) {
        if (v !== null && v !== undefined) url.searchParams.set(k, String(v));
      }
    }
    const headers = { Accept: "application/json" };
    if (body !== null) headers["Content-Type"] = "application/json";
    if (auth || (this.apiKey && path.startsWith("/perps/api/partner/"))) {
      if (!this.apiKey) throw new Error("apiKey is required for partner/desk endpoints");
      headers.Authorization = `Bearer ${this.apiKey}`;
    }
    const response = await this.fetchImpl(url, {
      method,
      headers,
      body: body === null ? undefined : JSON.stringify(body),
    });
    let payload = null;
    try { payload = await response.json(); } catch { payload = null; }
    if (!response.ok) {
      throw new ZKpiApiError(
        response.status,
        payload?.error ?? "http_error",
        payload?.message ?? response.statusText,
        payload,
      );
    }
    return payload;
  }

  // Privacy Ring (/ring/api/*)
  ringHealth() { return this.#request("GET", "/ring/api/health"); }
  ringInfo() { return this.#request("GET", "/ring/api/ring/info"); }
  ringKpiInfo() { return this.#request("GET", "/ring/api/kpi/info"); }
  ringKpiAccounts({ contract, maker = null, quoteId = null }) {
    return this.#request("GET", "/ring/api/kpi/accounts", {
      params: { contract, maker, quote_id: quoteId },
    });
  }
  ringKpiQuote({ contract, side, units, price = 500_000, maker = null }) {
    return this.#request("GET", "/ring/api/kpi/quote", {
      params: { contract, side, units, price, maker },
    });
  }
  ringEscapeHatch() { return this.#request("GET", "/ring/api/escape-hatch"); }
  ringQuote({ market, tenor, side, lots, close = false }) {
    return this.#request("GET", "/ring/api/quote", {
      params: { market, tenor, side, lots, close: close ? "1" : null },
    });
  }
  ringFaucet(address) { return this.#request("POST", "/ring/api/ring/faucet", { body: { address } }); }
  ringLeaves(hashes) { return this.#request("POST", "/ring/api/ring/leaves", { body: { hashes } }); }
  ringSubmitRequest(envelope) { return this.#request("POST", "/ring/api/ring/request", { body: envelope }); }
  ringPollRequest(id) { return this.#request("GET", "/ring/api/ring/request", { params: { id } }); }
  ringPositions(watch) { return this.#request("POST", "/ring/api/ring/positions", { body: watch }); }
  ringAudit(asked) { return this.#request("POST", "/ring/api/ring/audit", { body: asked }); }

  // Perps Relayer & Makers (/perps/api/*)
  perpsHealth() { return this.#request("GET", "/perps/api/health"); }
  perpsInfo() { return this.#request("GET", "/perps/api/info"); }
  perpsMarkets() { return this.#request("GET", "/perps/api/markets"); }
  perpsRegistry() { return this.#request("GET", "/perps/api/registry"); }
  perpsMakers() { return this.#request("GET", "/perps/api/makers"); }
  perpsMaker(address) { return this.#request("GET", "/perps/api/maker", { params: { address } }); }
  applyAsMaker({ maker, name, quoter = null, at, signature }) {
    return this.#request("POST", "/perps/api/makers/apply", {
      body: { maker, name, quoter, at: Math.trunc(Number(at)), signature },
    });
  }
  indicativeQuotes({ market = null, tenor = null } = {}) {
    return this.#request("GET", "/perps/api/maker/quotes", {
      params: { market, tenor },
    });
  }
  submitIndicativeQuote({ maker, market, tenor, bid, ask, maxLots, expiry, signature }) {
    return this.#request("POST", "/perps/api/maker/quotes", {
      body: {
        maker,
        market,
        tenor,
        bid: Math.trunc(Number(bid)),
        ask: Math.trunc(Number(ask)),
        max_lots: Math.trunc(Number(maxLots)),
        expiry: Math.trunc(Number(expiry)),
        signature,
      },
    });
  }
  perpsTelemetry() { return this.#request("GET", "/perps/api/telemetry"); }
  perpsRisk() { return this.#request("GET", "/perps/api/risk"); }
  marginOffset(payload) { return this.#request("POST", "/perps/api/margin-offset", { body: payload }); }
  perpsAccount(trader) { return this.#request("GET", "/perps/api/account", { params: { trader } }); }
  perpsQuote({ trader, market, tenor, side, lots, maker = null }) {
    return this.#request("GET", "/perps/api/quote", {
      params: { trader, market, tenor, side, lots, maker },
    });
  }
  perpsPrepare(payload) { return this.#request("POST", "/perps/api/prepare", { body: payload }); }
  perpsSubmit({ id, signature }) { return this.#request("POST", "/perps/api/submit", { body: { id, signature } }); }
  perpsLanded(signature) { return this.#request("GET", "/perps/api/landed", { params: { signature } }); }
  perpsFaucet(trader) { return this.#request("POST", "/perps/api/faucet", { body: { trader } }); }

  // Partner & Desk API (/perps/api/partner/*)
  partnerMe() { return this.#request("GET", "/perps/api/partner/me", { auth: true }); }
  partnerAccounts() { return this.#request("GET", "/perps/api/partner/accounts", { auth: true }); }
  partnerStatement() { return this.#request("GET", "/perps/api/partner/statement", { auth: true }); }
  partnerBulkPrepare(payload) { return this.#request("POST", "/perps/api/partner/bulk/prepare", { body: payload, auth: true }); }
  partnerBulkSubmit(payload) { return this.#request("POST", "/perps/api/partner/bulk/submit", { body: payload, auth: true }); }
  partnerBulkStatus(batch) { return this.#request("GET", "/perps/api/partner/bulk", { params: { batch }, auth: true }); }

  // KPI Contracts, Ranges & Options RFQ (/api/*)
  kpiContracts() { return this.#request("GET", "/api/contracts"); }
  kpiOptions() { return this.#request("GET", "/api/options"); }
  kpiStakes(taker) { return this.#request("GET", "/api/stakes", { params: { taker } }); }
  kpiGovernance() { return this.#request("GET", "/api/governance"); }
  kpiMakerQuotes({ contract = null } = {}) {
    return this.#request("GET", "/api/maker/quotes", { params: { contract } });
  }
  submitKpiMakerQuote({ maker, contract, side, ask, maxUnits, expiry, signature }) {
    return this.#request("POST", "/api/maker/quotes", {
      body: {
        maker,
        contract,
        side: Math.trunc(Number(side)),
        ask: Math.trunc(Number(ask)),
        max_units: Math.trunc(Number(maxUnits)),
        expiry: Math.trunc(Number(expiry)),
        signature,
      },
    });
  }
  kpiQuoteSingle({ taker, contract, side, units }) {
    return this.#request("POST", "/api/quote", { body: { taker, contract, side, units } });
  }
  kpiQuoteCombo({ taker, legs }) {
    return this.#request("POST", "/api/quote", { body: { taker, legs } });
  }
  kpiEnter({ id, signature = null, signatures = null }) {
    const body = signatures ? { id, signatures } : { id, signature };
    return this.#request("POST", "/api/enter", { body });
  }

  // Strategy Vaults (/vaults/api/*)
  vaultsHealth() { return this.#request("GET", "/vaults/api/health"); }
  vaults() { return this.#request("GET", "/vaults/api/vaults"); }
  vaultHoldings(owner) { return this.#request("GET", "/vaults/api/holdings", { params: { owner } }); }
  vaultPrepare(payload) { return this.#request("POST", "/vaults/api/prepare", { body: payload }); }
  vaultSubmit(payload) { return this.#request("POST", "/vaults/api/submit", { body: payload }); }

  // Public Telemetry & Replay (/data/*)
  zkpiIndices() { return this.#request("GET", "/data/zkpi.json"); }
  day1Markets() { return this.#request("GET", "/data/day1_markets.json"); }
  marketFeed() { return this.#request("GET", "/data/market_feed.json"); }

  /**
   * Opens a WebSocket stream to `/perps/api/stream` (requires Node 22+ or browser `WebSocket`).
   */
  streamMarks({ markets = "all", onFrame, onError = null, onClose = null, WebSocketImpl = globalThis.WebSocket } = {}) {
    if (typeof WebSocketImpl !== "function") {
      throw new Error("WebSocket is not available in this runtime (use Node 22+ or pass WebSocketImpl).");
    }
    const wsUrl = this.baseUrl.replace(/^http/, "ws") + "/perps/api/stream";
    const ws = new WebSocketImpl(wsUrl);
    ws.addEventListener("open", () => {
      if (this.apiKey) ws.send(JSON.stringify({ op: "auth", key: this.apiKey }));
      ws.send(JSON.stringify({ op: "subscribe", markets }));
    });
    ws.addEventListener("message", (event) => {
      try {
        const frame = JSON.parse(String(event.data));
        onFrame?.(frame, ws);
      } catch (err) {
        onError?.(err);
      }
    });
    if (onError) ws.addEventListener("error", onError);
    if (onClose) ws.addEventListener("close", onClose);
    return ws;
  }
}
