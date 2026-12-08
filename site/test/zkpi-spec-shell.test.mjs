import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  VIEW_OBSERVER,
  VIEW_OWNER,
  buildDisclosureReport,
  chainRecordRows,
  computeAccountSummary,
  deriveAlerts,
  fieldRenderState,
  sealWidthClass,
} from "../zkpi/shell.js";
import { CHECKLIST_STEPS, PLAN_GOALS, sizeGoalPlan } from "../zkpi/start/model.js";
import {
  MAKER_VISIBILITY,
  applyQuoteFill,
  deskStats,
  liveRequestsFromDevnet,
  mergeRequests,
  sampleRequestsFromMarkets,
  suggestedPrice,
} from "../zkpi/makers/model.js";
import { proMarketRows } from "../zkpi/day1-model.js";
import {
  buildVerifySteps,
  canonicalManifestPayload,
  replayAllMarkets,
  sha256Hex,
} from "../zkpi/verify-model.js";
import {
  WALLET_MODE_BROWSER,
  WALLET_MODE_EXTERNAL,
  connectExternalProvider,
  detectExternalWallets,
  disconnectExternalProvider,
  formatWalletLabel,
  shortAddress,
} from "../zkpi/wallet-connect.js";

const read = (rel) => readFileSync(new URL(`../${rel}`, import.meta.url), "utf8");

test("three-state privacy rendering maps Public, Sealed, and Revealed accurately", () => {
  assert.equal(fieldRenderState("public", VIEW_OWNER), "public");
  assert.equal(fieldRenderState("public", VIEW_OBSERVER), "public");
  assert.equal(fieldRenderState("sealed", VIEW_OWNER), "revealed");
  assert.equal(fieldRenderState("sealed", VIEW_OBSERVER), "sealed");
  assert.equal(sealWidthClass("sm"), "is-sm");
  assert.equal(sealWidthClass("md"), "is-md");
  assert.equal(sealWidthClass("lg"), "is-lg");
});

test("computeAccountSummary aggregates locked margin and unrealised PnL across shielded perps, options, and public positions", () => {
  const summary = computeAccountSummary({
    ringFunds: { balance: "491.32", waiting: "0.00" },
    ringPositions: [
      { market: "JITO-MEV-PERP", tenor: "14d", side: "buy", lots: "2.000", entry: "1400.000000", margin: "50.000000", state: "open", can: ["close", "margin"] },
    ],
    ringContracts: [
      { contract: "opt1", kind: "slope", side: 1, units: 10, price: "0.243209", cost: "2.432090", state: "open" },
    ],
    marks: [
      { market: "JITO-MEV-PERP", tenor: "14d", mark: 1410_000_000, point_value: 1_000_000 },
    ],
    accountPositions: [
      { market: "SOL-REV-PERP", margin: 25_000_000, pnl: -3_500_000 },
    ],
    liveOptions: [
      { contract: "opt1", state: "open", sides: [{ side: 0, ask: "0.700000" }, { side: 1, ask: "0.343209" }] },
    ],
    publicMarketCount: 9,
  });
  assert.equal(summary.freeShielded, "491.32 test USDC");
  assert.equal(summary.lockedMargin, "77.43 test USDC");
  assert.equal(summary.unrealisedPnl, "+17.50 test USDC");
  assert.equal(summary.openSlots, 1);
});

test("alerts derive near-liquidation, settling-soon, and low-balance warnings and hide in observer view", () => {
  const ownerAlerts = deriveAlerts({
    positions: [{ market: "JITO-TIP", index: 1000, liquidation: 940 }],
    contracts: [{ card: "SOL-BURN-7E", settles_on: 1_800_010_000 }],
    freeShieldedUsdc: 20,
    lowBalanceFloor: 50,
    nowSeconds: 1_800_000_000,
    view: VIEW_OWNER,
  });
  assert.equal(ownerAlerts.visible, true);
  assert.equal(ownerAlerts.count, 3);
  assert.deepEqual(
    ownerAlerts.items.map((i) => i.kind),
    ["near_liquidation", "settling_soon", "low_free_balance"],
  );

  const observerAlerts = deriveAlerts({
    positions: [{ market: "JITO-TIP", index: 1000, liquidation: 940 }],
    contracts: [{ card: "SOL-BURN-7E", settles_on: 1_800_010_000 }],
    freeShieldedUsdc: 20,
    nowSeconds: 1_800_000_000,
    view: VIEW_OBSERVER,
  });
  assert.equal(observerAlerts.visible, false);
  assert.equal(observerAlerts.count, 0);
  assert.deepEqual(observerAlerts.items, []);
});

