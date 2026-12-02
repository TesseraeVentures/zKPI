// Pure logic for the zKPI Privacy Ring page: circuit catalog, privacy boundary disclosure,
// status cards, and private perp/contract summaries. No network calls or DOM access here.

export const PRIVACY_BOUNDARY = {
  hidden: [
    {
      title: "Member identity",
      detail: "Your Solana address never appears in any perp trade, contract entry, settlement claim, or liquidation.",
    },
    {
      title: "Deposit to trade link",
      detail: "Shielded notes sit in Helius's shielded pool tree so observers cannot link a deposit to a later trade.",
    },
    {
      title: "Cross-position link",
      detail: "Every perp position and contract stake uses a fresh close key commitment, so two trades by one member do not share an identifier.",
    },
    {
      title: "Free balance and slot list",
      detail: "Your free shielded test USDC balance and your list of up to 16 active commitments live inside your encrypted account note.",
    },
  ],
  public: [
    {
      title: "Trade terms and contract sides",
      detail: "Market or contract address, side, size, limit or quote price, margin, and escrow cost are stated in the clear on Solana.",
    },
    {
      title: "Authority note openings",
      detail: "Position and contract commitments and blindings are stated in instruction data so any keeper can liquidate under-margined perps and anyone can check solvency.",
    },
    {
      title: "Venue proving visibility",
      detail: "When the ring service generates proofs on your behalf, it sees the request's notes and nullifier secret, never your seed or signing key.",
    },
    {
      title: "Selective auditor proof",
      detail: "If you export an account proof to an auditor, they receive the account note's nullifier and can see when that note is next spent.",
    },
  ],
};

export const CIRCUITS = [
  { name: "Open account", scope: "Account", tag: "Tag 6", detail: "Creates one shielded account note per member tag with an empty 16-slot commitment list." },
  { name: "Top up account", scope: "Account", tag: "Tag 7", detail: "Merges a shielded plain USDC note into the member's existing account note without altering its list." },
  { name: "Withdraw", scope: "Account", tag: "Tag 8", detail: "Moves free shielded USDC out of the account note to a plain note or a public Solana token account." },
  { name: "Open perp position", scope: "Perps", tag: "Tag 9", detail: "Locks exact initial margin in an authority-owned position note, adds its commitment to the list, and pays the taker fee via TradeRing." },
  { name: "Close perp position", scope: "Perps", tag: "Tag 10", detail: "Opens the commitment with the member's close secret, settles PnL and fee via CloseRing, and removes the commitment from the list." },
  { name: "Adjust perp margin", scope: "Perps", tag: "Tag 11", detail: "Adds or removes margin between the account note and position note while enforcing initial margin and mark equity rules." },
  { name: "Liquidate perp", scope: "Keeper", tag: "Tag 12", detail: "Allows any keeper to partially liquidate an unhealthy position at the mark without learning the member's identity." },
  { name: "End perp", scope: "Keeper", tag: "Tag 12 / 14", detail: "Closes a whole liquidated or auto-reduced position into a settlement note claimable only by the original member." },
  { name: "Claim settlement", scope: "Perps", tag: "Tag 13", detail: "Credits a keeper settlement note into the member's account note and clears its commitment slot." },
  { name: "Enter contract", scope: "Contracts", tag: "Tag 16", detail: "6,919 R1CS constraints. Pays contract cost plus fee into program/kpi Escrow via EnterRing and records an authority-owned contract note (amount 0)." },
  { name: "Claim or refund contract", scope: "Contracts", tag: "Tag 17", detail: "6,873 R1CS constraints. Nullifies the contract note, frees its list slot, and credits settled binary, range, slope, or refund payouts via ClaimRing or RefundRing." },
  { name: "Auditor proof", scope: "Compliance", tag: "Off chain", detail: "Proves account balance and complete list membership against the pool Merkle roots without spending the account note." },
];

export function ringStatusCards(health, info) {
  const live = Boolean(health && info);
  return [
    {
      label: "Ring service",
      value: live ? "LIVE" : "NOT RUNNING",
      detail: live ? `Slot ${health.slot ?? "unknown"}` : "Waiting for devnet ring venue deployment",
      ok: live,
    },
    {
      label: "Ring program",
      value: info?.ring_program ? shortKey(info.ring_program) : "Not deployed yet",
      detail: info?.ring_program ?? "Built and tested locally; awaits Ben's devnet key ceremony",
      ok: Boolean(info?.ring_program),
    },
    {
      label: "Perps CPI target",
      value: info?.perps_program ? shortKey(info.perps_program) : "AjPKHJ…btKnw",
      detail: info?.perps_program ?? "program/collateral (TradeRing / CloseRing / LiquidateRing / ReduceRing)",
      ok: true,
    },
    {
      label: "Contracts CPI target",
      value: info?.kpi_program ? shortKey(info.kpi_program) : "EbDR1m…XftGv",
      detail: info?.kpi_program ?? "program/kpi (EnterRing / ClaimRing / RefundRing)",
      ok: true,
    },
  ];
}

export function shortKey(key) {
  const text = String(key || "");
  if (text.length <= 14) return text;
  return `${text.slice(0, 6)}…${text.slice(-5)}`;
}

export function perpSummaryRows(zkpiData, day1Data = null) {
  if (day1Data?.markets?.length) {
    const rows = day1Data.markets.map((market) => {
      const target = market.linked_card || market.id;
      return {
        id: market.id,
        title: market.flagship ? `${market.title} (Featured)` : market.title,
        index: market.latest?.index ?? "none",
        unit: market.unit,
        collar: `${market.collar.floor} to ${market.collar.cap}`,
        href: `../perps/#${encodeURIComponent(target)}/7E`,
      };
    });
    const seen = new Set(day1Data.markets.flatMap((m) => [m.id, m.linked_card].filter(Boolean)));
    for (const market of zkpiData?.markets ?? []) {
      if (seen.has(market.card.id)) continue;
      rows.push({
        id: market.card.id,
        title: market.card.title,
        index: market.index,
        unit: market.card.unit,
        collar: `${market.collar.floor} to ${market.collar.cap}`,
        href: `../perps/#${encodeURIComponent(market.card.id)}/7E`,
      });
    }
    return rows;
  }
  const markets = zkpiData?.markets ?? [];
  return markets.map((market) => ({
    id: market.card.id,
    title: market.card.title,
    index: market.index,
    unit: market.card.unit,
    collar: `${market.collar.floor} to ${market.collar.cap}`,
    href: `../perps/#${encodeURIComponent(market.card.id)}/7E`,
  }));
}

export function contractSummaryRows(zkpiData, liveContracts) {
  const liveByKey = new Map();
  for (const row of liveContracts?.contracts ?? []) {
    liveByKey.set(`${row.card}/${row.last_epoch}`, row);
  }
  const rows = [];
  for (const entry of zkpiData?.contracts ?? []) {
    const first = entry.contracts?.[0];
    const live = first ? liveByKey.get(`${first.card}/${first.last_epoch}`) : null;
    rows.push({
      id: entry.card.id,
      title: entry.card.title,
      kind: entry.kind,
      status: entry.status,
      window: first ? `Epochs ${first.first_epoch} to ${first.last_epoch}` : "Pending window",
      state: live?.state ?? entry.status,
      href: entry.card.id.includes("OPT") ? "../options/" : "../#friday",
    });
  }
  return rows;
}
