// The zKPI pages as files: the board at site/zkpi and the perp terminal in its words. The
// scripts are tested apart (zkpi-model.test.mjs, perps-model.test.mjs). Here: every element a
// script reaches for is on its page, the terminal's page has the ids of the terminal it is a
// wording of, and each page says what the test is.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const ids = (html) => [...html.matchAll(/\sid="([^"]+)"/g)].map((found) => found[1]).sort();
const text = (html) => html.replace(/<script[\s\S]*?<\/script>|<!--[\s\S]*?-->|<[^>]+>/g, " ").replace(/\s+/g, " ");

const BOARD = read("zkpi/index.html");
const TERMINAL = read("zkpi/perps/index.html");

// what every zKPI page says, each in its own words on the page
const SAID = [
  /A test on Solana devnet\./,
  /test tokens and are worth nothing/,
  /Nothing here is an offer/,
  /Positions opened are private by default through the Privacy Ring on devnet/,
];

test("every element the board's script reaches for is on the board", () => {
  const script = read("zkpi/app.js");
  const asked = new Set([...script.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(asked.size > 15);
  const held = new Set(ids(BOARD));
  for (const id of asked) assert.ok(held.has(id), `no element with the id ${id}`);
  assert.equal(new Set(ids(BOARD)).size, ids(BOARD).length, "an id is on the board twice");
});

test("each page says it is a test with worthless tokens, no offer and public positions", () => {
  for (const [name, page] of [["the board", BOARD], ["the terminal", TERMINAL]]) {
    const notice = /<div class="notice">([^<]+)<\/div>/.exec(page)?.[1] ?? "";
    for (const said of SAID) assert.match(notice, said, `${name}: ${said}`);
    assert.match(page, /<meta name="robots" content="noindex, nofollow">/, name);
    assert.match(text(page), /there is no money, and nothing here is an offer of any product/, name);
    assert.match(text(page), /private by default through the Privacy Ring on devnet/, name);
    assert.match(page, /TEST TOKENS/, name);
  }
});

test("no page names money, a fund, a yield, a launch or the weather", () => {
  for (const page of [BOARD, TERMINAL, read("zkpi/app.js"), read("zkpi/model.js")]) {
    const words = text(page);
    for (const word of [/weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\byield/i, /\blaunch/i,
      /mainnet-beta/i, /formally verified/i, /\$\d/]) {
      assert.doesNotMatch(words, word);
    }
  }
  // the history's credit is on both
  assert.match(text(TERMINAL), /Fueled By Trillium \| Solana \( CC BY 4\.0 \)/);
  assert.match(read("zkpi/app.js"), /History before the reader began is from Trillium/);
});

test("the terminal's page has every element its script reaches for and links only to zKPI pages", () => {
  const script = read("perps/app.js");
  const created = new Set([...script.matchAll(/\bid:\s*"([^"]+)"/g)].map((found) => found[1]));
  const asked = new Set([...script.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(asked.size > 20);
  const held = new Set(ids(TERMINAL));
  for (const id of asked) assert.ok(held.has(id) || created.has(id), `no element with the id ${id}`);
  assert.equal(new Set(ids(TERMINAL)).size, ids(TERMINAL).length, "an id is on the terminal twice");
  for (const file of ["app.js", "perps.css", "model.js", "wallet.js", "client.js"]) {
    assert.ok(existsSync(new URL(`../perps/${file}`, import.meta.url)), file);
  }
  // and links only to pages the zKPI site has: start, the board, itself, and the three pages beside it
  const links = [...TERMINAL.matchAll(/<a [^>]*href="([^"]+)"/g)].map((found) => found[1])
    .filter((href) => !href.startsWith("https://") && href !== "#view");
  assert.deepEqual([...new Set(links)].sort(),
    ["./", "/", "/#friday", "/#indices", "/#methodology", "/makers/", "/options/", "/portfolio/", "/private/", "/protocols/", "/start/", "/strategies/"]);
  // the terminal uses the Whether zKPI eclipse lockup, zkpi.css and the one iridescent hairline
  assert.equal(TERMINAL.match(/class="eclipse"/g)?.length, 1);
  assert.equal(TERMINAL.match(/class="iris"/g)?.length, 1);
  assert.match(TERMINAL, /<link rel="stylesheet" href="\.\.\/zkpi\.css">/);
});

test("the board's links and scripts are ones the site has", () => {
  const anchors = [...BOARD.matchAll(/<a [^>]*href="([^"]+)"/g)].map((found) => found[1]);
  assert.deepEqual([...new Set(anchors)].sort(),
    ["#friday", "#indices", "#methodology", "#view", "./", "makers/", "options/", "perps/", "portfolio/", "private/", "protocols/", "start/", "strategies/"]);
  for (const anchor of anchors.filter((href) => /^#\w/.test(href))) {
    assert.ok(ids(BOARD).includes(anchor.slice(1)), anchor);
  }
  for (const file of ["zkpi/app.js", "zkpi/model.js", "zkpi/zkpi.css", "assets/style.css", "perps/wallet.js"]) {
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
  // the board's script takes the key's code from the terminal, which the deploy serves at /perps/
  assert.match(read("zkpi/app.js"), /from "\.\.\/perps\/wallet\.js"/);
  assert.match(read("zkpi/model.js"), /from "\.\.\/perps\/wallet\.js"/);
});

test("the board follows the front-end spec's rules for what it says and how", () => {
  const words = [text(BOARD), read("zkpi/app.js"), read("zkpi/model.js")].join(" ");
  // the words the spec bans, and the claims it bans
  for (const banned of [/anonymous/i, /untraceable/i, /zero leakage/i, /guaranteed/i, /trustless/i, /oracle-free/i]) {
    assert.doesNotMatch(words, banned);
  }
  // the name is written zKPI, and the lockup has the eclipse once
  assert.doesNotMatch(text(BOARD) + text(TERMINAL), /ZKPI|zkKPI/);
  assert.equal(BOARD.match(/class="eclipse"/g).length, 1);
  assert.equal(BOARD.match(/class="iris"/g).length, 1);
  // it says what others see where a visitor confirms, and seals nothing it cannot seal
  const sheet = text(/<dialog[\s\S]*?<\/dialog>/.exec(BOARD)[0]);
  assert.match(sheet, /What others see Everything\. Your address, the contract, your side, your size and the price are public on devnet\. Nothing on this page is sealed\./);
  assert.match(sheet, /Decline/);
  assert.match(sheet, /Confirm and sign/);
  assert.match(BOARD, /<progress id="review-bar"[^>]*aria-label="Time left on the quote"/);
  // nothing is styled from a `style` attribute, which the site's policy refuses
  assert.doesNotMatch(BOARD, /\sstyle="/);
  assert.doesNotMatch(read("zkpi/app.js"), /setAttribute\("style"|style:\s*`/);
  // no shadow lifts anything and nothing is a gradient but the one hairline
  const css = read("zkpi/zkpi.css");
  assert.equal(css.match(/gradient\(/g).length, 1);
  assert.doesNotMatch(css.replace(/box-shadow: inset 0 0 0 1px var\(--(long|short)\);/g, ""), /box-shadow|text-shadow|backdrop-filter/);
  for (const radius of css.matchAll(/border-radius:\s*([^;]+);/g)) {
    assert.ok(["var(--radius)", "50%"].includes(radius[1].trim()), radius[1]);
  }
});

test("the board draws every contract by its settlement, a range's three sides and a proposed card with no button", () => {
  const script = read("zkpi/app.js");
  // what is shown and what can be entered are the model's, which is tested apart
  assert.match(script, /return shownContracts\(state\.data, state\.live\);/);
  assert.match(script, /bySettlement\(rows\)\.map\(/);
  assert.match(script, /Last observation before \$\{utc\(group\.settles_on\)\}/);
  // A proposed card's panel is finished, and returned, before any side, size or button is
  // made: the words "proposed, not listed", its sides in words and its measured figures.
  const draw = script.slice(script.indexOf("function drawContract("), script.indexOf("// The notice bar's line"));
  const proposed = draw.slice(draw.indexOf("if (proposed) {"), draw.indexOf("if (!contract.state) {"));
  assert.match(draw, /proposed \? "proposed, not listed" : contract\.state/);
  assert.match(proposed, /boundsList\(contract, words\)/);
  assert.match(proposed, /measuredLine\(entry\.measured, entry\.sides\)/);
  assert.match(proposed, /return panel;\s*\}\s*$/);
  assert.doesNotMatch(proposed, /button|request\(|cta|ask-price/);
  // the ticket is drawn only past the model's own gate, which a proposed card never passes
  const ticket = draw.indexOf('el("button", { class: "cta"');
  assert.ok(draw.indexOf("if (!enterable({ row: contract, proposed })) {") < ticket);
  assert.ok(draw.indexOf("if (proposed) {") < draw.indexOf("if (!enterable("));
  // a range's sides are drawn side by side, each with its bounds in words and its price
  assert.match(draw, /class: `asks\$\{range \? " asks-3" : ""\}`/);
  assert.match(draw, /range \? el\("span", \{ class: "ask-bounds", text: side\.bounds \}\) : null/);
  const css = read("zkpi/zkpi.css");
  assert.match(css, /\.asks-3 \{ grid-template-columns: repeat\(3, 1fr\)/);
  for (const name of ["settle-groups", "settle-head", "is-proposed", "bounds", "ask-bounds", "ask-mid"]) {
    assert.match(css, new RegExp(`\\.${name}\\b`), name);
  }
  // the side asked for is sent by its name, and the page checks the entry against that name
  assert.match(script, /side: pick\.side, units,/);
  assert.match(script, /asked: \{ side: pick\.side, units, price: shownPrice \}/);
  // the section says what it holds in the page's own words
  assert.match(text(BOARD), /Each contract pays 1\.00 test USDC a unit to the side that is right about an index summed over named epochs\. They are grouped by when they settle\./);
});
