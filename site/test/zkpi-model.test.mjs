// The zKPI page's model: what it works out from the page's data file and from a quote, and
// what it checks before the visitor's key signs. The data file is the one
// `python -m zkpi publish` makes from the indices of epoch 1098, and the quotes are ones the
// quote service gave on a local SVM (program/services/tests/kpi.rs): one for YES of the
// week's over and under, and one for MID of the week's range of three.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { base58, fromBase58, fromBase64 } from "../perps/wallet.js";
import {
  ED25519_PROGRAM, GLOSSARY, SIDES, askOf, bySettlement, checkEntry, contractLine, enterable,
  historyLine, inCollar, inFull, kindOf, levelsOf, markOf, measuredLine, millionths, paidWhen,
  placesFor, question, quoteLines, readQuote, settleLine, shown, shownContracts, sideBounds,
  sideLabel, sideNumber, sidesOf, sourceWords, stakeLine, ticketRows, timeLeft, utc, wording,
  wordsFor,
} from "../zkpi/model.js";

const fixture = (name) => JSON.parse(readFileSync(new URL(`./fixtures/${name}`, import.meta.url)));
const DATA = fixture("zkpi.json");
const ENTRY = fixture("zkpi-entry.json");
const RANGE_ENTRY = fixture("zkpi-range-entry.json");
// the four contract cards of the published file, by their ids
const CARD = Object.fromEntries(DATA.contracts.map((entry) => [entry.card.id, entry]));
const WEEK = CARD["SOL-BURN-7E"].contracts[0];
const RANGE = { ...CARD["SOL-BURN-RANGE-7E"].contracts[0], kind: "range" };

// The quote service's answer to `contracts` with the week's over and under and the week's
// range on the chain, as `program/services/tests/kpi.rs` sees them once both cards are
// approved: the prices are the ones of `tests/fixtures/zkpi/onchain_approved.json`.
const live = () => ({
  network: "localnet", test_tokens: true, most_units: 500,
  contracts: [
    {
      contract: ENTRY.contract, card: "SOL-BURN-7E", kind: "over_under", index: 1,
      first_epoch: 1097, last_epoch: 1103, level: "3011.907401", levels: ["3011.907401"],
      settles_on: WEEK.settles_on, closes_at: WEEK.closes_at, state: "open", counted: 2,
      sum: "800.495244", outcome: null, outcome_side: null, open_units: 0,
      asks: { yes: "0.104186", no: null },
      sides: [{ side: 0, name: "no", ask: null }, { side: 1, name: "yes", ask: "0.104186" }],
    },
    {
      contract: RANGE_ENTRY.contract, card: "SOL-BURN-RANGE-7E", kind: "range", index: 1,
      first_epoch: 1097, last_epoch: 1103, level: "3000.598682",
      levels: ["3000.598682", "3053.752522"],
      settles_on: RANGE.settles_on, closes_at: RANGE.closes_at, state: "open", counted: 2,
      sum: "800.495244", outcome: null, outcome_side: null, open_units: 0,
      asks: { yes: null, no: null },
      sides: [{ side: 0, name: "low", ask: null }, { side: 1, name: "mid", ask: "0.080881" },
        { side: 2, name: "high", ask: "0.090162" }],
    },
  ],
});

const parties = () => ({
  me: fromBase58(ENTRY.taker), relayer: fromBase58(ENTRY.relayer),
  program: fromBase58(ENTRY.program), maker: fromBase58(ENTRY.maker),
  contract: fromBase58(ENTRY.contract),
  asked: { side: "yes", units: 100, price: ENTRY.quote.price },
});
const message = () => fromBase64(ENTRY.quote.message);

test("a number is read exactly or not at all", () => {
  assert.equal(millionths("427.336257"), 427_336_257n);
  assert.equal(millionths("0.104186"), 104_186n);
  assert.equal(millionths("2400"), 2_400_000_000n);
  assert.equal(millionths("-0.5"), -500_000n);
  for (const bad of ["", "1.2345678", "1e3", "abc", "1,000", null, "0x10"]) {
    assert.throws(() => millionths(bad), /not a number/);
  }
  assert.equal(shown(427_336_257n), "427.33");
  assert.equal(shown(3_011_907_401n, 0), "3,011");
  assert.equal(shown(10_418_600n, 6), "10.418600");
  assert.equal(shown(-1_500_000n, 1), "-1.5");
  assert.equal(shown(11_000_000_000n, 2), "11,000.00");
  assert.equal(placesFor("percent a year"), 3);
  assert.equal(placesFor("SOL an epoch"), 2);
});

