// The zKPI options page: its model and the page as files. The published file is the one
// `python -m zkpi publish` makes from the indices of epoch 1098 (`fixtures/zkpi-options.json`,
// held to the Python by tests/test_zkpi_option.py). The service's rows and its quotes are ones
// the quote service gave on a local SVM with both cards of options approved
// (`fixtures/zkpi-option-entry.json`, written by program/services/tests/kpi.rs): a call asked
// for by itself, and a straddle of two legs. The settlement rule is held to the cases the
// program's own copy is held to (tests/fixtures/zkpi/slope_cases.json).

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { checkEntry, fromBase58, fromBase64, inFull, millionths, stakeLine } from "../zkpi/model.js";
import {
  GLOSSARY, HIGH, LOW, MOST_LEGS, capWords, chainRows, chainStatus, checkLegs, expiryLine, legOf,
  legPays, legReceives, legWords, levelText, meanOf, measuredLine, optionOf, optionSide, payoff,
  payoffChart, paysWhen, pickable, quoteSummary, slopeEntry, slopeSplit, stakeWords, takes, ticket,
  withLeg, writerReceives,
} from "../zkpi/options/model.js";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const fixture = (name) => JSON.parse(read(`test/fixtures/${name}`));
const DATA = fixture("zkpi-options.json");
const ENTRY = fixture("zkpi-option-entry.json");
const CASES = JSON.parse(read("../tests/fixtures/zkpi/slope_cases.json"));
const [TIPS, RETURN] = DATA.cards;
// this Friday's chain of tips, and the same card once its owner has approved it
const CHAIN = TIPS.chains[0];
const LISTED = { ...TIPS, status: "listed" };
// the quote service's answer to `options`, with the two contracts the fixture's quotes are on
const live = () => ({
  network: "localnet", test_tokens: true, most_units: ENTRY.most_units, fee_bps: ENTRY.fee_bps,
  options: structuredClone(ENTRY.options),
});
const rows = () => chainRows(CHAIN, live());
// the call and the put struck at a mean of 1,620 SOL an epoch
const at1620 = () => rows()[3];
const UNIT = "SOL an epoch";

test("the settlement rule is the program's, case by case", () => {
  assert.equal(CASES.splits.length, 82);
  for (const made of CASES.splits) {
    const split = slopeSplit(BigInt(made.units), BigInt(made.value), BigInt(made.low), BigInt(made.high));
    assert.equal(split.high, BigInt(made.to_high), JSON.stringify(made));
    assert.equal(split.low, BigInt(made.to_low), JSON.stringify(made));
    // the two parts are always exactly 1.00 a unit
    assert.equal(split.high + split.low, BigInt(made.units) * 1_000_000n);
  }
  // at or below the low level the high side has nothing, and at or above the high level all
  assert.deepEqual(slopeSplit(5, 100, 100, 200), { high: 0n, low: 5_000_000n });
  assert.deepEqual(slopeSplit(5, 200, 100, 200), { high: 5_000_000n, low: 0n });
  // a third does not divide: the high side is rounded down and the low side has the rest
  assert.deepEqual(slopeSplit(1, 1, 0, 3), { high: 333_333n, low: 666_667n });
  assert.throws(() => slopeSplit(0, 1, 0, 3), /units/);
  assert.throws(() => slopeSplit(1, 1, 3, 3), /levels rise/);
  assert.throws(() => slopeSplit(1, 1, -1, 3), /levels rise/);
  assert.throws(() => slopeSplit(1, -1, 0, 3), /never negative/);
});

test("the money of an entry and its fee are the program's, case by case", () => {
  assert.equal(CASES.entries.length, 51);
  for (const made of CASES.entries) {
    const entry = slopeEntry(BigInt(made.units), BigInt(made.price), BigInt(made.fee_bps));
    assert.deepEqual([entry.taker, entry.maker, entry.fee].map(String), [made.taker, made.maker, made.fee], JSON.stringify(made));
  }
  // at 15 hundredths of a percent the two fees meet at a price of 0.015: below it a tenth of
  // the price is the lower, above it the fee on the unit
  assert.equal(slopeEntry(1, 14_990, 15).fee, 1_499n);
  assert.equal(slopeEntry(1, 15_010, 15).fee, 1_500n);
  assert.throws(() => slopeEntry(1, 1_000_000, 15), /below one/);
  assert.throws(() => slopeEntry(1, 0, 15), /above nothing/);
  assert.throws(() => slopeEntry(1, 5, 1_001), /fee/);
});

test("an even number is a call and an odd one a put, and each has its side", () => {
  assert.deepEqual([0, 1, 6, 7, 40, 41].map(optionOf), ["call", "put", "call", "put", "call", "put"]);
  assert.throws(() => optionOf(256), /number/);
  assert.throws(() => optionOf(1.5), /number/);
  assert.deepEqual([optionSide("call"), optionSide("put")], [HIGH, LOW]);
  assert.throws(() => optionSide("straddle"), /not an option/);
  assert.equal(takes("call", HIGH), "buy");
  assert.equal(takes("call", LOW), "write");
  assert.equal(takes("put", LOW), "buy");
  assert.equal(takes("put", HIGH), "write");
  assert.throws(() => takes("put", 2), /not a side/);
  // every contract of the published file says what its number says
  for (const card of DATA.cards) {
    for (const chain of card.chains) {
      for (const made of chain.options) {
        assert.equal(made.option, optionOf(made.number));
        assert.equal(made.side, optionSide(made.option));
      }
    }
  }
});