test("chain record keeps shield/unshield amounts public and trade amounts sealed, and disclosure report stays local", () => {
  const rows = chainRecordRows([
    { slot: 100, instruction: "Shield", signer: "WalletA", amount: "250.00 test USDC", signature: "sig1" },
    { slot: 105, instruction: "TradeRing", relay: "Relay1", amount: "500.00 test USDC", signature: "sig2" },
  ]);
  assert.equal(rows[0].amountPublic, true);
  assert.equal(rows[0].amount, "250.00 test USDC");
  assert.equal(rows[1].amountPublic, false);
  assert.equal(rows[1].amount, null);
  assert.match(rows[1].explorerUrl, /cluster=devnet/);

  const report = buildDisclosureReport({
    address: "Addr1",
    publicUsdc: "100.00",
    shieldedUsdc: "250.00",
    nowIso: "2026-12-01T00:00:00Z",
  });
  assert.equal(report.generated_locally, true);
  assert.equal(report.sent_to_server, false);
  assert.equal(report.balances.shielded_test_usdc, "250.00");
});

test("Start 5-goal sizer produces exact outcome tables for every goal and protocol selection", () => {
  assert.equal(PLAN_GOALS.length, 5);
  assert.equal(CHECKLIST_STEPS.length, 4);
  for (const goal of PLAN_GOALS) {
    const plan = sizeGoalPlan(goal.id, { protocol: "RAY-USDC-7E", solStaked: 2000, months: 3 });
    assert.ok(plan.headline.length > 0);
    assert.ok(plan.maxLoss.includes("test USDC"));
    assert.equal(plan.sentences.length, 3);
    assert.equal(plan.scenarios.length, 3);
  }
  const runway = sizeGoalPlan("treasury_runway", { dailyFees: 5000, protocol: "JUP-BUYBACK-7E" });
  assert.match(runway.headline, /JUP-BUYBACK-7E/);
});

