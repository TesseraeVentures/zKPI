// node --test site/test
//
// The Portfolio page of the zKPI test: what its model makes of the three services' answers
// for one address, and the page as files. It only reads.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

import {
  holdingRow, holdsNothing, positionRow, signedMoney, stakeReceives, stakeRow,
} from "../zkpi/portfolio/model.js";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const USDC = 1_000_000;

// A position as the perps relayer's `account` gives one.
const POSITION = {
  market: "SOL-APY-PERP", tenor: "7E", maker: "Eu1U5iJQv3ew4ieUS9h6Yb2fvekjWFWa6CFyUypC37gr",
  lots: 2_000, entry: 5_057_600, margin: 400 * USDC, mark: 5_044_975, pnl: -5_005_112,
  equity: 394_994_888, maintenance: 100 * USDC, initial: 400 * USDC, liquidation: 4_300_000,
  liquidatable: false,
};
// Stakes as the quote service's `stakes` gives them.
const YES = { contract: "C1", kind: "over_under", side: "yes", side_number: 1, units: 100, paid: "10.418600", state: "open" };
const CALL = {
  contract: "C2", kind: "slope", option: "call", strike: "10500.000000", levels: ["10500.000000", "13300.000000"],
  side: "high", side_number: 1, takes: "buy", units: 10, paid: "2.100000", state: "open", receives: null,
};
const LISTED = [
  { contract: "C1", card: "SOL-BURN-7E", first_epoch: 1097, last_epoch: 1103 },
  { contract: "C2", card: "JITO-TIPS-OPT-7E", first_epoch: 1097, last_epoch: 1103 },
];
const VAULT = {
  number: 1, rule: "yield-lock",
  markets: [{ market: "SOL-APY-PERP", number: 3, days: 7 }],
};

test("a gain and a loss are written with their sign", () => {
  assert.equal(signedMoney(12_340_000), "+12.34");
  assert.equal(signedMoney(-5_005_112), "-5.00");
  assert.equal(signedMoney(0), "0.00");
  assert.equal(signedMoney(null), "–");
  assert.equal(signedMoney(1.5), "–");
});

test("a perp position is a row of what the relayer says of it", () => {
  const row = positionRow(POSITION, "percent a year");
  assert.deepEqual(row, {
    market: "SOL-APY-PERP", side: "long", holds: "long 2.000 lots",
    entry: "5.057 percent a year", mark: "5.044 percent a year", margin: "400.00", made: "-5.00",
    liquidation: "4.300 percent a year", below: false,
  });
  const short = positionRow({ ...POSITION, lots: -500, pnl: 1_250_000, liquidation: null, liquidatable: true });
  assert.equal(short.holds, "short 0.500 lots");
  assert.equal(short.made, "+1.25");
  // a position no mark the market can hold would liquidate says so, and names no price
  assert.equal(short.liquidation, "none it can reach");
  assert.equal(short.below, true);
  assert.equal(short.entry, "5.05", "with no unit known, the figure alone");
});

test("a stake says what it would receive, from where its contract stands", () => {
  // an over and under pays 1.00 a unit to the side that is right
  assert.equal(stakeReceives(YES), "100.00 test USDC if YES is right, and nothing otherwise");
  assert.equal(stakeReceives({ ...YES, state: "won" }), "100.00 test USDC");
  assert.equal(stakeReceives({ ...YES, state: "lost" }), "nothing");
  assert.equal(stakeReceives({ ...YES, state: "pays back" }), "10.4186 test USDC, paid back");
  assert.equal(stakeReceives({ ...YES, kind: "range", side: "mid", units: 3 }), "3.00 test USDC if MID is right, and nothing otherwise");
  // an option pays its part of each unit, which is not known before it settles
  assert.equal(stakeReceives(CALL), "between nothing and 10.00 test USDC, by where the sum falls");
  assert.equal(stakeReceives({ ...CALL, state: "settled", receives: "3.750000" }), "3.75 test USDC");
  assert.equal(stakeReceives({ ...CALL, state: "settled", receives: null }), "settled");
  assert.equal(stakeReceives({ ...CALL, state: "pays back" }), "2.10 test USDC, paid back");
  // a written option is paid its part too, of the same units
  assert.equal(stakeReceives({ ...CALL, takes: "write", side: "low", side_number: 0, paid: "7.900000" }),
    "between nothing and 10.00 test USDC, by where the sum falls");
});