test("a level is written as a mean an epoch, with nothing rounded", () => {
  assert.equal(meanOf("11340", 7), 1_620_000_000n);
  assert.equal(levelText("11340", 7), "1,620.00");
  assert.equal(levelText("35.343", 7), "5.049");
  // every strike, cap and floor of the published file is a mean times its epochs
  for (const card of DATA.cards) {
    for (const chain of card.chains) {
      for (const strike of chain.strikes) assert.equal(millionths(strike) % 7n, 0n);
      for (const made of chain.options) made.levels.forEach((level) => levelText(level, chain.epochs));
    }
  }
  // a level that is not one is refused and never rounded
  assert.throws(() => levelText("11341", 7), /not a mean/);
  assert.equal(meanOf("11341", 7), 1_620_142_857n);
  assert.throws(() => meanOf("7", 0), /an epoch at least/);
  // the plain name of each option: its cap or its floor, four steps from its strike
  assert.equal(capWords("call", ["11340", "16380"], 7), "call, capped at 2,340.00");
  assert.equal(capWords("put", ["6300", "11340"], 7), "put, floored at 900.00");
  assert.equal(paysWhen("call", ["11340", "16380"], 7, UNIT),
    "It pays nothing if the mean is at or below 1,620.00 SOL an epoch, the whole 1.00 a unit at or above 2,340.00 SOL an epoch, and in between in proportion.");
  assert.equal(paysWhen("put", ["6300", "11340"], 7, UNIT),
    "It pays nothing if the mean is at or above 1,620.00 SOL an epoch, the whole 1.00 a unit at or below 900.00 SOL an epoch, and in between in proportion.");
});

test("the published file has two cards of options, each with three chains of seven strikes", () => {
  assert.deepEqual(DATA.cards.map((card) => card.card.id), ["JITO-TIPS-OPT-7E", "SOL-APY-OPT-7E"]);
  assert.deepEqual(DATA.cards.map((card) => card.status), ["proposed", "proposed"]);
  assert.deepEqual(TIPS.chains.map((chain) => chain.name), ["this Friday", "next Friday", "the Friday 4 weeks on"]);
  assert.deepEqual(TIPS.terms, { strikes: 7, cap_steps: 4, epochs: 7 });
  assert.deepEqual(CHAIN.strikes.map((strike) => levelText(strike, 7)),
    ["1,080.00", "1,260.00", "1,440.00", "1,620.00", "1,800.00", "1,980.00", "2,160.00"]);
  assert.deepEqual(RETURN.chains[0].strikes.map((strike) => levelText(strike, 7)),
    ["4.968", "4.995", "5.022", "5.049", "5.076", "5.103", "5.13"]);
  // no price of an option is in the file: a price is the quote service's to give
  assert.doesNotMatch(JSON.stringify(DATA), /"(ask|asks|side_asks|probabilities|price)"/);
});

test("a chain is a row a strike, with what the chain holds of each contract", () => {
  const made = rows();
  assert.equal(made.length, 7);
  assert.deepEqual(made.map((row) => row.position), [0, 1, 2, 3, 4, 5, 6]);
  for (const row of made) {
    assert.equal(row.call.option, "call");
    assert.equal(row.put.option, "put");
    assert.equal(row.call.strike, row.strike);
    assert.equal(row.put.strike, row.strike);
  }
  // the two contracts the service's answer holds have their address, state and both prices
  const { call, put } = at1620();
  assert.deepEqual([call.number, call.contract, call.state], [6, ENTRY.options[0].contract, "open"]);
  assert.deepEqual([call.buy, call.write], ["0.085747", null]);
  assert.deepEqual([put.number, put.contract, put.state], [7, ENTRY.options[1].contract, "open"]);
  assert.deepEqual([put.buy, put.write], ["0.450278", "0.669722"]);
  // a contract the chain does not hold has no address and no price
  assert.deepEqual([made[0].call.contract, made[0].call.buy, made[0].call.write], [null, null, null]);
  // with the service down, nothing has one
  for (const row of chainRows(CHAIN, null)) {
    assert.equal(row.call.contract, null);
    assert.equal(row.put.buy, null);
  }
  // A contract at this number whose levels are not the file's is another contract: it is
  // shown with no price, and never traded as the one the page describes.
  const other = live();
  other.options[0].levels = ["11340.000000", "16381.000000"];
  assert.deepEqual([chainRows(CHAIN, other)[3].call.contract, chainRows(CHAIN, other)[3].call.buy], [null, null]);
  const elsewhere = live();
  elsewhere.options[0].last_epoch = 1109;
  assert.equal(chainRows(CHAIN, elsewhere)[3].call.contract, null);
  const range = live();
  range.options[0].kind = "range";
  assert.equal(chainRows(CHAIN, range)[3].call.contract, null);
  // a chain whose strikes are not set has no row
  assert.deepEqual(chainRows({ ...CHAIN, strikes: null, options: [] }, live()), []);
});