test("the three indices of epoch 1098 are shown as they were measured", () => {
  assert.deepEqual(DATA.markets.map((market) => market.card.id),
    ["SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP"]);
  const [burn, tips, stake] = DATA.markets;
  assert.equal(burn.index, "427.336257");
  assert.equal(tips.index, "1478.442565");
  assert.equal(stake.index, "5.044975");
  for (const market of DATA.markets) {
    assert.equal(market.epoch, 1098);
    assert.equal(market.collar.status, "approved");
    assert.equal(market.history.length, 90);
    const place = inCollar(market.index, market.collar.floor, market.collar.cap);
    assert.ok(place > 0 && place < 1, market.card.id);
    // every card says what it measures, how, and how to work the value out again
    for (const part of ["summary", "formula", "missing", "replay"]) {
      assert.ok(market.card[part].length > 20, `${market.card.id} ${part}`);
    }
    assert.match(market.card.sha256, /^[0-9a-f]{64}$/);
  }
  assert.ok(Math.abs(inCollar("5.044975", "4.1", "7.2") - 0.3048) < 0.0001);
  assert.equal(inCollar("9", "4.1", "7.2"), 1);
  assert.equal(inCollar("1", "4.1", "7.2"), 0);
  assert.equal(inCollar("1", "5", "5"), 0);
  // the history that came from Trillium is credited
  assert.deepEqual(DATA.credits, [{ name: "Fueled By Trillium | Solana", licence: "CC BY 4.0" }]);
  // and the week's contract is named with its level
  assert.deepEqual(DATA.contracts.map((entry) => [entry.card.id, entry.kind, entry.status]), [
    ["SOL-BURN-7E", "over_under", "listed"], ["JITO-TIPS-7E", "over_under", "proposed"],
    ["SOL-APY-7E", "over_under", "proposed"], ["SOL-BURN-RANGE-7E", "range", "proposed"]]);
  assert.deepEqual([WEEK.first_epoch, WEEK.last_epoch, WEEK.levels], [1097, 1103, ["3011.907401"]]);
  assert.deepEqual(RANGE.levels, ["3000.598682", "3053.752522"]);
  // the range of a Friday is on the epochs of that Friday's over and under
  assert.deepEqual([RANGE.first_epoch, RANGE.last_epoch, RANGE.settles_on],
    [WEEK.first_epoch, WEEK.last_epoch, WEEK.settles_on]);
  // no price of a contract is in the published file: a price is the quote service's to give
  assert.doesNotMatch(JSON.stringify(DATA.contracts), /"asks"|"ask"|probabilit/);
});

test("a history is drawn from its own lowest to its own highest", () => {
  const drawn = historyLine(DATA.markets[0].history, 300, 60);
  assert.equal(drawn.epochs, 90);
  assert.deepEqual([drawn.from, drawn.to], [1009, 1098]);
  assert.match(drawn.path, /^M0\.0 \d+\.\d( L\d+\.\d \d+\.\d){89}$/);
  const values = DATA.markets[0].history.map((row) => Number(row.index));
  assert.equal(Number(drawn.low), Math.min(...values));
  assert.equal(Number(drawn.high), Math.max(...values));
  // the highest point is at the top of the box and the lowest at its foot
  const heights = [...drawn.path.matchAll(/[ML][\d.]+ ([\d.]+)/g)].map((found) => Number(found[1]));
  assert.equal(Math.min(...heights), 0);
  assert.equal(Math.max(...heights), 60);
  assert.deepEqual(historyLine([{ epoch: 1, index: "5" }], 300, 60),
    { path: "", low: null, high: null, epochs: 1 });
  // a flat history is a flat line, not a division by nothing
  const flat = historyLine([{ epoch: 1, index: "5" }, { epoch: 2, index: "5" }], 10, 10);
  assert.equal(flat.path, "M0.0 10.0 L10.0 10.0");
});

