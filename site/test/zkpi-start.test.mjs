// The Start onboarding page: live venue summary, goal cards from measured data,
// one-click faucet label, DOM completeness and design-system compliance.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { faucetLabel, goalCards, venueRows } from "../zkpi/start/model.js";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const PAGE = read("zkpi/start/index.html");
const SCRIPT = read("zkpi/start/app.js");
const MODEL = read("zkpi/start/model.js");
const CSS = read("zkpi/start/start.css");
const ids = (html) => [...html.matchAll(/\sid="([^"]+)"/g)].map((found) => found[1]).sort();
const text = (html) => html.replace(/<script[\s\S]*?<\/script>|<!--[\s\S]*?-->|<[^>]+>/g, " ").replace(/\s+/g, " ");

test("venueRows reports each service honestly from what answered", () => {
  const offline = venueRows({ perps: null, contracts: null, vaults: null });
  assert.deepEqual(offline.map((row) => [row.name, row.live, row.detail]), [
    ["Perps relayer", false, "not running"],
    ["Quote service", false, "not running"],
    ["Vaults service", false, "not running"],
  ]);
  const live = venueRows({
    perps: { markets: [{}, {}, {}] },
    contracts: { contracts: [{ state: "open" }, { state: "settled" }] },
    vaults: { vaults: [{}, {}] },
  });
  assert.deepEqual(live.map((row) => [row.name, row.live, row.detail]), [
    ["Perps relayer", true, "3 markets quoted"],
    ["Quote service", true, "1 open contract"],
    ["Vaults service", true, "2 vaults active"],
  ]);
});

test("goalCards renders measured figures and real page routes", () => {
  const data = {
    epoch: 1098,
    markets: [
      { id: "SOL-APY-PERP", index: "5.044975", unit: "percent a year", collar: { floor: "4.1", cap: "7.2" } },
      { id: "SOL-REV-PERP", index: "427.336257", unit: "SOL an epoch", collar: { floor: "0", cap: "2400" } },
      { id: "JITO-MEV-PERP", index: "1478.442565", unit: "SOL an epoch", collar: { floor: "0", cap: "11000" } },
    ],
  };
  const cards = goalCards({
    data,
    contracts: { contracts: [{ state: "open", settles_on: 1796400000 }] },
    vaults: { vaults: [{}, {}] },
  });
  assert.equal(cards.length, 4);
  assert.match(cards[0].stat, /SOL-APY-PERP now 5\.04 percent a year/);
  assert.match(cards[1].stat, /Burn 427 SOL an epoch/);
  assert.match(cards[1].stat, /Tips 1,478 SOL an epoch/);
  assert.match(cards[2].stat, /1 open contract/);
  assert.match(cards[3].stat, /Published through epoch 1098 · 2 strategy vaults live/);
});

test("faucetLabel reflects wallet, relayer, and busy state", () => {
  assert.equal(faucetLabel({ wallet: null, perps: {}, busy: false }), "No browser key");
  assert.equal(faucetLabel({ wallet: {}, perps: null, busy: false }), "Faucet offline");
  assert.equal(faucetLabel({ wallet: {}, perps: { faucet_tokens: 5_000_000_000 }, busy: false }), "Get 5,000 test USDC");
  assert.equal(faucetLabel({ wallet: {}, perps: { faucet_tokens: 5_000_000_000 }, busy: true }), "Sending test USDC…");
});

test("every element the start script reaches for is on the page", () => {
  const reached = new Set([...SCRIPT.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(reached.size >= 8);
  const held = new Set(ids(PAGE));
  for (const id of reached) assert.ok(held.has(id), `no element with the id ${id}`);
  assert.equal(held.size, ids(PAGE).length, "an id is on the page twice");
});

test("the start page follows the design system and banned-word rules", () => {
  const notice = /<div class="notice">([^<]+)<\/div>/.exec(PAGE)?.[1] ?? "";
  assert.equal(notice, /<div class="notice">([^<]+)<\/div>/.exec(read("zkpi/index.html"))[1]);
  assert.equal(PAGE.match(/class="eclipse"/g)?.length, 1);
  assert.equal(PAGE.match(/class="iris"/g)?.length, 1);
  assert.doesNotMatch(PAGE, /\sstyle="/);
  assert.doesNotMatch(SCRIPT, /setAttribute\("style"|style:\s*`|\.style\./);
  assert.doesNotMatch(CSS, /gradient\(|box-shadow|text-shadow|backdrop-filter|#[0-9a-fA-F]{3,8}\b|rgba?\(/);
  for (const file of ["zkpi/start/index.html", "zkpi/start/app.js", "zkpi/start/model.js", "zkpi/start/start.css"]) {
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
  const site = read("../deploy/zkpi/site.sh");
  assert.match(site, /for file in index\.html app\.js model\.js start\.css; do\s+install -m 0644 "\$src\/zkpi\/start\/\$file" "\$dest\/start\/\$file"/);
  for (const file of [PAGE, SCRIPT, MODEL]) {
    const words = text(file);
    for (const banned of [/weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\blaunch\b/i, /mainnet-beta/i,
      /formally verified/i, /\$\d/, /anonymous/i, /untraceable/i, /guaranteed/i, /trustless/i, /oracle-free/i,
      /ZKPI|zkKPI/, /risk-free/i, /\binsur/i, /\binvest/i]) {
      assert.doesNotMatch(words, banned);
    }
    assert.equal(words.replace(/Validator Yield Lock/g, "").match(/yield/i), null);
    assert.doesNotMatch(file, /—/);
    assert.doesNotMatch(file, /\w ?– ?\w/);
  }
});