test("a proposed chain shows its strikes and has nothing to press", () => {
  // the card as it is published: proposed, whatever the chain holds of it
  assert.equal(chainStatus(TIPS, CHAIN, live()), "proposed, not listed");
  assert.equal(chainStatus(TIPS, CHAIN, null), "proposed, not listed");
  const { call, put } = at1620();
  for (const take of ["buy", "write"]) {
    assert.equal(pickable(TIPS, call, take), false);
    assert.equal(pickable(TIPS, put, take), false);
  }
  // approved, a side can be picked where the chain holds the contract open and the house
  // offers that side
  assert.equal(chainStatus(LISTED, CHAIN, live()), "open");
  assert.equal(pickable(LISTED, call, "buy"), true);
  assert.equal(pickable(LISTED, call, "write"), false);   // not offered
  assert.equal(pickable(LISTED, put, "buy"), true);
  assert.equal(pickable(LISTED, put, "write"), true);
  assert.equal(pickable(LISTED, rows()[0].call, "buy"), false);   // not on the chain
  assert.equal(pickable(LISTED, { ...put, state: "closed" }, "buy"), false);
  assert.equal(pickable(LISTED, null, "buy"), false);
  // and it says where the chain stands otherwise
  assert.equal(chainStatus(LISTED, CHAIN, null), "no price: the quote service is not running");
  assert.equal(chainStatus(LISTED, CHAIN, { options: [] }), "not listed yet");
  assert.equal(chainStatus(LISTED, { ...CHAIN, strikes: null }, live()), "strikes not set yet");
  const settled = live();
  for (const row of settled.options) row.state = "settled";
  assert.equal(chainStatus(LISTED, CHAIN, settled), "settled");
});

test("a leg is a side of one option, and a ticket has two at most", () => {
  const { call, put } = at1620();
  const bought = legOf(call, "buy", 10);
  assert.deepEqual(bought, {
    contract: call.contract, number: 6, option: "call", take: "buy", side: HIGH,
    strike: "11340", levels: ["11340", "16380"], price: "0.085747", units: 10,
  });
  const written = legOf(put, "write", 20);
  assert.deepEqual([written.side, written.take, written.price], [HIGH, "write", "0.669722"]);
  assert.equal(legOf(put, "buy", 10).side, LOW);
  assert.equal(legWords(bought, 7, UNIT), "Buy 10 units of the call, capped at 2,340.00, struck at 1,620.00 SOL an epoch");
  assert.equal(legWords({ ...written, units: 1 }, 7, UNIT), "Write 1 unit of the put, floored at 900.00, struck at 1,620.00 SOL an epoch");
  // a second pick is a second leg, the same pick again takes the first one's place, and a
  // third takes the place of the oldest
  assert.equal(MOST_LEGS, 2);
  const two = withLeg(withLeg([], bought), written);
  assert.deepEqual(two, [bought, written]);
  assert.deepEqual(withLeg(two, { ...bought, units: 50 }), [written, { ...bought, units: 50 }]);
  const third = legOf(put, "buy", 5);
  assert.deepEqual(withLeg(two, third), [written, third]);
});

test("what a leg receives is its side's part of the settlement rule's split", () => {
  const { call, put } = at1620();
  const [buyCall, buyPut, writePut] = [legOf(call, "buy", 100), legOf(put, "buy", 50), legOf(put, "write", 20)];
  const sum = (mean) => millionths(mean) * 7n;
  // the call: nothing at or below its strike, in proportion up to its cap, and all beyond
  assert.equal(legReceives(buyCall, sum("1620")), 0n);
  assert.equal(legReceives(buyCall, sum("1000")), 0n);
  assert.equal(legReceives(buyCall, sum("1980")), 50_000_000n);
  assert.equal(legReceives(buyCall, sum("2340")), 100_000_000n);
  assert.equal(legReceives(buyCall, sum("9000")), 100_000_000n);
  // the sum the services' test settles at, 12,658.175108: a hundred units are paid 26.154268
  assert.equal(legReceives(buyCall, 12_658_175_108n), 26_154_268n);
  assert.equal(legReceives(buyCall, 12_658_175_108n), slopeSplit(100, 12_658_175_108n, 11_340_000_000n, 16_380_000_000n).high);
  // the put: nothing at or above its strike, all at or below its floor
  assert.equal(legReceives(buyPut, sum("1620")), 0n);
  assert.equal(legReceives(buyPut, sum("1260")), 25_000_000n);
  assert.equal(legReceives(buyPut, sum("900")), 50_000_000n);
  // whoever writes it has the rest of every unit
  for (const mean of ["800", "900", "1000.5", "1620", "2000"]) {
    assert.equal(legReceives({ ...buyPut, units: 20 }, sum(mean)) + legReceives(writePut, sum(mean)), 20_000_000n);
  }
});

