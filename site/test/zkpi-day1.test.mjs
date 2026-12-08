import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  DAY1_TABS,
  day1CollarPercent,
  day1Summary,
  filterDay1Markets,
  formatDay1Value,
} from "../zkpi/day1-model.js";
import { perpSummaryRows } from "../zkpi/private/model.js";

const loadJson = (rel) => JSON.parse(readFileSync(new URL(rel, import.meta.url), "utf8"));
const readText = (rel) => readFileSync(new URL(rel, import.meta.url), "utf8");

test("day1_markets.json fixture carries all 9 suites across Track A, Track B, and Flagship 3", () => {
  const doc = loadJson("./fixtures/day1_markets.json");
  const summary = day1Summary(doc);
  assert.equal(summary.total, 9);
  assert.equal(summary.fundamentals, 5);
  assert.equal(summary.narratives, 4);
  assert.deepEqual(summary.flagship, ["JITO-TIP", "SOL-SOFR", "PRIV-TX"]);

  assert.equal(filterDay1Markets(doc.markets, "all").length, 9);
  assert.equal(filterDay1Markets(doc.markets, "flagship").length, 3);
  assert.equal(filterDay1Markets(doc.markets, "fundamentals").length, 5);
  assert.equal(filterDay1Markets(doc.markets, "narratives").length, 4);
  assert.equal(DAY1_TABS.length, 4);

  for (const m of doc.markets) {
    const pct = day1CollarPercent(m);
    assert.ok(pct >= 0 && pct <= 100, `${m.id} collar percent out of bounds: ${pct}`);
    assert.equal(m.verification.badge_label, "Lean 4 · 111 theorems");
    assert.ok(formatDay1Value(m.latest.index, m.unit).length > 0);
  }
});

test("private page perpSummaryRows renders all 9 Day 1 institutional perps when day1_markets.json is loaded", () => {
  const day1 = loadJson("./fixtures/day1_markets.json");
  const rows = perpSummaryRows(null, day1);
  assert.equal(rows.length, 9);
  assert.equal(rows[0].id, "JITO-TIP");
  assert.match(rows[0].title, /\(Featured\)/);
  assert.equal(rows.at(-1).id, "RWA-PUMP");
});

test("day1-model.js, board UI, and fixtures contain no internal build-plan or third-party fund names", () => {
  const src = [
    readText("../zkpi/day1-model.js"),
    readText("../zkpi/index.html"),
    readText("./fixtures/day1_markets.json"),
    readText("./fixtures/market_feed.json"),
  ].join("\n");
  for (const banned of [
    /formally verified/i, /oracle-free/i, /anonymous/i, /untraceable/i, /zero leakage/i,
    /Day 1 market board/i, /Track A/i, /Track B/i, /FLAGSHIP SLATE/i,
    /RockawayX/i, /Solmate/i, /STS Flagship/i, /Polysights/i, /Re7/i, /Backpack/i,
    /SOL Strategies/i, /Chorus One/i, /\bGSR\b/, /Wintermute/i, /Selini/i, /\u2014/,
  ]) {
    assert.doesNotMatch(src, banned);
  }
  const boardHtml = readText("../zkpi/index.html");
  const boardJs = readText("../zkpi/app.js");
  assert.match(boardHtml, /id="shield-in"[^>]*>Shield balance</);
  assert.match(boardHtml, /id="shield-out"[^>]*>Unshield balance</);
  assert.match(boardJs, /Long Activity/);
  assert.match(boardJs, /Hedge \(Shielded\)/);
  assert.match(boardJs, /Inspect L1 Proof/);
  assert.doesNotMatch(boardJs, /is-lean/);
});
