// The Start page's logic, kept apart from the DOM so Node tests can verify every goal card,
// venue status line and faucet label without a browser.

import { openWallet, shown, utc } from "../model.js";

export { openWallet, shown };

// One row per devnet service, stating honestly whether it answered and what it carries.
export function venueRows({ perps, contracts, vaults }) {
  const perpsCount = perps?.markets?.length ?? perps?.rows?.length ?? 0;
  const openContracts = (contracts?.contracts ?? []).filter((row) => row.state === "open").length;
  const vaultsCount = vaults?.vaults?.length ?? 0;
  return [
    {
      name: "Perps relayer",
      live: Boolean(perps),
      detail: perps ? `${perpsCount} market${perpsCount === 1 ? "" : "s"} quoted` : "not running",
    },
    {
      name: "Quote service",
      live: Boolean(contracts),
      detail: contracts
        ? (openContracts ? `${openContracts} open contract${openContracts === 1 ? "" : "s"}` : "running, none open")
        : "not running",
    },
    {
      name: "Vaults service",
      live: Boolean(vaults),
      detail: vaults ? `${vaultsCount} vault${vaultsCount === 1 ? "" : "s"} active` : "not running",
    },
  ];
}

function formatIndex(market) {
  if (!market || market.index === null || market.index === undefined) return "not published yet";
  const id = market.card?.id ?? market.id;
  const unit = market.card?.unit ?? market.unit ?? "";
  const decimals = id === "SOL-APY-PERP" ? 2 : 0;
  return `${Number(market.index).toLocaleString("en-US", {
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  })} ${unit}`.trim();
}

// Four goal-driven paths backed only by measured data from zkpi.json and live devnet services.
export function goalCards({ data, contracts, vaults }) {
  const byId = Object.fromEntries((data?.markets ?? []).map((market) => [market.card?.id ?? market.id, market]));
  const apy = byId["SOL-APY-PERP"] ?? null;
  const burn = byId["SOL-REV-PERP"] ?? null;
  const tips = byId["JITO-MEV-PERP"] ?? null;
  const open = (contracts?.contracts ?? []).filter((row) => row.state === "open");
  const nextSettle = open
    .map((row) => Number(row.settles_on))
    .filter((value) => Number.isFinite(value) && value > 0)
    .sort((a, b) => a - b)[0] ?? null;
  const vaultCount = vaults?.vaults?.length ?? 0;
  const epoch = data?.epoch ?? null;

  return [
    {
      tag: "Staking return",
      title: "Hedge Solana staking return",
      body: "Take a short position on SOL-APY-PERP, inspect capped option strikes, or use the automated Validator Yield Lock strategy vault.",
      stat: apy
        ? `SOL-APY-PERP now ${formatIndex(apy)} (collar ${apy.collar.floor} to ${apy.collar.cap})`
        : "Staking return index not published yet.",
      links: [
        { label: "Short SOL-APY-PERP", href: "../perps/#SOL-APY-PERP/7E/sell" },
        { label: "Strategy vaults", href: "../strategies/" },
        { label: "Option chains", href: "../options/" },
      ],
    },
    {
      tag: "Network activity",
      title: "Trade Solana burn and MEV",
      body: "Trade collared scalar perps on epoch fee burn and Jito validator tips, priced on a convex house curve with no order book.",
      stat: burn && tips
        ? `Burn ${formatIndex(burn)} · Tips ${formatIndex(tips)}`
        : "Burn and tips indices not published yet.",
      links: [
        { label: "Trade SOL-REV-PERP", href: "../perps/#SOL-REV-PERP/7E" },
        { label: "Trade JITO-MEV-PERP", href: "../perps/#JITO-MEV-PERP/7E" },
      ],
    },
    {
      tag: "Earnings Friday",
      title: "Take a weekly binary or range view",
      body: "Each contract locks 1.00 test USDC per unit in escrow on chain and settles directly on measured epoch sums after the challenge window.",
      stat: open.length
        ? `${open.length} open contract${open.length === 1 ? "" : "s"}${nextSettle ? ` · next settles after ${utc(nextSettle)}` : ""}`
        : (contracts ? "Quote service is live; no contract is open right now." : "Quote service is not running."),
      links: [
        { label: "Open Earnings Friday", href: "../#friday" },
        { label: "Top-30 protocols", href: "../protocols/" },
        { label: "Inspect options", href: "../options/" },
      ],
    },
    {
      tag: "Audit & replay",
      title: "Verify every number from Solana",
      body: "Every observation is read from Solana mainnet with no key, stored with its SHA-256 hash, and replayable locally with one command.",
      stat: epoch !== null
        ? `Published through epoch ${epoch}${vaultCount ? ` · ${vaultCount} strategy vaults live` : ""}`
        : "No epoch published yet.",
      links: [
        { label: "Read methodology", href: "../#methodology" },
        { label: "Open portfolio", href: "../portfolio/" },
      ],
    },
  ];
}