test("a stake is named by its contract, as the quote service lists it", () => {
  const row = stakeRow(YES, LISTED);
  assert.equal(row.where, "SOL-BURN-7E, epochs 1097 to 1103");
  assert.equal(row.holds, "100 units of YES, for 10.418600 test USDC. It is paid when the contract settles.");
  assert.equal(row.option, false);
  const call = stakeRow(CALL, LISTED);
  assert.equal(call.where, "JITO-TIPS-OPT-7E, epochs 1097 to 1103");
  assert.match(call.holds, /^10 units of the call struck at a sum of 10,500\.00, bought for 2\.10 test USDC\./);
  assert.equal(call.option, true);
  // a contract the service no longer lists is said to be one, and nothing is made up for it
  assert.equal(stakeRow({ ...YES, contract: "C9" }, LISTED).where, "A contract the service no longer lists");
  assert.equal(stakeRow(YES, null).where, "A contract the service no longer lists");
});

test("a vault holding is a row of its shares, their worth at the index and what waits", () => {
  const held = { number: 1, shares: 600 * USDC, waiting: 0, asked: 200 * USDC, due: false, worth: 450 * USDC };
  assert.deepEqual(holdingRow(held, VAULT), {
    name: "Validator Yield Lock", number: 1, shares: "600.00", worth: "450.00", waiting: "0.00",
    asked: "200.00", standing: "waits for the next settlement",
  });
  assert.equal(holdingRow({ ...held, asked: 0 }, VAULT).standing, "");
  assert.equal(holdingRow({ ...held, due: true }, VAULT).standing, "dealt by the last settlement, and waiting to be paid");
  // a deposit that waits has no shares yet, and is worth none
  const waits = holdingRow({ number: 2, shares: 0, waiting: 40 * USDC, asked: 0, due: false, worth: null }, null);
  assert.deepEqual([waits.name, waits.shares, waits.worth, waits.waiting], ["Vault 2", "0.00", "0.00", "40.00"]);
  // shares whose worth is not known show none
  assert.equal(holdingRow({ ...held, worth: null }, VAULT).worth, "–");
});

test("an address that holds nothing is told so, and only then", () => {
  assert.equal(holdsNothing({ account: { positions: [] }, stakes: [], holdings: [] }), true);
  assert.equal(holdsNothing({ account: null, stakes: null, holdings: [] }), true);
  assert.equal(holdsNothing({ account: { positions: [POSITION] }, stakes: [], holdings: [] }), false);
  assert.equal(holdsNothing({ account: { positions: [] }, stakes: [YES], holdings: [] }), false);
  assert.equal(holdsNothing({ account: { positions: [] }, stakes: [], holdings: [{ shares: 0, waiting: 5 }] }), false);
  assert.equal(holdsNothing({ account: { positions: [] }, stakes: [], holdings: [{ shares: 0, waiting: 0 }] }), true);
});

// ─── the page as files ───────────────────────────────────────────────────────

const PAGE = read("zkpi/portfolio/index.html");
const SCRIPT = read("zkpi/portfolio/app.js");
const MODEL = read("zkpi/portfolio/model.js");
const ids = (html) => [...html.matchAll(/\sid="([^"]+)"/g)].map((found) => found[1]).sort();
const text = (html) => html.replace(/<script[\s\S]*?<\/script>|<!--[\s\S]*?-->|<[^>]+>/g, " ").replace(/\s+/g, " ");