test("time left is said in the two units that matter", () => {
  assert.equal(timeLeft(1_796_200_385, 1_795_915_862), "3 days 7 hours");
  assert.equal(timeLeft(3_700, 0), "1 hour 1 minute");
  assert.equal(timeLeft(86_400, 0), "1 day");
  assert.equal(timeLeft(59, 0), "0 minutes");
  assert.equal(timeLeft(120, 0), "2 minutes");
  assert.equal(timeLeft(10, 10), null);
  assert.equal(timeLeft(5, 10), null);
  assert.equal(utc(1_796_400_000), "2026-12-04 16:00 UTC");
});

test("a contract and a stake are each said in a sentence", () => {
  const open = { state: "open", counted: 2, first_epoch: 1097, last_epoch: 1103,
    sum: "800.495244", closes_at: 1_796_200_385 };
  assert.equal(contractLine(open, 1_795_915_862),
    "Entries stop in about 3 days 7 hours. 2 of 7 epochs counted, 800.495244 SOL so far.");
  assert.equal(contractLine({ ...open, state: "closed" }, 0),
    "Entries have stopped. 2 of 7 epochs counted, 800.495244 SOL so far.");
  assert.equal(contractLine({ ...open, state: "settled", sum: "3800.495244", outcome: "yes" }, 0),
    "Settled. The burn over its epochs came to 3800.495244 SOL, so YES was paid.");
  assert.match(contractLine({ ...open, state: "pays back" }, 0), /paid back what it put in/);
  assert.equal(stakeLine({ side: "yes", units: 100, paid: "10.418600", state: "open" }),
    "100 units of YES, for 10.418600 test USDC. It is paid when the contract settles.");
  assert.match(stakeLine({ side: "no", units: 1, paid: "0.9", state: "lost" }), /^1 unit of NO.*It lost\.$/);
  assert.match(stakeLine({ side: "yes", units: 2, paid: "1", state: "won" }), /paid 1\.00 a unit/);
  // a range's stake is said by its side's name, and its contract by what it sums
  assert.equal(stakeLine({ side: "mid", units: 100, paid: "8.088100", state: "open" }),
    "100 units of MID, for 8.088100 test USDC. It is paid when the contract settles.");
  assert.match(stakeLine({ side: "high", units: 50, paid: "4.508100", state: "lost" }), /^50 units of HIGH.*It lost\.$/);
  assert.throws(() => stakeLine({ side: "maybe", units: 1, paid: "1", state: "open" }), /not a side/);
  assert.equal(contractLine({ ...open, kind: "range", state: "settled", sum: "3025.495244", outcome: "mid" }, 0),
    "Settled. The burn over its epochs came to 3025.495244 SOL, so MID was paid.");
  const tips = wording("tips");
  assert.equal(contractLine({ ...open, sum: "2911.120000" }, 1_795_915_862, tips),
    "Entries stop in about 3 days 7 hours. 2 of 7 epochs counted, 2911.120000 SOL so far.");
  assert.equal(contractLine({ ...open, state: "settled", sum: "35.100000", outcome: "yes" }, 0, wording("apy")),
    "Settled. The summed staking return over its epochs came to 35.100000 percent, so YES was paid.");
});

test("the entry the service prepared is the one asked for, and is taken", () => {
  const checked = checkEntry(message(), parties());
  assert.equal(checked.pays, 10_418_600n);
  assert.equal(checked.wins, 100_000_000n);
  assert.equal(checked.maker, ENTRY.maker);
  assert.equal(checked.quote.side, 1);
  // the house quotes the units asked for and no more
  assert.equal(checked.quote.units, 100n);
  assert.equal(checked.quote.lastSlot, ENTRY.quote.last_slot);
  assert.equal(BigInt(`0x${ENTRY.quote.id}`).toString(), checked.quote.id);
  // the plain summary: what is bought and for how much, what it pays and when, and the most
  // that can be lost, each from the transaction's own figures
  assert.deepEqual(quoteLines(checked, ENTRY.quote, 100, "yes"), {
    price: "0.104186",
    lines: [
      "You buy 100 YES for 10.4186 test USDC, and pay a fee of 0.15.",
      "You receive 100.00 test USDC if the burn reaches the level. Otherwise you receive nothing.",
    ],
    worst: "Most you can lose: 10.4186 test USDC, plus the fee.",
  });
  assert.match(quoteLines(checked, ENTRY.quote, 100, "no").lines[1], /unless the burn reaches the level/);
  // on another index the summary names what that index measures
  assert.match(quoteLines(checked, ENTRY.quote, 100, "yes", paidWhen(WEEK, "yes", wording("tips"))).lines[1],
    /if the tips reach the level/);
  assert.equal(paidWhen(WEEK, "no", wording("apy")), "unless the summed staking return reaches the level");
  // figures that are not the transaction's are not shown as if they were
  assert.throws(() => quoteLines(checked, { ...ENTRY.quote, pays: "10.418599" }, 100, "yes"),
    /not the ones in the transaction/);
});

