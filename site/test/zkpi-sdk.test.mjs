import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  ZKpiClient,
  computeFundIdxBasket,
  indicativeQuoteMessage,
  kpiQuoteMessage,
  makerApplicationMessage,
  verifyDay1Replay,
} from "../../sdk/ts/zkpi-client.mjs";

const read = (rel) => readFileSync(new URL(`../${rel}`, import.meta.url), "utf8");

test("JS/TS SDK deterministically replays all 9 Day-1 markets with zero diff", () => {
  const day1 = JSON.parse(read("test/fixtures/day1_markets.json"));
  const replay = verifyDay1Replay(day1);
  assert.equal(replay.ok, true);
  assert.equal(replay.markets, 9);
  assert.equal(replay.steps, 216);
  assert.deepEqual(replay.mismatches, []);
});

test("JS/TS SDK builds canonical maker application signing message", () => {
  const msg = makerApplicationMessage({
    maker: "Maker111",
    name: "Quant Desk",
    quoter: "Quoter222",
    at: 1796220000,
  });
  assert.equal(
    msg,
    "whether.market devnet maker application\nmaker: Maker111\nname: Quant Desk\nquoter: Quoter222\nat: 1796220000",
  );
  const ind = indicativeQuoteMessage({
    maker: "Maker111",
    market: "SOL-REV-PERP",
    tenor: "7E",
    bid: 420000000,
    ask: 424000000,
    maxLots: 10000,
    expiry: 1796220030,
  });
  assert.equal(
    ind,
    "whether.market devnet indicative quote\nmaker: Maker111\nmarket: SOL-REV-PERP\ntenor: 7E\nbid: 420000000\nask: 424000000\nmax_lots: 10000\nexpiry: 1796220030",
  );
  const kpi = kpiQuoteMessage({
    maker: "Maker111",
    contract: "Contract222",
    side: 1,
    ask: 520000,
    maxUnits: 250,
    expiry: 1796220030,
  });
  assert.equal(
    kpi,
    "whether.market devnet kpi quote\nmaker: Maker111\ncontract: Contract222\nside: 1\nask: 520000\nmax_units: 250\nexpiry: 1796220030",
  );
  const basket = computeFundIdxBasket([1_000_000, 1_500_000], [2_000_000, 2_000_000], [500_000, 250_000]);
  assert.deepEqual(basket, [100_000_000n, 100_000_000n]);
});

test("JS/TS SDK attaches Bearer token for partner endpoints and parses errors", async () => {
  const seen = [];
  const client = new ZKpiClient({
    baseUrl: "https://zkpi.whether.market",
    apiKey: "wk_test_123",
    fetchImpl: async (url, opts) => {
      seen.push({ url: String(url), headers: opts.headers });
      return { ok: true, status: 200, json: async () => ({ id: "desk-1" }) };
    },
  });
  const me = await client.partnerMe();
  assert.equal(me.id, "desk-1");
  assert.equal(seen[0].url, "https://zkpi.whether.market/perps/api/partner/me");
  assert.equal(seen[0].headers.Authorization, "Bearer wk_test_123");
});

test("developer docs page follows design system and banned-word rules", () => {
  const html = read("zkpi/docs/index.html");
  assert.equal((html.match(/class="eclipse"/g) ?? []).length, 1);
  assert.equal((html.match(/class="iris"/g) ?? []).length, 1);
  assert.doesNotMatch(html, /\bstyle=/i);
  assert.doesNotMatch(html, /[—–]/);
  assert.ok(html.includes("/docs/openapi.yaml"));
  assert.ok(html.includes("wss://zkpi.whether.market/perps/api/stream"));
  for (const banned of [
    /weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\byield\b/i, /\blaunch\b/i,
    /mainnet-beta/i, /formally verified/i, /\$\d/, /\banonymous\b/i, /\buntraceable\b/i,
    /zero leakage/i, /\bguaranteed\b/i, /\btrustless\b/i, /oracle-free/i, /risk-free/i,
    /\binsur/i, /\binvest/i,
  ]) {
    assert.doesNotMatch(html, banned, `banned pattern ${banned}`);
  }
});