test("the ticket's figures and its chart are made from the settlement rule", () => {
  const { call, put } = at1620();
  const straddle = [legOf(call, "buy", 10), legOf(put, "buy", 10)];
  const figures = ticket(straddle, 15);
  // what is paid is the price times the units, and each unit holds 1.00 in the escrow
  assert.deepEqual([figures.pays, figures.fee], [857_470n + 4_502_780n, 30_000n]);
  assert.deepEqual([figures.locked, figures.house], [20_000_000n, 20_000_000n - 5_360_250n]);
  // a straddle pays nothing with the mean at the strike, and one leg's whole at either end
  assert.deepEqual([figures.most, figures.least, figures.worst], [10_000_000n, 0n, 5_360_250n]);
  // what it pays across the mean: at each turn and a little beyond the first and the last
  const points = payoff(straddle, 7);
  assert.deepEqual(points.map((point) => [inFull(point.mean), inFull(point.receives)]), [
    ["720.00", "10.00"], ["900.00", "10.00"], ["1,620.00", "0.00"], ["2,340.00", "10.00"], ["2,520.00", "10.00"]]);
  for (const point of points) {
    assert.equal(point.receives, straddle.reduce((total, leg) => total + legReceives(leg, point.sum), 0n));
  }
  const chart = payoffChart(straddle, 7, 320, 120);
  assert.equal(chart.path, "M0.0 0.0 L32.0 0.0 L160.0 120.0 L288.0 0.0 L320.0 0.0");
  assert.deepEqual([chart.from, chart.to, chart.top, chart.most, chart.least, chart.pays],
    ["720.00", "2,520.00", "10.00", "10.00", "0.00", "5.36025"]);
  assert.deepEqual(chart.turns.map((turn) => turn.mean), ["900.00", "1,620.00", "2,340.00"]);
  // what is paid sits at its own height: 5.36025 of 10.00
  assert.equal(chart.paysY, (120 - 0.536025 * 120).toFixed(1));

  // one call bought: from nothing at the strike up to the whole at the cap
  const alone = [legOf(call, "buy", 100)];
  assert.deepEqual(payoff(alone, 7).map((point) => inFull(point.receives)), ["0.00", "0.00", "100.00", "100.00"]);
  const one = ticket(alone, 15);
  assert.deepEqual([one.pays, one.fee, one.most, one.least, one.worst], [8_574_700n, 150_000n, 100_000_000n, 0n, 8_574_700n]);
  // a put written: most of the unit is locked, and what comes back is what the buyer is not paid
  const written = ticket([legOf(put, "write", 20)], 15);
  assert.deepEqual([written.pays, written.fee, written.most, written.least, written.worst],
    [13_394_440n, 30_000n, 20_000_000n, 0n, 13_394_440n]);
  // a put bought beside the same put written is paid 1.00 a unit whatever the sum
  const both = ticket([legOf(put, "buy", 10), legOf(put, "write", 10)], 15);
  assert.deepEqual([both.most, both.least], [10_000_000n, 10_000_000n]);
  // the fee is not known until the program's fee is: nothing is put in its place
  assert.equal(ticket(alone, null).fee, null);
  // no leg, or a size that is not a whole number of units, has no figures and no chart
  assert.equal(ticket([], 15), null);
  assert.equal(ticket([legOf(call, "buy", 0)], 15), null);
  assert.equal(ticket([legOf(call, "buy", 1.5)], 15), null);
  assert.equal(payoffChart([legOf(call, "buy", 0)], 7, 320, 120), null);
  assert.equal(payoffChart([], 7, 320, 120), null);
  assert.deepEqual(payoff([], 7), []);
});

const parties = () => ({
  me: fromBase58(ENTRY.taker), relayer: fromBase58(ENTRY.relayer),
  program: fromBase58(ENTRY.program), maker: fromBase58(ENTRY.maker),
});
const singleLegs = () => [legOf(at1620().call, "buy", 100)];
const straddleLegs = () => [legOf(at1620().call, "buy", 10), legOf(at1620().put, "buy", 10)];
const contractsOf = (legs) => legs.map((leg) => fromBase58(leg.contract));

test("the entry into a call is the one asked for, and is read before it is signed", () => {
  const legs = singleLegs();
  const quote = ENTRY.single.quote;
  const messages = [fromBase64(quote.message)];
  const [checked] = checkLegs(messages, { ...parties(), contracts: contractsOf(legs) }, legs);
  assert.deepEqual([checked.quote.side, checked.quote.units, checked.quote.price], [HIGH, 100n, 85_747n]);
  assert.deepEqual([checked.pays, checked.wins], [8_574_700n, 100_000_000n]);
  const summary = quoteSummary([checked], [quote], legs, ENTRY.fee_bps, 7, UNIT);
  assert.deepEqual(summary.lines, [
    "Buy 100 units of the call, capped at 2,340.00, struck at 1,620.00 SOL an epoch, for 8.5747 test USDC and a fee of 0.15. "
    + "It pays nothing if the mean is at or below 1,620.00 SOL an epoch, the whole 1.00 a unit at or above 2,340.00 SOL an epoch, and in between in proportion. At most 100.00 test USDC."]);
  assert.equal(summary.most, "Most you can receive: 100.00 test USDC.");
  assert.equal(summary.worst, "Most you can lose: 8.5747 test USDC, plus the fee of 0.15.");
  // a slope's high side is its second side: asked for as a range's HIGH it is the third
  assert.throws(() => checkEntry(messages[0], { ...parties(), contract: contractsOf(legs)[0],
    asked: { side: "high", units: 100, price: quote.price } }), /another side/);
  assert.throws(() => checkEntry(messages[0], { ...parties(), contract: contractsOf(legs)[0],
    asked: { sideNumber: 2, units: 100, price: quote.price } }), /not a side of an option/);
});