export function faucetLabel({ wallet, perps, busy }) {
  if (busy) return "Sending test USDC…";
  if (!wallet) return "No browser key";
  if (!perps) return "Faucet offline";
  const amount = perps.faucet_tokens ? shown(BigInt(perps.faucet_tokens), 0) : null;
  return amount ? `Get ${amount} test USDC` : "Get test USDC";
}

// ─── Interactive 5-goal sizer & 4-step guided checklist (Front-End Build Spec §5.1) ───

export const PLAN_GOALS = [
  {
    id: "staking_return",
    label: "Lock staking return",
    primaryInput: { key: "solStaked", label: "SOL staked", defaultValue: 5000, unit: "SOL" },
    secondaryInput: { key: "months", label: "Months to lock", defaultValue: 6, unit: "months" },
    alternative: { label: "Validator Yield Lock vault", href: "../strategies/" },
    routeHref: "../perps/#SOL-APY-PERP/7E",
  },
  {
    id: "treasury_runway",
    label: "Protect treasury runway",
    primaryInput: { key: "dailyFees", label: "Daily fee income", defaultValue: 10000, unit: "USDC / day" },
    protocolSelect: [
      { id: "SOL-BURN", label: "Solana L1 Fee Burn (SOL-BURN)" },
      { id: "RAY-USDC-7E", label: "Raydium Treasury USDC (RAY-USDC-7E)" },
      { id: "JUP-BUYBACK-7E", label: "Jupiter Buyback (JUP-BUYBACK-7E)" },
      { id: "JITO-TIP", label: "Jito MEV Tips (JITO-TIP)" },
    ],
    alternative: null,
    routeHref: "../perps/#SOL-REV-PERP/7E",
  },
  {
    id: "hold_revenue",
    label: "Hold Solana revenue, not tokens",
    primaryInput: { key: "depositUsdc", label: "Allocation", defaultValue: 25000, unit: "test USDC" },
    alternative: null,
    routeHref: "../strategies/",
  },
  {
    id: "mev_premium",
    label: "Earn option premium on MEV tips",
    primaryInput: { key: "depositUsdc", label: "Collateral amount", defaultValue: 15000, unit: "test USDC" },
    alternative: null,
    routeHref: "../options/",
  },
  {
    id: "portfolio_cover",
    label: "Protect a Solana exposure",
    primaryInput: { key: "exposureUsdc", label: "Solana exposure", defaultValue: 100000, unit: "USDC" },
    alternative: null,
    routeHref: "../perps/#JITO-MEV-PERP/7E",
  },
];

export const CHECKLIST_STEPS = [
  { id: "shield", label: "1. Connect browser key and shield test USDC" },
  { id: "goal", label: "2. Pick a goal and size the plan below" },
  { id: "quote", label: "3. Request a firm quote on the matching market" },
  { id: "observer", label: "4. Switch to Others see to confirm your fields stay sealed" },
];

function fmtUsdc(n) {
  const sign = n < 0 ? "-" : "";
  return `${sign}${Math.abs(n).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 })} test USDC`;
}

