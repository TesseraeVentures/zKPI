// Pure logic for the Solana KPI markets catalog (9 collared L1 markets across network
// fundamentals and ecosystem adoption), kept apart from DOM calls for direct Node testing.

import { inCollar, millionths, shown } from "./model.js";

export const DAY1_TABS = [
  { id: "all", label: "All markets (9)" },
  { id: "flagship", label: "Featured (3)" },
  { id: "fundamentals", label: "Network & Validator (5)" },
  { id: "narratives", label: "Ecosystem & RWA (4)" },
];

export function categoryLabel(track) {
  return track === "fundamentals" ? "Network & Validator" : "Ecosystem & RWA";
}

export function filterDay1Markets(markets, filter = "all") {
  const list = Array.isArray(markets) ? markets : [];
  if (filter === "flagship") return list.filter((m) => m.flagship === true);
  if (filter === "fundamentals" || filter === "narratives") {
    return list.filter((m) => m.track === filter);
  }
  return list;
}

export function day1PlacesFor(unit) {
  const u = String(unit || "").toLowerCase();
  if (u.includes("m sol") || u.includes("m usd")) return 2;
  if (u.includes("bps")) return 1;
  return 2;
}

export function formatDay1Value(text, unit) {
  if (text === null || text === undefined) return "none";
  return shown(millionths(String(text)), day1PlacesFor(unit));
}

export function day1CollarPercent(market) {
  if (!market?.latest?.index || !market?.collar) return 50;
  return Number((inCollar(market.latest.index, market.collar.floor, market.collar.cap) * 100).toFixed(1));
}

export function day1Summary(doc) {
  const s = doc?.summary ?? {
    total_suites: 0,
    track_a_fundamentals: 0,
    track_b_narratives: 0,
    flagship_live_slate: [],
  };
  return {
    total: s.total_suites,
    fundamentals: s.track_a_fundamentals,
    narratives: s.track_b_narratives,
    flagship: s.flagship_live_slate ?? [],
  };
}

export function proMarketRows(markets) {
  const list = Array.isArray(markets) ? markets : [];
  return list.map((market) => {
    const figure = (text) => formatDay1Value(text, market.unit);
    const q = market.quote;
    const hasQuote = q && q.bid !== null && q.ask !== null;
    const bidText = hasQuote ? figure(q.bid) : "paused";
    const askText = hasQuote ? figure(q.ask) : "paused";
    let spreadText = "paused";
    if (hasQuote) {
      const mid = Number(q.mid);
      const spread = Number(q.spread);
      if (Number.isFinite(mid) && Math.abs(mid) > 1e-6 && Number.isFinite(spread)) {
        const bps = Math.round((spread / Math.abs(mid)) * 10000);
        spreadText = `${bps} bps`;
      } else {
        spreadText = `${figure(q.spread)} ${market.unit}`;
      }
    }
    const perpTarget = market.linked_card || market.id;
    return {
      id: market.id,
      title: market.title,
      trackLabel: categoryLabel(market.track),
      flagship: Boolean(market.flagship),
      unit: market.unit,
      epoch: market.latest?.epoch ?? "pending",
      indexText: figure(market.latest?.index),
      latestObsText: figure(market.latest?.observation),
      collarText: `${figure(market.collar.floor)} to ${figure(market.collar.cap)}`,
      collarPct: `${day1CollarPercent(market)}%`,
      bidText,
      askText,
      spreadText,
      binaryText: market.binary?.ticker ? `${market.binary.ticker} (${market.binary.cadence})` : "Perp only",
      inputHash: (market.latest?.input_sha256 ?? "none").slice(0, 12),
      replayCommand: market.replay_command,
      privateHref: `private/?market=${encodeURIComponent(market.id)}`,
      perpHref: `perps/#${perpTarget}/7E`,
    };
  });
}