test("an entry that is not what was asked for is not signed", () => {
  const refused = (change, said) => {
    const given = parties();
    change(given);
    assert.throws(() => checkEntry(message(), given), said);
  };
  const other = fromBase58("11111111111111111111111111111112");
  refused((given) => { given.asked.side = "no"; }, /another side/);
  // a side of a range is not a side of this over and under, by its name or by its number
  refused((given) => { given.asked.side = "high"; }, /another side/);
  refused((given) => { given.asked.side = "low"; }, /another side/);
  refused((given) => { given.asked.side = "maybe"; }, /not a side/);
  refused((given) => { given.asked.price = "0.104185"; }, /price is not the one shown/);
  refused((given) => { given.asked.units = 501; }, /fewer units/);
  refused((given) => { given.asked.units = 0; }, /fewer units/);
  refused((given) => { given.asked.units = 99; }, /not for the quote the house signed/);
  refused((given) => { given.contract = other; }, /another contract/);
  refused((given) => { given.maker = other; }, /not this program's and this maker's/);
  refused((given) => { given.program = other; }, /program you did not ask for/);
  refused((given) => { given.relayer = other; }, /not the one paying/);
  refused((given) => { given.me = other; }, /other than you and the service/);
  // the visitor as the payer, or the service as the taker, is not this entry
  refused((given) => { [given.me, given.relayer] = [given.relayer, given.me]; }, /not the one paying/);
});

test("a message changed after the house signed is not signed", () => {
  const bytes = message();
  // where the two instructions' data sit in the message
  const find = (part) => {
    for (let at = 0; at + part.length <= bytes.length; at += 1) {
      if (part.every((byte, n) => bytes[at + n] === byte)) return at;
    }
    throw new Error("not found");
  };
  const tag = find([...new TextEncoder().encode("KPIQUOTE")]);
  const changed = (at, said) => {
    const copy = bytes.slice();
    copy[at] ^= 1;
    assert.throws(() => checkEntry(copy, parties()), said);
  };
  // the quote's taker, contract, side, units and price, each one bit
  changed(tag + 72, /for someone else/);
  changed(tag + 104, /another contract/);
  changed(tag + 136, /another side/);
  changed(tag + 137 + 7, /not for the quote the house signed|fewer units/);
  changed(tag + 145, /price is not the one shown/);
  // the check's own layout: one signature, its parts in the instruction itself
  changed(tag - 112, /not of one signature on one quote/);
  changed(tag - 112 + 4, /not of one signature on one quote/);
  // the entry: its tag, its units, the price it sends
  const entry = bytes.length - 42;
  assert.equal(bytes[entry], 12);
  changed(entry, /not an entry/);
  changed(entry + 1, /not for the quote the house signed/);
  changed(entry + 18, /not for the quote the house signed/);
  // and a message cut short, or with bytes after its end, is not read at all
  assert.throws(() => checkEntry(bytes.slice(0, bytes.length - 1), parties()), /ends early/);
  assert.throws(() => checkEntry(Uint8Array.from([...bytes, 0]), parties()), /after its end/);
});

test("what the house signed is read as a quote or refused", () => {
  const bytes = message();
  let tag = 0;
  const word = new TextEncoder().encode("KPIQUOTE");
  while (!word.every((byte, n) => bytes[tag + n] === byte)) tag += 1;
  const quote = readQuote(bytes.slice(tag, tag + 169));
  assert.equal(base58(quote.taker), ENTRY.taker);
  assert.equal(base58(quote.contract), ENTRY.contract);
  assert.equal(base58(quote.program), ENTRY.program);
  assert.deepEqual([quote.side, quote.units, quote.price], [1, 100n, 104_186n]);
  assert.throws(() => readQuote(bytes.slice(tag, tag + 168)), /not a quote/);
  assert.throws(() => readQuote(bytes.slice(tag + 1, tag + 170)), /not a quote/);
  assert.equal(fromBase58(ED25519_PROGRAM).length, 32);
});