test("Maker Desk preserves typed prices across refreshes, tracks inventory, and follows design rules", () => {
  assert.ok(MAKER_VISIBILITY.neverSees.some((line) => line.includes("taker's Solana wallet")));
  const p = suggestedPrice({ mid: 1000, side: "buy", product: "perp", markups: { perpBps: 50 } });
  assert.equal(p, "1005.00");

  const existing = [{ id: "REQ-1", draftPrice: "1012.50" }];
  const incoming = [
    { id: "REQ-1", market: "JITO-TIP", side: "buy", product: "perp", mid: 1000, lots: 2 },
    { id: "REQ-2", market: "SOL-SOFR", side: "sell", product: "perp", mid: 860, lots: 4 },
  ];
  const merged = mergeRequests(existing, incoming, { perpBps: 50 });
  assert.equal(merged[0].draftPrice, "1012.50");
  assert.equal(merged[1].draftPrice, "855.70");

  const { inventory, spreadEarned } = applyQuoteFill({}, {
    market: "JITO-TIP", takerSide: "buy", lots: 2, fillPrice: 1010, mid: 1000,
  });
  assert.equal(inventory["JITO-TIP"].netLots, -2);
  assert.equal(spreadEarned, 20);

  const stats = deskStats([
    { outcome: "won", spreadEarned: 20 },
    { outcome: "passed", spreadEarned: 0 },
  ]);
  assert.equal(stats.seen, 2);
  assert.equal(stats.quoted, 1);
  assert.equal(stats.filled, 1);
  assert.equal(stats.fillRate, "100%");

  const samples = sampleRequestsFromMarkets([]);
  assert.equal(samples.length, 3);
  assert.ok(samples.every((r) => r.simulated === true));

  const offline = liveRequestsFromDevnet({ contractsPayload: null, perpsPayload: null, markets: [] });
  assert.equal(offline.live, false);
  assert.equal(offline.sourceLabel, "PRACTICE STREAM");

  const online = liveRequestsFromDevnet({
    contractsPayload: { test_tokens: true, quote_secs: 45, contracts: [{ contract: "ABC123456", card: "SOL-BURN-7E", yes: 0.58 }] },
    perpsPayload: { test_tokens: true, rows: [{ market: "JITO-MEV-PERP", mark: "1480.25" }] },
    markets: [{ id: "JITO-TIP", aliases: ["JITO-MEV-PERP"], unit: "SOL / epoch" }],
  });
  assert.equal(online.live, true);
  assert.equal(online.sourceLabel, "DEVNET STREAM");
  assert.equal(online.requests.length, 2);
  assert.ok(online.requests.every((r) => r.simulated === false));
  assert.equal(online.requests[0].market, "JITO-TIP");

  const html = read("zkpi/makers/index.html");
  const js = read("zkpi/makers/app.js");
  const model = read("zkpi/makers/model.js");
  const css = read("zkpi/makers/makers.css");
  const ids = new Set([...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
  for (const [, name] of js.matchAll(/\$\("([^"]+)"\)/g)) {
    assert.ok(ids.has(name), `missing #${name} on site/zkpi/makers/index.html`);
  }
  assert.doesNotMatch(css, /gradient\(|#[0-9a-f]{3,8}\b/i);
  const all = `${html}\n${js}\n${model}\n${css}`;
  assert.doesNotMatch(all, /[—–]/);
  for (const banned of [/formally verified/i, /oracle-free/i, /anonymous/i, /untraceable/i, /zero leakage/i, /\bfund\b/i, /\byield/i, /\blaunch/i]) {
    assert.doesNotMatch(all, banned, `banned pattern ${banned}`);
  }
});

test("in-browser verify workflow deterministically replays all 9 markets with zero diff and hashes manifest", async () => {
  const day1 = JSON.parse(read("test/fixtures/day1_markets.json"));
  const replay = replayAllMarkets(day1);
  assert.equal(replay.ok, true, `unexpected replay mismatches: ${JSON.stringify(replay.mismatches)}`);
  assert.equal(replay.marketsChecked, 9);
  assert.equal(replay.mismatches.length, 0);
  assert.ok(replay.totalEpochSteps >= 9 * 20);

  const digest = await sha256Hex(canonicalManifestPayload(day1));
  assert.match(digest, /^[0-9a-f]{64}$/);

  const steps = buildVerifySteps(day1, {
    selectedMarketId: "STK-FLOW",
    replay,
    manifestSha256: digest,
    view: VIEW_OWNER,
  });
  assert.equal(steps.length, 4);
  assert.equal(steps[0].id, "l1-inputs");
  assert.equal(steps[1].id, "ema-replay");
  assert.equal(steps[2].id, "formal-proofs");
  assert.equal(steps[3].id, "privacy-rings");
  assert.match(steps[1].status, /9\/9 MARKETS/);
  assert.equal(steps[1].trace.length, 4);
  assert.ok(steps[1].trace.every((r) => r.match === true));

  const proRows = proMarketRows(day1.markets);
  assert.equal(proRows.length, 9);
  assert.equal(proRows[0].id, "JITO-TIP");
  assert.match(proRows[0].spreadText, /bps/);
  assert.equal(proRows[0].privateHref, "perps/#JITO-MEV-PERP/7E");
  assert.ok(proRows.every((r) => /^perps\/#[A-Z0-9-]+\/7E$/.test(r.privateHref)));
});

test("wallet connect detects external Solana providers and cleanly falls back to instant browser key", async () => {
  assert.equal(shortAddress("9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin"), "9xQe…VFin");
  assert.equal(formatWalletLabel({ mode: WALLET_MODE_BROWSER, address: "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin" }), "Browser · 9xQe…VFin");

  const fakeWin = {
    phantom: {
      solana: {
        isPhantom: true,
        async connect() {
          return { publicKey: { toBase58: () => "7xKpWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9Pus9a2Q" } };
        },
        async disconnect() {},
      },
    },
    solflare: {
      isSolflare: true,
      async connect() {
        return { publicKey: { toBase58: () => "5yLpWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9Pus3b1R" } };
      },
      async disconnect() {},
    },
  };
  const found = detectExternalWallets(fakeWin);
  assert.deepEqual(found.map((w) => w.id), ["phantom", "solflare"]);

  const connected = await connectExternalProvider(found[0]);
  assert.equal(connected.mode, WALLET_MODE_EXTERNAL);
  assert.equal(connected.providerName, "Phantom");
  assert.equal(formatWalletLabel(connected), "Phantom · 7xKp…9a2Q");

  const disconnected = await disconnectExternalProvider(found[0]);
  assert.equal(disconnected.mode, WALLET_MODE_BROWSER);
});