test("an entry that is not what a leg asked for is not signed", () => {
  const messages = [fromBase64(ENTRY.single.quote.message)];
  const refused = (change, says) => {
    const legs = singleLegs();
    const with_ = { ...parties(), contracts: contractsOf(legs) };
    change(legs, with_);
    assert.throws(() => checkLegs(messages, with_, legs), says);
  };
  refused((legs) => { legs[0].side = LOW; }, /another side/);
  refused((legs) => { legs[0].units = 101; }, /fewer units/);
  refused((legs) => { legs[0].price = "0.085746"; }, /price is not the one shown/);
  refused((_, with_) => { with_.contracts = [fromBase58(ENTRY.options[1].contract)]; }, /another contract/);
  refused((_, with_) => { with_.me = fromBase58(ENTRY.maker); }, /someone other than you/);
  refused((_, with_) => { with_.maker = fromBase58(ENTRY.taker); }, /not this program's and this maker's/);
  refused((_, with_) => { with_.contracts = []; }, /not one entry for each leg/);
  // a message changed after the house signed it is not the quote the house signed
  const changed = fromBase64(ENTRY.single.quote.message);
  changed[changed.length - 1] ^= 1;
  const legs = singleLegs();
  assert.throws(() => checkLegs([changed], { ...parties(), contracts: contractsOf(legs) }, legs));
});

test("two legs are two entries, each read against its own leg", () => {
  const legs = straddleLegs();
  const quote = ENTRY.straddle.quote;
  assert.equal(quote.legs.length, 2);
  const messages = quote.legs.map((leg) => fromBase64(leg.message));
  const with_ = { ...parties(), contracts: contractsOf(legs) };
  const checked = checkLegs(messages, with_, legs);
  assert.deepEqual(checked.map((made) => [made.quote.side, made.quote.units, made.quote.price]),
    [[HIGH, 10n, 85_747n], [LOW, 10n, 450_278n]]);
  // each is a quote of its own, taken once
  assert.notEqual(checked[0].quote.id, checked[1].quote.id);
  const summary = quoteSummary(checked, quote.legs, legs, ENTRY.fee_bps, 7, UNIT);
  assert.equal(summary.lines.length, 2);
  assert.match(summary.lines[0], /^Buy 10 units of the call, capped at 2,340\.00, struck at 1,620\.00 SOL an epoch, for 0\.85747 test USDC and a fee of 0\.015\./);
  assert.match(summary.lines[1], /^Buy 10 units of the put, floored at 900\.00, struck at 1,620\.00 SOL an epoch, for 4\.50278 test USDC and a fee of 0\.015\./);
  // the totals are the service's own
  assert.deepEqual([millionths(summary.pays), millionths(summary.fee)], [millionths(quote.pays), millionths(quote.fee)]);
  assert.equal(summary.most, "Most you can receive: 10.00 test USDC.");
  assert.equal(summary.worst, "Most you can lose: 5.36025 test USDC, plus the fee of 0.03.");
  // the two messages the other way round are each for the other leg's contract and side
  assert.throws(() => checkLegs([messages[1], messages[0]], with_, legs), /^Error: leg 1: /);
  // one leg right and the other wrong is refused, and the leg is named
  const wrong = straddleLegs();
  wrong[1].units = 11;
  assert.throws(() => checkLegs(messages, with_, wrong), /leg 2: the quote is for fewer units/);
  assert.throws(() => checkLegs([messages[0]], with_, legs), /not one entry for each leg/);
});