test("a perp's mark is the chain's, and nothing where there is none", () => {
  const rows = [
    { market: "SOL-REV-PERP", tenor: "7E", mark: 427_336_257 },
    { market: "SOL-APY-PERP", tenor: "7E", mark: 5_044_975 },
    { market: "JITO-MEV-PERP", tenor: "7E", mark: null },
  ];
  assert.equal(markOf(rows, "SOL-REV-PERP", 2), "427.33");
  assert.equal(markOf(rows, "SOL-APY-PERP", 3), "5.044");
  assert.equal(markOf(rows, "JITO-MEV-PERP", 2), null);
  assert.equal(markOf(rows, "not listed", 2), null);
  assert.equal(markOf([], "SOL-REV-PERP", 2), null);
});

test("where an observation was read is said in words", () => {
  assert.equal(sourceWords("chain"), "Solana, by the reader");
  assert.equal(sourceWords("trillium"), "Trillium's history");
  assert.equal(sourceWords(null), "nothing yet");
  // every source the page's data names is one of the two
  for (const market of DATA.markets) {
    for (const row of market.history) assert.ok(["chain", "trillium"].includes(row.source), row.source);
  }
});

test("a sum someone pays is written in full, with nothing rounded", () => {
  assert.equal(inFull(10_418_600n), "10.4186");
  assert.equal(inFull(100_000_000n), "100.00");
  assert.equal(inFull(150_000n), "0.15");
  assert.equal(inFull(1n), "0.000001");
  assert.equal(inFull(1_234_500_000n), "1,234.50");
});

test("a contract asks a plain question, with its level in full", () => {
  const [open, next] = CARD["SOL-BURN-7E"].contracts;
  assert.equal(question(open), "Will Solana burn 3,011.907401 SOL or more over epochs 1097 to 1103?");
  assert.equal(question(next), "The level for epochs 1104 to 1110 is not set yet.");
  // a row from a service built before a range existed has its one level under `level`
  assert.equal(question({ first_epoch: 1097, last_epoch: 1103, level: "3011.907401" }), question(open));
  assert.deepEqual(levelsOf({ level: "3011.907401" }), ["3011.907401"]);
  assert.equal(levelsOf({ level: null, levels: null }), null);
});

test("each card's question is in the words of what its index measures", () => {
  const asked = (id) => question(CARD[id].contracts[0], wordsFor(CARD[id]));
  assert.equal(asked("SOL-BURN-7E"), "Will Solana burn 3,011.907401 SOL or more over epochs 1097 to 1103?");
  assert.equal(asked("JITO-TIPS-7E"), "Will Jito tips come to 10,240.946975 SOL or more over epochs 1097 to 1103?");
  // the staking return's level is a sum of seven rates: the mean is said beside it
  assert.equal(asked("SOL-APY-7E"),
    "Will Solana's staking return, summed over epochs 1097 to 1103, come to 34.858361 percent or more? That is a mean of 4.979 percent a year, rounded down.");
  assert.equal(millionths("34.858361") / 7n, 4_979_765n);
  assert.equal(question(RANGE, wordsFor(CARD["SOL-BURN-RANGE-7E"])),
    "How much SOL will Solana burn over epochs 1097 to 1103?");
  assert.equal(question({ ...CARD["SOL-BURN-RANGE-7E"].contracts[1], kind: "range" }),
    "The levels for epochs 1104 to 1110 are not set yet.");
  // a measure the page has no words of its own for is asked in the index's own title and unit
  const other = wording("fees", { title: "SOL collected by Axiom", unit: "SOL" });
  assert.equal(question(WEEK, other),
    "Will SOL collected by Axiom, summed over epochs 1097 to 1103, come to 3,011.907401 SOL or more?");
  assert.equal(wordsFor(null).noun, "the sum");
});

