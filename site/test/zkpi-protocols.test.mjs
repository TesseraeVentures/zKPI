// The top-30 Solana protocol revenue board: filtering, formatting, status badges,
// measured fixture validation, DOM completeness and design-system compliance.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { filterProtocols, formatAmount, statusBadge, summaryItems, unitGroup } from "../zkpi/protocols/model.js";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const PAGE = read("zkpi/protocols/index.html");
const SCRIPT = read("zkpi/protocols/app.js");
const MODEL = read("zkpi/protocols/model.js");
const CSS = read("zkpi/protocols/protocols.css");
const FIXTURE = JSON.parse(read("test/fixtures/protocols.json"));
const ids = (html) => [...html.matchAll(/\sid="([^"]+)"/g)].map((found) => found[1]).sort();
const text = (html) => html.replace(/<script[\s\S]*?<\/script>|<!--[\s\S]*?-->|<[^>]+>/g, " ").replace(/\s+/g, " ");

test("the measured protocols fixture carries all 25 exact measures and real ready markets", () => {
  assert.equal(FIXTURE.protocols.length, 25);
  assert.equal(FIXTURE.unmeasured.length, 11);
  const items = summaryItems(FIXTURE);
  assert.deepEqual(items, [
    { label: "Exact L1 measures", value: "25" },
    { label: "Solana protocols", value: "20" },
    { label: "Ready for contracts", value: "2" },
    { label: "Collecting history", value: "23" },
  ]);
});

test("filterProtocols filters by status, unit group and free-text query", () => {
  const ready = filterProtocols(FIXTURE.protocols, { status: "ready" });
  assert.deepEqual(ready.map((entry) => entry.id).sort(), ["jupiter_jup", "raydium_usdc"]);

  const usdc = filterProtocols(FIXTURE.protocols, { unit: "USDC" });
  assert.ok(usdc.length >= 6);
  assert.ok(usdc.every((entry) => entry.unit === "USDC"));

  const tokens = filterProtocols(FIXTURE.protocols, { unit: "Tokens" });
  assert.deepEqual(tokens.map((entry) => entry.unit).sort(), ["BNSOL", "INF", "JUP", "JitoSOL"]);

  const byAddress = filterProtocols(FIXTURE.protocols, { query: "DpVH8xQZ4aapxwZ6KW9nuEUs9zEePa8HQvXny9Ajj93T" });
  assert.deepEqual(byAddress.map((entry) => entry.id), ["jupiter_jup"]);

  const byName = filterProtocols(FIXTURE.protocols, { query: "pump" });
  assert.deepEqual(byName.map((entry) => entry.id), ["pump_sol"]);
});

test("formatAmount, unitGroup and statusBadge render measured figures cleanly", () => {
  assert.equal(unitGroup("SOL"), "SOL");
  assert.equal(unitGroup("USDC"), "USDC");
  assert.equal(unitGroup("JUP"), "Tokens");
  assert.equal(formatAmount("4461.705214", "USDC"), "4,461 USDC");
  assert.equal(formatAmount("45.140000", "JitoSOL"), "45.14 JitoSOL");
  assert.equal(formatAmount(null, "SOL"), "–");
  assert.deepEqual(statusBadge({ status: "ready", epochs_observed: 61 }), { text: "READY · 61 EPOCHS", cls: "is-ready" });
  assert.deepEqual(statusBadge({ status: "collecting", contiguous_epochs: 12, epochs_needed: 14 }), { text: "COLLECTING · 12/14", cls: "" });
  assert.deepEqual(statusBadge({ status: "waiting" }), { text: "WAITING", cls: "is-waiting" });
});

test("every element the protocols script reaches for is on the page", () => {
  const reached = new Set([...SCRIPT.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(reached.size >= 8);
  const held = new Set(ids(PAGE));
  for (const id of reached) assert.ok(held.has(id), `no element with the id ${id}`);
  assert.equal(held.size, ids(PAGE).length, "an id is on the page twice");
});

test("the protocols page follows the design system and banned-word rules", () => {
  const notice = /<div class="notice">([^<]+)<\/div>/.exec(PAGE)?.[1] ?? "";
  assert.equal(notice, /<div class="notice">([^<]+)<\/div>/.exec(read("zkpi/index.html"))[1]);
  assert.equal(PAGE.match(/class="eclipse"/g)?.length, 1);
  assert.equal(PAGE.match(/class="iris"/g)?.length, 1);
  assert.doesNotMatch(PAGE, /\sstyle="/);
  assert.doesNotMatch(SCRIPT, /setAttribute\("style"|style:\s*`|\.style\./);
  assert.doesNotMatch(CSS, /gradient\(|box-shadow|text-shadow|backdrop-filter|#[0-9a-fA-F]{3,8}\b|rgba?\(/);
  for (const radius of CSS.matchAll(/border-radius:\s*([^;]+);/g)) {
    assert.equal(radius[1].trim(), "var(--radius)");
  }
  for (const file of ["zkpi/protocols/index.html", "zkpi/protocols/app.js", "zkpi/protocols/model.js", "zkpi/protocols/protocols.css"]) {
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
  const site = read("../deploy/zkpi/site.sh");
  assert.match(site, /for file in index\.html app\.js model\.js protocols\.css; do\s+install -m 0644 "\$src\/zkpi\/protocols\/\$file" "\$dest\/protocols\/\$file"/);
  for (const file of [PAGE, SCRIPT, MODEL]) {
    const words = text(file);
    for (const banned of [/weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\byield\b/i, /\blaunch\b/i,
      /mainnet-beta/i, /formally verified/i, /\$\d/, /anonymous/i, /untraceable/i, /guaranteed/i, /trustless/i,
      /oracle-free/i, /ZKPI|zkKPI/, /risk-free/i, /\binsur/i, /\binvest/i]) {
      assert.doesNotMatch(words, banned);
    }
    assert.doesNotMatch(file, /—/);
    assert.doesNotMatch(file, /\w ?– ?\w/);
  }
});
