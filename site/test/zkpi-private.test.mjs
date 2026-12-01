import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  CIRCUITS,
  PRIVACY_BOUNDARY,
  contractSummaryRows,
  perpSummaryRows,
  ringStatusCards,
  shortKey,
} from "../zkpi/private/model.js";

const read = (rel) => readFileSync(new URL(`../${rel}`, import.meta.url), "utf8");
const HTML = read("zkpi/private/index.html");
const JS = read("zkpi/private/app.js");
const MODEL = read("zkpi/private/model.js");
const CSS = read("zkpi/private/private.css");
const ZKPI = JSON.parse(read("test/fixtures/zkpi.json"));

test("privacy ring model covers all 12 circuits and honest boundary disclosures", () => {
  assert.equal(CIRCUITS.length, 12);
  assert.ok(CIRCUITS.some((c) => c.name === "Enter contract" && c.detail.includes("6,919")));
  assert.ok(CIRCUITS.some((c) => c.name === "Claim or refund contract" && c.detail.includes("6,873")));
  assert.ok(PRIVACY_BOUNDARY.hidden.length >= 4);
  assert.ok(PRIVACY_BOUNDARY.public.length >= 4);
  assert.equal(shortKey("5K2SGa2Kz4PiT2MaThnawZv4guVCsLPSes8LsZ9jRwK6"), "5K2SGa…jRwK6");

  const offline = ringStatusCards(null, null);
  assert.equal(offline[0].value, "NOT RUNNING");
  assert.equal(offline[0].ok, false);

  const online = ringStatusCards({ slot: 42 }, {
    ring_program: "5K2SGa2Kz4PiT2MaThnawZv4guVCsLPSes8LsZ9jRwK6",
    perps_program: "AjPKHJKkDdJhfePrrTQnJ2hGSntFAL3YfYGtdChbtKnw",
    kpi_program: "EbDR1mZtvp3j3JBgmsqZYzQ1SvkuMbjMdZVdnR9XftGv",
  });
  assert.equal(online[0].value, "LIVE");
  assert.equal(online[0].ok, true);

  const perps = perpSummaryRows(ZKPI);
  assert.equal(perps.length, 3);
  assert.equal(perps[0].id, "SOL-REV-PERP");

  const contracts = contractSummaryRows(ZKPI, null);
  assert.ok(contracts.length >= 4);
});

test("every element the private script reaches for is on the page", () => {
  const ids = new Set([...HTML.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]));
  for (const [, name] of JS.matchAll(/\$\("([^"]+)"\)/g)) {
    assert.ok(ids.has(name), `missing #${name} on site/zkpi/private/index.html`);
  }
});

test("the private page follows the design system and banned-word rules", () => {
  assert.equal((HTML.match(/class="eclipse"/g) ?? []).length, 1);
  assert.equal((HTML.match(/class="iris"/g) ?? []).length, 1);
  assert.doesNotMatch(HTML, /\bstyle=/i);
  assert.doesNotMatch(CSS, /gradient\(|#[0-9a-f]{3,8}\b/i);
  assert.ok(HTML.includes("A test on Solana devnet. The tokens are test tokens and are worth nothing. Nothing here is an offer."));
  const all = `${HTML}\n${JS}\n${MODEL}\n${CSS}`;
  assert.doesNotMatch(all, /[—–]/);
  for (const banned of [
    /weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\byield\b/i, /\blaunch\b/i,
    /mainnet-beta/i, /formally verified/i, /\$\d/, /\banonymous\b/i, /\buntraceable\b/i,
    /zero leakage/i, /\bguaranteed\b/i, /\btrustless\b/i, /oracle-free/i, /risk-free/i,
    /\binsur/i, /\binvest/i,
  ]) {
    assert.doesNotMatch(all, banned, `banned pattern ${banned}`);
  }
});