test("every element the portfolio's script reaches for is on the page", () => {
  const reached = new Set([...SCRIPT.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(reached.size >= 9);
  const held = new Set(ids(PAGE));
  for (const id of reached) assert.ok(held.has(id), `no element with the id ${id}`);
  // each of the three lists has its rows, its table and the line that says why it has none
  for (const name of ["perps", "stakes", "vaults"]) {
    for (const part of ["rows", "table", "none"]) assert.ok(held.has(`${name}-${part}`), `${name}-${part}`);
  }
  assert.match(SCRIPT, /\$\(`\$\{name\}-rows`\)/);
  assert.equal(held.size, ids(PAGE).length, "an id is on the page twice");
});

test("the portfolio says plainly that every position is public, and that it is a test", () => {
  const notice = /<div class="notice">([^<]+)<\/div>/.exec(PAGE)?.[1] ?? "";
  // the board's own notice, word for word
  assert.equal(notice, /<div class="notice">([^<]+)<\/div>/.exec(read("zkpi/index.html"))[1]);
  assert.match(PAGE, /<meta name="robots" content="noindex, nofollow">/);
  assert.match(text(PAGE), /there is no money, and nothing here is an offer of any product/);
  assert.match(PAGE, /TEST TOKENS/);
  const lede = text(/<p class="lede">[\s\S]*?<\/p>/.exec(PAGE)[0]);
  assert.match(lede, /^ ?Every position here is public\. This page reads, for the address this browser keeps the key of, what anyone can read of it from devnet/);
  assert.match(lede, /Nothing can be changed from this page\./);
  assert.match(text(PAGE), /Positions opened are private by default through the Privacy Ring on devnet/);
  // each of the three says so in its own heading
  for (const heading of ["Perps · public", "Contracts and options · public", "Vaults · public"]) {
    assert.ok(text(PAGE).includes(heading), heading);
  }
  // what a figure is, where it could be taken for another: a perp's gain is at the mark, and
  // a vault's worth at the index
  assert.match(text(PAGE), /What it has made is at the mark, the price the perps program values a position at\./);
  assert.match(text(PAGE), /Shares are worth what the vault is worth at each market's index now\./);
});

test("the portfolio only reads: it sends nothing and signs nothing", () => {
  assert.doesNotMatch(SCRIPT, /method:\s*"POST"|\.sign\(|JSON\.stringify\(|<dialog|showModal/);
  assert.doesNotMatch(PAGE, /<dialog|<form|type="submit"|<input/);
  // everything it asks is a reading of one of the three services, for this address
  const asked = [...SCRIPT.matchAll(/ask\("([^"]+)"/g)].map((found) => found[1]);
  assert.deepEqual(asked, ["perps/api/account", "api/stakes", "api/contracts", "api/options", "vaults/api/vaults",
    "vaults/api/holdings"]);
  // a service that is down hides its own part and no other, and the page says which
  assert.match(SCRIPT, /Promise\.allSettled\(\[/);
  assert.match(SCRIPT, /`Not answering: \$\{down\.join\(", "\)\}\./);
  for (const said of ["The perps relayer is not running. Nothing is shown in its place.",
    "The quote service is not running. Nothing is shown in its place.",
    "The vaults' service is not running. Nothing is shown in its place."]) {
    assert.ok(SCRIPT.includes(said), said);
  }
  // only a test instance is ever shown
  assert.match(SCRIPT, /answer\?\.test_tokens === true \? answer : null/);
});

test("the portfolio links each thing held to the page it can be acted on from", () => {
  const anchors = [...new Set([...PAGE.matchAll(/<a [^>]*href="([^"]+)"/g)].map((found) => found[1]))].sort();
  assert.deepEqual(anchors, ["#view", "../", "../#friday", "../#indices", "../#methodology", "../makers/", "../options/", "../perps/",
    "../private/", "../protocols/", "../start/", "../strategies/", "./"]);
  const section = (id) => new RegExp(`<section id="${id}"[\\s\\S]*?</section>`).exec(PAGE)[0];
  assert.match(section("perps"), /<a class="mini" href="\.\.\/perps\/">Trade on the perps page<\/a>/);
  assert.match(section("stakes"), /<a class="mini" href="\.\.\/#friday">Earnings Friday<\/a><a class="mini" href="\.\.\/options\/">Options<\/a>/);
  assert.match(section("vaults"), /<a class="mini" href="\.\.\/strategies\/">Deposit or withdraw on the strategies page<\/a>/);
  // a stake cannot be acted on before it settles, and the page says so and offers no button
  assert.match(text(section("stakes")), /It cannot be sold back before, so nothing can be done with it here or elsewhere until then\./);
  assert.doesNotMatch(PAGE.slice(PAGE.indexOf("<main"), PAGE.indexOf("</main>")).replace(/<button id="address-copy"[^>]*>/, ""), /<button/);
});

test("the portfolio is one of the site's pages, and follows the design system's rules", () => {
  const loaded = [...PAGE.matchAll(/(?:src|href)="([^"#]+\.(?:js|css))"/g)].map((found) => found[1]);
  assert.deepEqual(loaded, ["/assets/style.css", "../zkpi.css", "../strategies/strategies.css", "app.js"]);
  for (const file of ["zkpi/portfolio/app.js", "zkpi/portfolio/model.js", "zkpi/strategies/strategies.css"]) {
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
  // its scripts import from its own model, the board's and the vaults', and from nowhere else
  for (const path of [...SCRIPT.matchAll(/from "([^"]+)"/g)].map((found) => found[1])) assert.equal(path, "./model.js");
  for (const path of [...MODEL.matchAll(/from "([^"]+)"/g)].map((found) => found[1])) {
    assert.ok(["../model.js", "../strategies/model.js"].includes(path), path);
  }
  assert.match(SCRIPT, /new URL\(`\.\.\/\$\{path\}`, document\.baseURI\)/);
  // the deploy puts its three files where the page asks for them, beside the vaults' styles
  const site = read("../deploy/zkpi/site.sh");
  assert.match(site, /for file in index\.html app\.js model\.js; do\s+install -m 0644 "\$src\/zkpi\/portfolio\/\$file" "\$dest\/portfolio\/\$file"/);
  assert.doesNotMatch(PAGE, /\sstyle="/);
  assert.doesNotMatch(SCRIPT, /setAttribute\("style"|style:\s*`|\.style\./);
  assert.equal(PAGE.match(/class="eclipse"/g).length, 1);
  assert.equal(PAGE.match(/class="iris"/g).length, 1);
  // every class the script and the page give an element is one a stylesheet knows, or one
  // the board's own page carries as a name
  const known = `${read("zkpi/strategies/strategies.css")}\n${read("zkpi/zkpi.css")}\n${read("assets/style.css")}`;
  const classes = (source) => new Set([...source.matchAll(/class(?:="|: ")([^"$`]+)"/g)].flatMap((found) => found[1].trim().split(/\s+/)));
  const boards = classes(read("zkpi/index.html"));
  for (const name of classes(`${PAGE}\n${SCRIPT}`)) {
    if (!boards.has(name)) assert.match(known, new RegExp(`\\.${name}\\b`), name);
  }
  for (const file of [PAGE, SCRIPT, MODEL]) {
    const words = text(file);
    for (const word of [/weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\blaunch/i, /mainnet-beta/i,
      /formally verified/i, /\$\d/, /anonymous/i, /untraceable/i, /guaranteed/i, /trustless/i, /oracle-free/i,
      /ZKPI|zkKPI/, /\byield/i, /risk-free/i, /\binsur/i, /\binvest/i]) {
      assert.doesNotMatch(words, word);
    }
    assert.doesNotMatch(file, /—/);
    assert.doesNotMatch(file, /\w ?– ?\w/);
  }
});