test("a range has three sides, each with its bounds in words and its own price", () => {
  const [, range] = live().contracts;
  assert.equal(kindOf(range), "range");
  assert.equal(kindOf({ levels: ["1", "2"] }), "range");
  assert.equal(kindOf({ level: "1" }), "over_under");
  assert.deepEqual(sidesOf(range), [
    { name: "low", label: "LOW", ask: null, bounds: "Below 3,000.598682 SOL" },
    { name: "mid", label: "MID", ask: "0.080881",
      bounds: "3,000.598682 SOL or more, and below 3,053.752522 SOL" },
    { name: "high", label: "HIGH", ask: "0.090162", bounds: "3,053.752522 SOL or more" },
  ]);
  assert.deepEqual([askOf(range, "low"), askOf(range, "mid"), askOf(range, "high")],
    [null, "0.080881", "0.090162"]);
  // the bounds meet: where LOW ends MID begins, and where MID ends HIGH begins
  assert.equal(sideBounds(range, "low"), "Below 3,000.598682 SOL");
  assert.equal(sideBounds(range, "yes"), null);
  // an over and under is drawn YES then NO, with the level as each side's bound
  const [burn] = live().contracts;
  assert.deepEqual(sidesOf(burn), [
    { name: "yes", label: "YES", ask: "0.104186", bounds: "3,011.907401 SOL or more" },
    { name: "no", label: "NO", ask: null, bounds: "Below 3,011.907401 SOL" },
  ]);
  // from a service that gives YES and NO under `asks` alone, they are read there
  assert.deepEqual(sidesOf({ ...burn, sides: undefined }).map((side) => side.ask), ["0.104186", null]);
  // a contract the published file names has its sides and bounds and no price
  assert.deepEqual(sidesOf(RANGE).map((side) => [side.label, side.ask]),
    [["LOW", null], ["MID", null], ["HIGH", null]]);
  assert.deepEqual(sidesOf({ ...RANGE, levels: null }).map((side) => side.bounds), [null, null, null]);
  // a side's number on the chain is how many levels the sum reaches
  assert.deepEqual(SIDES.range.map(sideNumber), [0, 1, 2]);
  assert.deepEqual(SIDES.over_under.map(sideNumber), [0, 1]);
  assert.deepEqual(SIDES.range.map(sideLabel), ["LOW", "MID", "HIGH"]);
  assert.throws(() => sideNumber("maybe"), /not a side/);
  // what a ticket on MID costs and pays
  assert.deepEqual(ticketRows(askOf(range, "mid"), 100), { pays: "8.0881", receives: "100.00", profit: "91.9119" });
});

test("the entry into a side of a range is checked as an over and under's is", () => {
  const parties = (side = "mid") => ({
    me: fromBase58(RANGE_ENTRY.taker), relayer: fromBase58(RANGE_ENTRY.relayer),
    program: fromBase58(RANGE_ENTRY.program), maker: fromBase58(RANGE_ENTRY.maker),
    contract: fromBase58(RANGE_ENTRY.contract),
    asked: { side, units: 100, price: RANGE_ENTRY.quote.price },
  });
  const bytes = fromBase64(RANGE_ENTRY.quote.message);
  assert.deepEqual([RANGE_ENTRY.quote.side, RANGE_ENTRY.quote.side_number, RANGE_ENTRY.quote.price],
    ["mid", 1, "0.080881"]);
  const checked = checkEntry(bytes, parties());
  assert.equal(checked.quote.side, 1);
  assert.equal(checked.pays, 8_088_100n);
  assert.equal(checked.wins, 100_000_000n);
  const [, range] = live().contracts;
  assert.deepEqual(quoteLines(checked, RANGE_ENTRY.quote, 100, "mid", paidWhen(range, "mid")), {
    price: "0.080881",
    lines: [
      "You buy 100 MID for 8.0881 test USDC, and pay a fee of 0.15.",
      "You receive 100.00 test USDC if the burn comes to 3,000.598682 SOL or more, and below 3,053.752522 SOL. Otherwise you receive nothing.",
    ],
    worst: "Most you can lose: 8.0881 test USDC, plus the fee.",
  });
  assert.equal(paidWhen(range, "low"), "if the burn comes to below 3,000.598682 SOL");
  assert.equal(paidWhen(range, "high"), "if the burn comes to 3,053.752522 SOL or more");
  assert.throws(() => paidWhen({ kind: "range", levels: null }, "mid"), /levels are not set/);
  // a quote for MID is not one for LOW or HIGH, nor for YES, whose number MID shares, at
  // another price, nor one into the over and under on the same epochs
  assert.throws(() => checkEntry(bytes, parties("low")), /another side/);
  assert.throws(() => checkEntry(bytes, parties("high")), /another side/);
  assert.throws(() => checkEntry(bytes, { ...parties(), asked: { side: "mid", units: 100, price: "0.090162" } }),
    /price is not the one shown/);
  assert.throws(() => checkEntry(bytes, { ...parties(), contract: fromBase58(ENTRY.contract) }), /another contract/);
  // the side's byte in what the house signed, changed to HIGH's, is not signed for MID
  let tag = 0;
  const word = new TextEncoder().encode("KPIQUOTE");
  while (!word.every((byte, n) => bytes[tag + n] === byte)) tag += 1;
  assert.equal(bytes[tag + 136], 1);
  const other = bytes.slice();
  other[tag + 136] = 2;
  assert.throws(() => checkEntry(other, parties()), /another side/);
  assert.throws(() => checkEntry(other, parties("high")), /not for the quote the house signed/);
});