test("the service's figures are held to the transaction and to the program's fee", () => {
  const legs = singleLegs();
  const quote = ENTRY.single.quote;
  const checked = checkLegs([fromBase64(quote.message)], { ...parties(), contracts: contractsOf(legs) }, legs);
  const said = (change) => {
    const answer = { ...quote };
    change(answer);
    return () => quoteSummary(checked, [answer], legs, ENTRY.fee_bps, 7, UNIT);
  };
  assert.throws(said((answer) => { answer.pays = "8.574701"; }), /not the ones in the transaction/);
  assert.throws(said((answer) => { answer.wins = "99.000000"; }), /not the ones in the transaction/);
  assert.throws(said((answer) => { answer.price = "0.085748"; }), /not the ones in the transaction/);
  assert.throws(said((answer) => { answer.fee = "0.857470"; }), /not the program's fee/);
  // a fee worked out as an over and under's would be right here, and wrong for a cheap option:
  // the program's own rule is what the page holds the service to
  assert.throws(() => quoteSummary(checked, [quote], legs, 16, 7, UNIT), /not the program's fee/);
  assert.throws(() => quoteSummary(checked, [], legs, ENTRY.fee_bps, 7, UNIT), /not one entry for each leg/);
  // a written option: what is locked, and that what comes back is what the buyer is not paid
  const written = [legOf(at1620().put, "write", 20)];
  const entry = slopeEntry(20, 669_722, 15);
  const answer = { price: "0.669722", pays: inFull(entry.taker), fee: inFull(entry.fee), wins: "20.000000" };
  const made = quoteSummary([{ pays: entry.taker, wins: 20_000_000n }], [answer], written, 15, 7, UNIT);
  assert.deepEqual(made.lines, [
    "Write 20 units of the put, floored at 900.00, struck at 1,620.00 SOL an epoch: you lock 13.39444 test USDC and pay a fee of 0.03. "
    + "You receive the whole 1.00 a unit if the mean is at or above 1,620.00 SOL an epoch, nothing at or below 900.00 SOL an epoch, and in between in proportion. At most 20.00 test USDC."]);
  // whoever writes has the other end of each sentence
  assert.equal(writerReceives("call", ["11340", "16380"], 7, UNIT),
    "You receive the whole 1.00 a unit if the mean is at or below 1,620.00 SOL an epoch, nothing at or above 2,340.00 SOL an epoch, and in between in proportion.");
  assert.equal(legPays(written[0], 7, UNIT), writerReceives("put", ["6300", "11340"], 7, UNIT));
  assert.equal(legPays(legs[0], 7, UNIT), paysWhen("call", ["11340", "16380"], 7, UNIT));
  assert.equal(made.worst, "Most you can lose: 13.39444 test USDC, plus the fee of 0.03.");
});

test("a card's measured figures are said from the file's own", () => {
  assert.equal(measuredLine(TIPS.measured),
    "Measured on 505 chains of epochs 908 to 1098: the house's price rule has an error of 0.0678, where a half every time has 0.1737. Lower is better. The window's sum landed among a chain's strikes in 84% of them.");
  assert.equal(expiryLine(TIPS.measured, 4),
    "For chains whose strikes are set 35 epochs before the last, as this one's are: an error of 0.1034 on 142 chains, and the sum among the strikes in 82% of them.");
  assert.match(expiryLine(RETURN.measured, 4), /the sum among the strikes in 39% of them\.$/);
  assert.equal(measuredLine(null), null);
  assert.equal(expiryLine(TIPS.measured, 2), null);
  assert.equal(expiryLine(null, 0), null);
});

test("a stake on an option says which option, whether it was bought or written, and what it is paid", () => {
  const stake = {
    contract: ENTRY.options[0].contract, kind: "slope", option: "call", strike: "11340.000000",
    levels: ["11340.000000", "16380.000000"], side: "high", side_number: 1, takes: "buy",
    units: 100, paid: "8.574700", state: "open", receives: null,
  };
  assert.equal(stakeLine(stake),
    "100 units of the call struck at a sum of 11,340.00, bought for 8.5747 test USDC. It is paid its part of each unit when the option settles.");
  assert.equal(stakeLine({ ...stake, state: "settled", receives: "26.154268" }),
    "100 units of the call struck at a sum of 11,340.00, bought for 8.5747 test USDC. It has settled, and is paid 26.154268 test USDC, by anyone's transaction.");
  assert.equal(stakeLine({ ...stake, option: "put", takes: "write", units: 1, paid: "0.669722", state: "pays back" }),
    "1 unit of the put struck at a sum of 11,340.00, written, with 0.669722 test USDC locked. The option did not settle. It is paid back.");
  // on the options page, where the option's window and index are known, its strike and its
  // cap or floor are means an epoch
  assert.equal(stakeWords(stake, 7, UNIT),
    "100 units of the call, capped at 2,340.00, struck at 1,620.00 SOL an epoch, bought for 8.5747 test USDC. It is paid its part of each unit when the option settles.");
  assert.equal(stakeWords({ ...stake, option: "put", levels: ["6300.000000", "11340.000000"], takes: "write", units: 20,
    paid: "13.394440", state: "settled", receives: "20.000000" }, 7, UNIT),
  "20 units of the put, floored at 900.00, struck at 1,620.00 SOL an epoch, written, with 13.39444 test USDC locked. It has settled, and is paid 20.00 test USDC, by anyone's transaction.");
  assert.match(stakeWords({ ...stake, state: "pays back" }, 7, UNIT), /The option did not settle\. It is paid back\.$/);
  assert.throws(() => stakeWords({ ...stake, strike: "11341" }, 7, UNIT), /not a mean/);
  // a stake on a contract by levels is said as it always was
  assert.equal(stakeLine({ kind: "over_under", side: "yes", units: 2, paid: "0.2", state: "won" }),
    "2 units of YES, for 0.2 test USDC. It won. It is paid 1.00 a unit, by anyone's transaction.");
});

test("the glossary explains each word and overclaims nothing", () => {
  assert.deepEqual(Object.keys(GLOSSARY).sort(), ["call", "cap", "legs", "mean", "proposed", "put", "unit", "write"]);
  for (const text of Object.values(GLOSSARY)) {
    assert.ok(text.length > 40 && text.length < 320);
    assert.doesNotMatch(text, /guarantee|risk-free|insur|trustless|anonymous/i);
    assert.doesNotMatch(text, /—|–/);
  }
});

// ─── the page as files ───────────────────────────────────────────────────────

const PAGE = read("zkpi/options/index.html");
const SCRIPT = read("zkpi/options/app.js");
const MODEL = read("zkpi/options/model.js");
const CSS = read("zkpi/options/options.css");
const ids = (html) => [...html.matchAll(/\sid="([^"]+)"/g)].map((found) => found[1]).sort();
const text = (html) => html.replace(/<script[\s\S]*?<\/script>|<!--[\s\S]*?-->|<[^>]+>/g, " ").replace(/\s+/g, " ");

test("every element the options page's script reaches for is on the page", () => {
  const asked = new Set([...SCRIPT.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(asked.size > 30);
  const held = new Set(ids(PAGE));
  for (const id of asked) assert.ok(held.has(id), `no element with the id ${id}`);
  assert.equal(held.size, ids(PAGE).length, "an id is on the page twice");
});

test("the options page says it is a test with worthless tokens, no offer and public positions", () => {
  const notice = /<div class="notice">([^<]+)<\/div>/.exec(PAGE)?.[1] ?? "";
  for (const said of [/A test on Solana devnet\./, /test tokens and are worth nothing/, /Nothing here is an offer/,
    /Positions opened are private by default through the Privacy Ring on devnet/]) {
    assert.match(notice, said);
  }
  // the board's own notice, word for word
  assert.equal(notice, /<div class="notice">([^<]+)<\/div>/.exec(read("zkpi/index.html"))[1]);
  assert.match(PAGE, /<meta name="robots" content="noindex, nofollow">/);
  assert.match(text(PAGE), /there is no money, and nothing here is an offer of any product/);
  assert.match(text(PAGE), /private by default through the Privacy Ring on devnet/);
  assert.match(PAGE, /TEST TOKENS/);
  // it says once what a taker should know, each plainly
  const know = text(/<div class="panel settling">[\s\S]*?<\/div>/.exec(PAGE)[0]);
  assert.match(know, /It cannot be sold back before\./);
  assert.match(know, /Two legs are two transactions, sent one after the other\. The first can be entered where the second is refused/);
  assert.match(know, /Someone who reads Solana while an epoch is in progress may know more than the price does\./);
  // what others see is said where a visitor confirms
  const sheet = text(/<dialog[\s\S]*?<\/dialog>/.exec(PAGE)[0]);
  assert.match(sheet, /What others see Everything\. Your address, each option, your side, your size and the price are public on devnet\. Nothing on this page is sealed\./);
  assert.match(sheet, /Decline/);
  assert.match(sheet, /Confirm and sign/);
});

test("the options page names no money, fund, yield or launch, and bans the spec's words", () => {
  for (const file of [PAGE, SCRIPT, MODEL]) {
    const words = text(file);
    for (const word of [/weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\byield/i, /\blaunch/i, /mainnet-beta/i,
      /formally verified/i, /\$\d/, /anonymous/i, /untraceable/i, /guaranteed/i, /trustless/i, /oracle-free/i, /ZKPI|zkKPI/]) {
      assert.doesNotMatch(words, word);
    }
    // no dash joins two parts of a sentence: the one dash on the page stands alone, where a
    // figure is not known yet
    assert.doesNotMatch(file, /—/);
    assert.doesNotMatch(file, /\w ?– ?\w/);
  }
  // the history's credit is the file's own, and is shown where the file gives it
  assert.match(SCRIPT, /History before the reader began is from Trillium/);
  assert.deepEqual(DATA.credits, [{ name: "Fueled By Trillium | Solana", licence: "CC BY 4.0" }]);
});

test("the options page is one of the site's pages: its links, scripts and styles are ones the site has", () => {
  const anchors = [...new Set([...PAGE.matchAll(/<a [^>]*href="([^"]+)"/g)].map((found) => found[1]))].sort();
  assert.deepEqual(anchors, ["#view", "../", "../#friday", "../#indices", "../#methodology", "../makers/", "../perps/",
    "../portfolio/", "../private/", "../protocols/", "../start/", "../strategies/", "./"]);
  // the board links to it, between Earnings Friday and the perps
  assert.match(read("zkpi/index.html"), /<a href="#friday">Earnings Friday<\/a>\s*<a href="options\/">Options<\/a>\s*<a href="perps\/">Perps<\/a>/);
  for (const anchor of ["indices", "friday", "methodology"]) assert.ok(ids(read("zkpi/index.html")).includes(anchor));
  // its own script and styles beside it, and the board's styles from the folder above
  const loaded = [...PAGE.matchAll(/(?:src|href)="([^"#]+\.(?:js|css))"/g)].map((found) => found[1]);
  assert.deepEqual(loaded, ["/assets/style.css", "../zkpi.css", "options.css", "app.js"]);
  for (const file of ["zkpi/options/app.js", "zkpi/options/model.js", "zkpi/options/options.css", "zkpi/zkpi.css"]) {
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
  // Its scripts import from the board's model and its own, and from nowhere else: only the
  // board's model says where the key's code is, so the page works wherever the site is put.
  for (const file of [SCRIPT, MODEL]) {
    const from = [...file.matchAll(/from "([^"]+)"/g)].map((found) => found[1]);
    for (const path of from) assert.ok(["../model.js", "./model.js"].includes(path), path);
  }
  assert.match(read("zkpi/model.js"), /export \{ base58, base64, fromBase58, fromBase64, openWallet \} from "\.\.\/perps\/wallet\.js";/);
  // the services and the data are asked for one folder up, where the board asks for them
  assert.match(SCRIPT, /new URL\(`\.\.\/\$\{path\}`, document\.baseURI\)/);
  assert.match(SCRIPT, /new URL\("\.\.\/data\/options\.json", document\.baseURI\)/);
  for (const path of ["api/options", "api/stakes", "api/quote", "api/enter", "perps/api/account"]) {
    assert.ok(SCRIPT.includes(`ask("${path}"`), path);
  }
  // the deploy puts the four files where the page asks for them
  const site = read("../deploy/zkpi/site.sh");
  assert.match(site, /for file in index\.html app\.js model\.js options\.css; do\s+install -m 0644 "\$src\/zkpi\/options\/\$file" "\$dest\/options\/\$file"/);
});

test("the options page follows the design system's rules", () => {
  // nothing is styled from a `style` attribute, which the site's policy refuses
  assert.doesNotMatch(PAGE, /\sstyle="/);
  assert.doesNotMatch(SCRIPT, /setAttribute\("style"|style:\s*`|\.style\./);
  // the lockup with the eclipse and the one hairline, once
  assert.equal(PAGE.match(/class="eclipse"/g).length, 1);
  assert.equal(PAGE.match(/class="iris"/g).length, 1);
  // no shadow lifts anything, nothing is a gradient, and every corner is the one radius
  assert.doesNotMatch(CSS, /gradient\(|box-shadow|text-shadow|backdrop-filter/);
  for (const radius of CSS.matchAll(/border-radius:\s*([^;]+);/g)) assert.equal(radius[1].trim(), "var(--radius)");
  // colours are the system's tokens: no colour is written out in this file
  assert.doesNotMatch(CSS, /#[0-9a-fA-F]{3,8}\b|rgba?\(/);
  // every class the script and the page give an element is one a stylesheet knows
  const known = `${CSS}\n${read("zkpi/zkpi.css")}\n${read("assets/style.css")}`;
  for (const name of ["choose", "tabs", "tab", "chain-layout", "chain-panel", "chain-table", "chain-scroll", "strike", "none",
    "price", "ticket", "legs", "leg", "leg-head", "leg-take", "leg-buy", "leg-write", "leg-what", "leg-units", "chart-wrap",
    "payoff", "pay", "pays", "turn", "is-proposed"]) {
    assert.match(known, new RegExp(`\\.${name}\\b`), name);
  }
});

test("the chart is drawn from the settlement rule and a proposed chain has no button", () => {
  // the chart's line, what is paid at most and what is locked all come from the model, which
  // makes each from the settlement rule's own split
  assert.match(SCRIPT, /payoffChart\(state\.legs, made\.epochs, 320, 120\)/);
  assert.match(SCRIPT, /const figures = ticket\(state\.legs, feeBps\);/);
  assert.match(MODEL, /const split = slopeSplit\(leg\.units, value, low, high\);/);
  assert.match(MODEL, /receives: legs\.reduce\(\(total, leg\) => total \+ legReceives\(leg, sum\), 0n\)/);
  // a price is a button only past the model's own gate, which a proposed card never passes
  const cell = SCRIPT.slice(SCRIPT.indexOf("function priceCell("), SCRIPT.indexOf("function drawChain("));
  assert.ok(cell.indexOf("if (!pickable(card, cell, take)) {") < cell.indexOf('el("button"'));
  assert.equal(cell.match(/el\("button"/g).length, 1);
  // and where the card is proposed no price is shown in the button's place either
  assert.match(cell, /const price = card\.status === "listed" \? cell\[take\] : null;/);
  // a proposed chain's table has no price column: its strikes and what each option is
  const draw = SCRIPT.slice(SCRIPT.indexOf("function drawChain("), SCRIPT.indexOf("// ─── the ticket"));
  assert.match(draw, /const priced = !proposed;/);
  const plain = draw.slice(draw.indexOf("if (!priced) {"), draw.indexOf("return el(\"tr\", {}, priceCell("));
  assert.doesNotMatch(plain, /priceCell|button/);
  assert.match(draw, /This card is ", term\("proposed", "proposed"\)/);
  assert.match(MODEL, /if \(entry\.status === "proposed"\) return "proposed, not listed";/);
  // each leg is read before the key signs, and the summary is made from what was read
  const request = SCRIPT.slice(SCRIPT.indexOf("async function request("), SCRIPT.indexOf("async function confirm("));
  assert.ok(request.indexOf("checkLegs(messages") < request.indexOf("quoteSummary(checked"));
  assert.ok(request.indexOf("quoteSummary(checked") < request.indexOf('$("review").showModal()'));
  const confirm = SCRIPT.slice(SCRIPT.indexOf("async function confirm("), SCRIPT.indexOf("function decline("));
  assert.match(confirm, /for \(const bytes of pending\.messages\) signatures\.push\(base64\(await state\.wallet\.sign\(bytes\)\)\);/);
  // the bytes signed are the bytes that were checked
  assert.match(request, /state\.quote\.pending = \{ id: answer\.id, messages, legs \};/);
});
