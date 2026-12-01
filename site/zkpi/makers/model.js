// Pure logic for the zKPI Maker Desk (/makers/), kept apart from DOM calls for Node tests.

export const MAKER_VISIBILITY = {
  sees: [
    "Each incoming quote request routed to your desk (market, side, size, structure, and countdown).",
    "Your own quoted prices, fills, net inventory per market, and spread earned.",
  ],
  neverSees: [
    "The taker's Solana wallet address or shielded account identity (always sealed).",
    "Any rival maker's quote price, inventory, or win/loss history.",
    "Any position or vault balance that is not part of your own desk.",
  ],
  operatorNote:
    "The whether.market matching engine sees every quote request and maker quote to rank prices and route fills.",
};

export function suggestedPrice({ mid, side, product = "perp", markups = { perpBps: 35, binaryCents: 3, optionBps: 50 } }) {
  const m = Number(mid);
  if (!Number.isFinite(m) || m <= 0) return "";
  if (product === "binary") {
    const delta = (Number(markups.binaryCents) || 3) / 100;
    const raw = side === "buy" ? Math.min(0.97, m + delta) : Math.max(0.03, m - delta);
    return raw.toFixed(4);
  }
  const bps = product === "option" ? Number(markups.optionBps) || 50 : Number(markups.perpBps) || 35;
  const mult = side === "buy" ? 1 + bps / 10_000 : 1 - bps / 10_000;
  return (m * mult).toFixed(2);
}

// Merge newly arriving requests without overwriting any price the maker has already typed.
export function mergeRequests(existing, incoming, markups) {
  const typedById = new Map(existing.map((r) => [r.id, r.draftPrice]));
  return incoming.map((req) => ({
    ...req,
    draftPrice: typedById.has(req.id)
      ? typedById.get(req.id)
      : suggestedPrice({ mid: req.mid, side: req.side, product: req.product, markups }),
  }));
}

export function applyQuoteFill(inventoryMap, { market, takerSide, lots, fillPrice, mid }) {
  const next = { ...inventoryMap };
  const signedLots = takerSide === "buy" ? -Number(lots) : Number(lots);
  const prev = next[market] ?? { market, netLots: 0, avgPrice: 0, fills: 0 };
  const netLots = Number((prev.netLots + signedLots).toFixed(3));
  const spreadPerLot = Math.abs(Number(fillPrice) - Number(mid));
  const spreadEarned = Number((spreadPerLot * Number(lots)).toFixed(2));
  next[market] = {
    market,
    netLots,
    avgPrice: Number(fillPrice),
    fills: prev.fills + 1,
  };
  return { inventory: next, spreadEarned };
}

export function deskStats(recent) {
  const seen = recent.length;
  const quoted = recent.filter((r) => r.outcome === "won" || r.outcome === "lost").length;
  const filled = recent.filter((r) => r.outcome === "won").length;
  const spreadEarned = recent
    .filter((r) => r.outcome === "won")
    .reduce((acc, r) => acc + Number(r.spreadEarned || 0), 0);
  return {
    seen,
    quoted,
    filled,
    fillRate: quoted > 0 ? `${((filled / quoted) * 100).toFixed(0)}%` : "0%",
    spreadEarned: `${spreadEarned.toFixed(2)} test USDC`,
  };
}

export function sampleRequestsFromMarkets(markets = []) {
  const pick = (id, fallbackMid) => {
    const found = markets.find((m) => m.id === id);
    return found?.latest?.index ? Number(found.latest.index) : fallbackMid;
  };
  return [
    {
      id: "REQ-901",
      market: "JITO-TIP",
      product: "perp",
      side: "buy",
      lots: 2.0,
      mid: pick("JITO-TIP", 1478.55),
      unit: "SOL / epoch",
      ttlSeconds: 28,
      state: "open",
      simulated: true,
    },
    {
      id: "REQ-902",
      market: "SOL-SOFR",
      product: "perp",
      side: "sell",
      lots: 5.0,
      mid: pick("SOL-SOFR", 864.51),
      unit: "bps APR",
      ttlSeconds: 24,
      state: "open",
      simulated: true,
    },
    {
      id: "REQ-903",
      market: "PRIV-TX",
      product: "perp",
      side: "buy",
      lots: 3.0,
      mid: pick("PRIV-TX", 345.32),
      unit: "bps tx share",
      ttlSeconds: 30,
      state: "open",
      simulated: true,
    },
  ];
}

export function liveRequestsFromDevnet({ contractsPayload = null, perpsPayload = null, markets = [] } = {}) {
  const liveContracts = contractsPayload?.test_tokens === true && Array.isArray(contractsPayload.contracts)
    ? contractsPayload.contracts
    : [];
  const livePerps = perpsPayload?.test_tokens === true && Array.isArray(perpsPayload.rows)
    ? perpsPayload.rows
    : [];

  const live = [];
  for (const row of livePerps.slice(0, 4)) {
    const mid = Number(row.mark ?? row.index ?? row.fair ?? 0);
    if (!Number.isFinite(mid) || mid <= 0) continue;
    const id = row.market || row.id || "PERP";
    const meta = markets.find((m) => m.id === id || (m.aliases || []).includes(id) || m.linked_card === id);
    live.push({
      id: `LIVE-${id}`,
      market: meta?.id || id,
      product: "perp",
      side: "buy",
      lots: 2.0,
      mid,
      unit: meta?.unit || "index units",
      ttlSeconds: 30,
      state: "open",
      simulated: false,
    });
  }
  for (const c of liveContracts.slice(0, 3)) {
    const yes = Number(c.yes ?? c.ask_yes ?? 0.5);
    const mid = Number.isFinite(yes) && yes > 0 && yes < 1 ? yes : 0.5;
    const marketId = c.card || c.id || "CONTRACT";
    live.push({
      id: `RFQ-${String(c.contract || marketId).slice(0, 6)}`,
      market: marketId,
      product: "binary",
      side: "buy",
      lots: 10,
      mid,
      unit: "test USDC / unit",
      ttlSeconds: Number(contractsPayload.quote_secs) || 30,
      state: "open",
      simulated: false,
    });
  }

  if (live.length > 0) {
    return {
      live: true,
      sourceLabel: "DEVNET STREAM",
      note: `Live Solana devnet quote stream active (${live.length} open eRFQ channels; taker identities stay sealed).`,
      requests: live,
    };
  }
  return {
    live: false,
    sourceLabel: "PRACTICE STREAM",
    note: "Sample devnet practice stream active (labelled simulated until the live eRFQ service answers).",
    requests: sampleRequestsFromMarkets(markets),
  };
}