test("a proposed card is shown with its question and no price and nothing to enter", () => {
  // with the quote service down: every card's contracts are the published file's
  const offline = shownContracts(DATA, null);
  assert.deepEqual(offline.map((item) => [item.row.card, item.row.last_epoch, item.proposed]), [
    ["SOL-BURN-7E", 1103, false], ["SOL-BURN-7E", 1110, false],
    ["JITO-TIPS-7E", 1103, true], ["JITO-TIPS-7E", 1109, true],
    ["SOL-APY-7E", 1103, true], ["SOL-APY-7E", 1109, true],
    ["SOL-BURN-RANGE-7E", 1103, true], ["SOL-BURN-RANGE-7E", 1110, true]]);
  for (const item of offline) {
    assert.equal(enterable(item), false);
    assert.ok(sidesOf(item.row, wordsFor(item.entry)).every((side) => side.ask === null));
  }
  // With it up and only the approved card on the chain: the chain's contract first, then the
  // proposed cards' from the file. The approved card's unlisted contract is not shown.
  const answer = live();
  answer.contracts.pop();
  const shownNow = shownContracts(DATA, answer);
  assert.deepEqual(shownNow.map((item) => [item.row.card, item.row.last_epoch, item.proposed, enterable(item)]), [
    ["SOL-BURN-7E", 1103, false, true],
    ["JITO-TIPS-7E", 1103, true, false], ["JITO-TIPS-7E", 1109, true, false],
    ["SOL-APY-7E", 1103, true, false], ["SOL-APY-7E", 1109, true, false],
    ["SOL-BURN-RANGE-7E", 1103, true, false], ["SOL-BURN-RANGE-7E", 1110, true, false]]);
  const range = shownNow.find((item) => item.row.card === "SOL-BURN-RANGE-7E");
  assert.equal(range.row.kind, "range");
  assert.equal(question(range.row, wordsFor(range.entry)), "How much SOL will Solana burn over epochs 1097 to 1103?");
  assert.equal(range.row.contract, null);
  // A proposed card's contract that is on the chain all the same, whatever the service says
  // of its prices, is shown once, as proposed, with nothing to enter.
  const held = shownContracts(DATA, live());
  const twice = held.filter((item) => item.row.card === "SOL-BURN-RANGE-7E" && item.row.last_epoch === 1103);
  assert.equal(twice.length, 1);
  assert.deepEqual([twice[0].proposed, enterable(twice[0]), twice[0].row.contract],
    [true, false, RANGE_ENTRY.contract]);
  // once the owner approves the card, the same row can be entered
  const approved = structuredClone(DATA);
  approved.contracts[3].status = "listed";
  const open = shownContracts(approved, live()).find((item) => item.row.card === "SOL-BURN-RANGE-7E");
  assert.deepEqual([open.proposed, enterable(open)], [false, true]);
  // and a contract that is closed, settled or not on the chain has no ticket
  for (const state of ["closed", "settled", "pays back", null]) {
    assert.equal(enterable({ row: { ...open.row, state }, proposed: false }), false);
  }
  assert.equal(enterable({ row: { ...open.row, contract: null }, proposed: false }), false);
  // a contract of the chain that the file no longer names has no card and is not proposed
  const old = shownContracts(DATA, { contracts: [{ ...live().contracts[0], card: null, last_epoch: 1090 }] });
  assert.deepEqual([old[0].entry, old[0].proposed], [null, false]);
  assert.deepEqual(shownContracts(null, null), []);
});

