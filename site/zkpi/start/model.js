// The Start page's logic, kept apart from the DOM so Node tests can verify every goal card,
// venue status line and faucet label without a browser.

import { openWallet, shown, utc } from "../model.js";

export { openWallet, shown };

// One row per devnet service, stating honestly whether it answered and what it carries.
export function venueRows({ perps, contracts, vaults }) {
  const perpsCount = perps?.markets?.length ?? 0;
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
  const decimals = market.id === "SOL-APY-PERP" ? 2 : 0;
  return `${Number(market.index).toLocaleString("en-US", {
    minimumFractionDigits: decimals,
    maximumFractionDigits: decimals,
  })} ${market.unit}`;
}

// Four goal-driven paths backed only by measured data from zkpi.json and live devnet services.
export function goalCards({ data, contracts, vaults }) {
  const byId = Object.fromEntries((data?.markets ?? []).map((market) => [market.id, market]));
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
