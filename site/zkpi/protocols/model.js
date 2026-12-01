// Pure data logic for the top-30 Solana protocol revenue board, kept apart from the DOM
// so Node tests can check filtering, formatting and status wording directly.

import { historyLine, millionths, shown } from "../model.js";

export { historyLine };

export function unitGroup(unit) {
  if (unit === "SOL") return "SOL";
  if (unit === "USDC") return "USDC";
  return "Tokens";
}

export function formatAmount(decimalText, unit) {
  if (decimalText === null || decimalText === undefined) return "–";
  const value = millionths(decimalText);
  const abs = value < 0n ? -value : value;
  const places = abs >= 100_000_000n ? 0 : 2;
  return `${shown(value, places)} ${unit}`;
}

export function statusBadge(entry) {
  if (entry.status === "ready") {
    return { text: `READY · ${entry.epochs_observed} EPOCHS`, cls: "is-ready" };
  }
  if (entry.status === "collecting") {
    return { text: `COLLECTING · ${entry.contiguous_epochs}/${entry.epochs_needed}`, cls: "" };
  }
  return { text: "WAITING", cls: "is-waiting" };
}

export function filterProtocols(entries, { status = "all", unit = "all", query = "" } = {}) {
  const needle = query.trim().toLowerCase();
  return entries.filter((entry) => {
    if (status !== "all" && entry.status !== status) return false;
    if (unit !== "all" && unitGroup(entry.unit) !== unit) return false;
    if (!needle) return true;
    const haystack = [
      entry.protocol,
      entry.ticker,
      entry.id,
      entry.category,
      entry.title,
      entry.unit,
      ...(entry.verification?.accounts ?? []),
    ].join(" ").toLowerCase();
    return haystack.includes(needle);
  });
}

export function summaryItems(doc) {
  const counts = doc?.summary ?? { measures: 0, protocols: 0, ready: 0, collecting: 0 };
  return [
    { label: "Exact L1 measures", value: String(counts.measures) },
    { label: "Solana protocols", value: String(counts.protocols) },
    { label: "Ready for contracts", value: String(counts.ready) },
    { label: "Collecting history", value: String(counts.collecting) },
  ];
}