test("a proposed card shows how its price rule did on history, from the file's figures", () => {
  assert.equal(measuredLine(CARD["SOL-BURN-RANGE-7E"].measured, CARD["SOL-BURN-RANGE-7E"].sides),
    "Measured on 185 windows of epochs 908 to 1098: the house's price rule scores 0.216, where even odds score 0.6667. Lower is better. Paid: LOW in 49%, MID in 15%, HIGH in 36%.");
  assert.equal(measuredLine(CARD["JITO-TIPS-7E"].measured, CARD["JITO-TIPS-7E"].sides),
    "Measured on 185 windows of epochs 908 to 1098: the house's price rule scores 0.0691, where even odds score 0.25. Lower is better. Paid: NO in 56%, YES in 44%.");
  assert.equal(measuredLine(CARD["SOL-APY-7E"].measured, CARD["SOL-APY-7E"].sides).includes("scores 0.0397"), true);
  // with no measurement there is no figure, and none is made up
  assert.equal(measuredLine(null, ["no", "yes"]), null);
});

test("the contracts are grouped by when they settle, soonest first", () => {
  const groups = bySettlement(shownContracts(DATA, null));
  assert.deepEqual(groups.map((group) => [utc(group.settles_on), group.items.map((item) => item.row.card)]), [
    ["2026-12-04 16:00 UTC", ["SOL-BURN-7E", "JITO-TIPS-7E", "SOL-APY-7E", "SOL-BURN-RANGE-7E"]],
    ["2026-12-11 16:00 UTC", ["SOL-BURN-7E", "JITO-TIPS-7E", "SOL-APY-7E", "SOL-BURN-RANGE-7E"]],
  ]);
  // a contract with no such moment is in a last group of its own
  const mixed = bySettlement([
    { row: { settles_on: null, card: "old" } }, { row: { settles_on: 20, card: "b" } },
    { row: { settles_on: 10, card: "a" } }, { row: { settles_on: 20, card: "c" } },
  ]);
  assert.deepEqual(mixed.map((group) => [group.settles_on, group.items.map((item) => item.row.card)]),
    [[10, ["a"]], [20, ["b", "c"]], [null, ["old"]]]);
  assert.deepEqual(bySettlement([]), []);
});

test("the ticket's rows are the price times the units, before the fee", () => {
  assert.deepEqual(ticketRows("0.104186", 100), { pays: "10.4186", receives: "100.00", profit: "89.5814" });
  assert.deepEqual(ticketRows("0.104186", 1), { pays: "0.104186", receives: "1.00", profit: "0.895814" });
  // what the house then quotes for the same size is the same sum
  assert.equal(ticketRows(ENTRY.quote.price, 100).pays, inFull(millionths(ENTRY.quote.pays)));
  for (const units of [0, -1, 1.5, Number.NaN]) assert.equal(ticketRows("0.104186", units), null);
  assert.equal(ticketRows(null, 10), null);
});

test("the notice bar says when the contract settles and how long that is", () => {
  const friday = WEEK.settles_on;   // Friday 4 December 2026, 16:00 UTC
  assert.equal(settleLine(friday, friday - (5 * 86_400 + 13 * 3_600 + 49 * 60 + 30)),
    "Settles Fri 4 Dec 16:00 UTC · 5d 13h 49m");
  assert.equal(settleLine(friday, friday - 59), "Settles Fri 4 Dec 16:00 UTC · 0d 0h 0m");
  assert.equal(settleLine(friday, friday), "Settling since Fri 4 Dec 16:00 UTC");
});

test("the glossary explains each word in a sentence or two and overclaims nothing", () => {
  assert.deepEqual(Object.keys(GLOSSARY).sort(),
    ["average", "collar", "mark", "observation", "proposed", "range", "unit", "window"]);
  for (const [term, text] of Object.entries(GLOSSARY)) {
    assert.ok(text.length > 40 && text.split(". ").length <= 3, term);
    assert.doesNotMatch(text, /anonymous|untraceable|zero leakage|guaranteed|trustless|oracle-free/i, term);
  }
});