export function sizeGoalPlan(goalId, inputs = {}, liveIndices = {}) {
  const apy = Number(liveIndices.apy ?? 5.04);
  const solPrice = Number(liveIndices.solPrice ?? 180);
  const assumption = `Assumption: reference SOL price ${solPrice.toFixed(0)} USDC and live index ${apy.toFixed(2)}% a year (labelled devnet sizing reference).`;

  if (goalId === "staking_return") {
    const sol = Math.max(10, Number(inputs.solStaked) || 5000);
    const months = Math.max(1, Math.min(24, Number(inputs.months) || 6));
    const baseIncome = sol * solPrice * (apy / 100) * (months / 12);
    const notional = Math.round(baseIncome * 2);
    const margin = Math.round(notional / 4);
    const scenarios = [
      { label: "Index falls 20%", rate: (apy * 0.8).toFixed(2) + "%", unhedged: baseIncome * 0.8, hedge: baseIncome * 0.2 },
      { label: "Index stays flat", rate: apy.toFixed(2) + "%", unhedged: baseIncome, hedge: 0 },
      { label: "Index rises 20%", rate: (apy * 1.2).toFixed(2) + "%", unhedged: baseIncome * 1.2, hedge: -baseIncome * 0.2 },
    ].map((s) => ({ ...s, total: s.unhedged + s.hedge }));
    return {
      headline: `Short SOL-APY-PERP at 4x (${fmtUsdc(notional)} notional, ${fmtUsdc(margin)} initial margin)`,
      maxLoss: fmtUsdc(margin),
      sentences: [
        `Opens a sealed short on SOL-APY-PERP sized to ${sol.toLocaleString("en-US")} staked SOL over ${months} months.`,
        `Locks ${fmtUsdc(margin)} in shielded margin; collar caps worst-case move at 7.20%.`,
        "Positions route privately through the Privacy Ring; only shielding crossings are public on Solana.",
      ],
      assumption,
      scenarios: scenarios.map((s) => ({
        caseLabel: `${s.label} (${s.rate})`,
        unhedged: fmtUsdc(s.unhedged),
        hedge: fmtUsdc(s.hedge),
        total: fmtUsdc(s.total),
      })),
      href: "../perps/#SOL-APY-PERP/7E",
      ctaLabel: "Open SOL-APY-PERP privately",
    };
  }

  if (goalId === "treasury_runway") {
    const daily = Math.max(100, Number(inputs.dailyFees) || 10000);
    const proto = String(inputs.protocol || "SOL-BURN");
    const monthFees = daily * 30;
    const premium = Math.round(monthFees * 0.08);
    const scenarios = [
      { label: "Fees drop 40%", unhedged: monthFees * 0.6, hedge: monthFees * 0.32 - premium },
      { label: "Fees flat", unhedged: monthFees, hedge: -premium },
      { label: "Fees rise 30%", unhedged: monthFees * 1.3, hedge: -premium },
    ].map((s) => ({ ...s, total: s.unhedged + s.hedge }));
    return {
      headline: `Buy floored puts on ${proto} (${fmtUsdc(premium)} fixed cost)`,
      maxLoss: fmtUsdc(premium),
      sentences: [
        `Buys 30-day floored downside protection on ${proto} covering ${fmtUsdc(daily)} daily fee income.`,
        `Most you can lose is the ${fmtUsdc(premium)} paid upfront; no liquidation risk.`,
        "Settles directly from Solana L1 observations with zero external price feed.",
      ],
      assumption: `Assumption: 30-day horizon and 8% indicative option cost on ${proto} (illustrative until a maker quote arrives).`,
      scenarios: scenarios.map((s) => ({
        caseLabel: s.label,
        unhedged: fmtUsdc(s.unhedged),
        hedge: fmtUsdc(s.hedge),
        total: fmtUsdc(s.total),
      })),
      href: proto === "SOL-BURN" ? "../perps/#SOL-REV-PERP/7E"
        : proto === "JITO-TIP" ? "../perps/#JITO-MEV-PERP/7E"
          : `../perps/#${encodeURIComponent(proto)}/7E`,
      ctaLabel: `Open ${proto} privately`,
    };
  }

  if (goalId === "hold_revenue") {
    const dep = Math.max(100, Number(inputs.depositUsdc) || 25000);
    const scenarios = [
      { label: "Network fees -25%", unhedged: dep, hedge: -dep * 0.25 },
      { label: "Network fees flat", unhedged: dep, hedge: 0 },
      { label: "Network fees +35%", unhedged: dep, hedge: dep * 0.35 },
    ].map((s) => ({ ...s, total: s.unhedged + s.hedge }));
    return {
      headline: `Equal-Weight Basket Strategy Vault (${fmtUsdc(dep)} queued deposit)`,
      maxLoss: fmtUsdc(dep),
      sentences: [
        `Queues ${fmtUsdc(dep)} into the permissionless 1x Equal-Weight Basket vault across core Solana indices.`,
        "No manager key can withdraw vault cash; deposits and withdrawals settle at the published epoch index.",
        "Weekly withdrawals are subject to the 25% settlement gate.",
      ],
      assumption: "Assumption: 1x unlevered exposure across published Solana indices; deposits enter at next epoch settlement.",
      scenarios: scenarios.map((s) => ({
        caseLabel: s.label,
        unhedged: fmtUsdc(s.unhedged),
        hedge: fmtUsdc(s.hedge),
        total: fmtUsdc(s.total),
      })),
      href: "../strategies/",
      ctaLabel: "Open Strategy Vaults",
    };
  }

  if (goalId === "mev_premium") {
    const dep = Math.max(100, Number(inputs.depositUsdc) || 15000);
    const prem = dep * 0.06;
    const scenarios = [
      { label: "Jito tips stay inside range", unhedged: dep, hedge: prem },
      { label: "Jito tips breach strike by 50%", unhedged: dep, hedge: prem - dep * 0.35 },
      { label: "Jito tips hit option cap", unhedged: dep, hedge: prem - dep * 0.7 },
    ].map((s) => ({ ...s, total: s.unhedged + s.hedge }));
    return {
      headline: `Write capped JITO-TIPS-OPT-7E calls (${fmtUsdc(dep)} full collar backing)`,
      maxLoss: fmtUsdc(dep),
      sentences: [
        `Locks ${fmtUsdc(dep)} in escrow to write capped Jito tip calls backed to 1.00 test USDC per unit.`,
        "Capped payoff structure bounds maximum payout inside the strike-to-cap corridor.",
        "Settles automatically from finalized Jito tip distribution observations.",
      ],
      assumption: "Assumption: indicative 6% weekly written premium (replaced by live maker quote on the options chain).",
      scenarios: scenarios.map((s) => ({
        caseLabel: s.label,
        unhedged: fmtUsdc(s.unhedged),
        hedge: fmtUsdc(s.hedge),
        total: fmtUsdc(s.total),
      })),
      href: "../options/",
      ctaLabel: "Open Option Chains",
    };
  }

  // portfolio_cover
  const exp = Math.max(1000, Number(inputs.exposureUsdc) || 100000);
  const prem = Math.round(exp * 0.045);
  const scenarios = [
    { label: "Solana activity -40%", unhedged: exp * 0.6, hedge: exp * 0.28 - prem },
    { label: "Solana activity flat", unhedged: exp, hedge: -prem },
    { label: "Solana activity +30%", unhedged: exp * 1.3, hedge: -prem },
  ].map((s) => ({ ...s, total: s.unhedged + s.hedge }));
  return {
    headline: `Protective puts on SOL-BURN & JITO-TIP (${fmtUsdc(prem)} fixed cost)`,
    maxLoss: fmtUsdc(prem),
    sentences: [
      `Sizes downside protection against ${fmtUsdc(exp)} of Solana ecosystem exposure using collared KPI markets.`,
      `Maximum downside on the hedge leg is strictly capped at ${fmtUsdc(prem)}.`,
      "Executes privately inside the Privacy Ring so large hedges are not telegraphed on chain.",
    ],
    assumption: "Assumption: 4.5% indicative protective put cost across SOL-BURN and JITO-TIP indices.",
    scenarios: scenarios.map((s) => ({
      caseLabel: s.label,
      unhedged: fmtUsdc(s.unhedged),
      hedge: fmtUsdc(s.hedge),
      total: fmtUsdc(s.total),
    })),
    href: "../perps/#JITO-MEV-PERP/7E",
    ctaLabel: "Open Private Hedge",
  };
}
