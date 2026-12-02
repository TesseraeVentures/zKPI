// node --test site/test
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import {
  awayText, axisTicks, buttonState, catalogueOf, closingOrder, coordinates, describe, digitsFor,
  findMarkets, firstMarket, fundingAtRoll, groupMarkets, instrumentName, kindsOf, ladderSizes,
  crossedNote, limitFor, linked, liquidationWatch, lots, lotsForAmount, lotsFromText, lotValue, makerName, marketFacts, money,
  moneyFromText, moveMoney, nameOf, orderSentence, outlook, placesOf, price, pricedIndex, quoters, room,
  shortAddress, shrunk, shrunkSentence, sideText, signedMoney, skewAtRoll, skewOf, summaryRows, tenorWords, unitLabel,
  unusual, watched, watchSentence, WATCH_CLOSE, WATCH_NEAR,
} from "../perps/model.js";

test("prices, money and sizes print from the program's whole numbers", () => {
  assert.equal(price(20_130_860, 3), "20.131");
  assert.equal(price(-2_500_000, 2), "−2.50");
  assert.equal(price(-400, 2), "0.00", "nothing has no sign");
  assert.equal(price(null), "–");
  assert.equal(price(undefined), "–");
  assert.equal(money(240_400_000), "240.40");
  assert.equal(money(1_000_000_000, 0), "1,000");
  assert.equal(signedMoney(1_250_000), "+1.25");
  assert.equal(signedMoney(-1_250_000), "−1.25");
  assert.equal(signedMoney(10), "0.00");
  assert.equal(signedMoney(null), "–");
  assert.equal(lots(2000), "2");
  assert.equal(lots(1500), "1.5");
  assert.equal(lots(1), "0.001");
  assert.equal(lots(10_000_000), "10,000");
  assert.equal(sideText(2000), "Long 2");
  assert.equal(sideText(-250), "Short 0.25");
  assert.equal(unitLabel("deg C"), "°C");
  assert.equal(unitLabel("furlongs"), "furlongs");
  assert.equal(unitLabel(null), "");
  assert.equal(shortAddress("US517G5965aydkZ46HS38QLi7UQiSojurfbQfKCELFx"), "US51…ELFx");
  assert.equal(shortAddress("short"), "short");
});

test("what a visitor types is a size or an amount, or it is nothing", () => {
  const most = 100_000;
  assert.equal(lotsFromText("1", most), 1000);
  assert.equal(lotsFromText(" 0.25 ", most), 250);
  assert.equal(lotsFromText("0.001", most), 1);
  assert.equal(lotsFromText("100", most), 100_000);
  for (const text of ["", "0", "0.0001", "100.001", "-1", "1e3", "1,5", "abc", "1.", ".5"]) {
    assert.equal(lotsFromText(text, most), null, text);
  }
  assert.equal(moneyFromText("10"), 10_000_000);
  assert.equal(moneyFromText("0.000001"), 1);
  for (const text of ["", "0", "-5", "1.0000001", "ten"]) assert.equal(moneyFromText(text), null, text);
});

test("markets are listed by name, their tenors shortest first", () => {
  const rows = [
    { market: "phoenix_tavg", tenor: "1M", days: 30 }, { market: "dallas_tavg", tenor: "1W", days: 7 },
    { market: "phoenix_tavg", tenor: "1D", days: 1 }, { market: "dallas_tavg", tenor: "1D", days: 1 },
  ];
  const groups = groupMarkets(rows);
  assert.deepEqual(groups.map((group) => group.market), ["dallas_tavg", "phoenix_tavg"]);
  assert.deepEqual(groups[1].tenors.map((row) => row.tenor), ["1D", "1M"]);
  assert.deepEqual(groupMarkets([]), []);
});

test("a market's digits show the gap between its two prices", () => {
  const row = (buy, sell) => ({ buy, sell });
  assert.equal(digitsFor([row(20_125_000, 19_875_000)]), 2);   // a gap of a quarter
  assert.equal(digitsFor([row(371_500_000, 371_000_000), row(400_000_000, 360_000_000)]), 2);
  assert.equal(digitsFor([row(1_000_000_000, 900_000_000)]), 0);
  assert.equal(digitsFor([row(20_000_400, 20_000_000)]), 4);
  assert.equal(digitsFor([row(null, 20_000_000), row(5, 5)]), 3, "nothing to go on");
  assert.equal(digitsFor([]), 3);
});

test("a limit gives the price half the market's gap to move, and no more", () => {
  const row = { buy: 20_125_000, sell: 19_875_000 };
  assert.equal(limitFor("buy", 20_130_000, row), 20_255_000);
  assert.equal(limitFor("sell", 19_870_000, row), 19_745_000);
  // below zero the worse price for a seller is still the lower one
  assert.equal(limitFor("sell", -2_000_000, { buy: -1_900_000, sell: -2_100_000 }), -2_100_000);
  // with no gap to go on it gives the least there is
  assert.equal(limitFor("buy", 5, { buy: null, sell: null }), 6);
  assert.equal(limitFor("sell", 5, undefined), 4);
});

test("a position is closed by all of it, the other way", () => {
  assert.deepEqual(closingOrder({ lots: 2000 }), { side: "sell", lots: 2000 });
  assert.deepEqual(closingOrder({ lots: -250 }), { side: "buy", lots: 250 });
});

test("how much room a position has left before it may be liquidated", () => {
  const long = { lots: 1000, entry: 20_000_000, liquidation: 14_000_000 };
  assert.equal(room({ ...long, mark: 20_000_000 }), 1);
  assert.equal(room({ ...long, mark: 17_000_000 }), 0.5);
  assert.equal(room({ ...long, mark: 13_000_000 }), 0);
  assert.equal(room({ ...long, mark: 25_000_000 }), 1);
  const short = { lots: -1000, entry: 20_000_000, liquidation: 26_000_000 };
  assert.equal(room({ ...short, mark: 23_000_000 }), 0.5);
  assert.equal(room({ ...short, mark: 27_000_000 }), 0);
  assert.equal(room({ ...long, liquidation: null, mark: 1 }), null);
  assert.equal(room({ ...long, mark: null }), null);
});

// One market as the relayer sends it: prices in millionths, money in millionths of a test USDC.
const DALLAS = {
  market: "dallas_tavg", tenor: "1W", days: 7, unit: "deg C", paused: false, sequence: 21,
  sell: 10_220_882, buy: 10_479_772, mark: 10_350_327, point_value: 25_766_555,
  initial_per_lot: 120_000_000, maintenance_per_lot: 60_000_000, fee_per_lot: 200_000,
  roll_per_day: 1_449_133,
};

test("a market's name is its place and what is measured there, and an instrument adds the period", () => {
  assert.deepEqual(
    [nameOf("dallas_tavg").place, nameOf("dallas_tavg").measure, nameOf("dallas_tavg").kind],
    ["Dallas", "Temperature", "tavg"],
  );
  assert.equal(nameOf("new_york_hdd").place, "New York");
  assert.equal(nameOf("new_york_hdd").measure, "Heating degree days");
  assert.equal(nameOf("france_hauts_de_france_wind3").place, "France Hauts de France");
  assert.equal(nameOf("uk_north_sea_wind3").place, "UK North Sea");
  assert.equal(nameOf("ercot_west_wind3").place, "ERCOT West");
  assert.match(nameOf("london_cdd").about, /65 °F \(18\.33 °C\)/);
  // a kind this screen does not know keeps the price file's own word, and says nothing of it
  assert.deepEqual(nameOf("dallas_tmax"), { place: "Dallas", measure: "Tmax", kind: "tmax", about: "" });
  assert.deepEqual(nameOf("dallas"), { place: "Dallas", measure: "", kind: "", about: "" });
  assert.deepEqual(["1D", "3D", "1W", "2W", "1M", "6M", "1Y", "5Y"].map(tenorWords),
    ["1 day", "3 days", "1 week", "2 weeks", "1 month", "6 months", "1 year", "5 years"]);
  assert.equal(tenorWords("spot"), "spot");
  // an index of a chain's own figures is averaged over epochs
  assert.deepEqual(["1E", "7E"].map(tenorWords), ["1 epoch", "7 epochs"]);
  assert.equal(instrumentName("new_york_hdd", "1W"), "New York · Heating degree days · 1 week");
});

test("the picker finds a market by its place or its measure, and lists by place", () => {
  const groups = groupMarkets([
    "dallas_tavg", "dallas_hdd", "new_york_tavg", "new_york_cdd", "ercot_west_wind3", "pecos_solar",
  ].map((market) => ({ market, tenor: "1W", days: 7 })));
  const names = (found) => found.map((group) => group.market);
  assert.deepEqual(names(findMarkets(groups)),
    ["dallas_tavg", "dallas_hdd", "ercot_west_wind3", "new_york_tavg", "new_york_cdd", "pecos_solar"]);
  assert.deepEqual(names(findMarkets(groups, "york")), ["new_york_tavg", "new_york_cdd"]);
  assert.deepEqual(names(findMarkets(groups, "  YORK cool ")), ["new_york_cdd"]);
  assert.deepEqual(names(findMarkets(groups, "temp")), ["dallas_tavg", "new_york_tavg"]);
  assert.deepEqual(names(findMarkets(groups, "", "tavg")), ["dallas_tavg", "new_york_tavg"]);
  assert.deepEqual(names(findMarkets(groups, "dallas", "wind3")), []);
  assert.deepEqual(names(findMarkets(groups, "wind3")), ["ercot_west_wind3"], "the price file's own word is found too");
  assert.deepEqual(kindsOf(groups).map((kind) => kind.kind), ["tavg", "hdd", "cdd", "wind3", "solar"]);
  assert.deepEqual(kindsOf(groupMarkets([{ market: "dallas_tmax", days: 1 }])), [{ kind: "tmax", measure: "Tmax" }]);
});

test("a lot is money for each unit the price moves, and the ladder shows the sizes the venue takes", () => {
  assert.equal(lotValue(DALLAS), 25_766_555);
  assert.equal(lotValue({ point_value: 0 }), null);
  assert.equal(lotValue(null), null);
  // two lots, a move of half a degree, at 25.766555 test USDC a degree a lot
  assert.equal(moveMoney(2_000, 500_000, 25_766_555), 25_766_555);
  assert.equal(moveMoney(500, -1_000_000, 25_766_555), -12_883_278);
  assert.equal(moveMoney(1_000, null, 25_766_555), null);
  assert.deepEqual(ladderSizes(100_000), [1_000, 5_000, 10_000, 25_000]);
  assert.deepEqual(ladderSizes(8_000), [1_000, 5_000]);
  assert.deepEqual(ladderSizes(0), []);
  // the program charges a day's roll to the long and pays it to the short
  assert.equal(fundingAtRoll(2_000, DALLAS), 74_678_330);
  assert.equal(fundingAtRoll(-2_000, DALLAS), -74_678_330);
  assert.equal(fundingAtRoll(1_000, { ...DALLAS, roll_per_day: 0 }), 0);
  assert.equal(fundingAtRoll(1_000, { ...DALLAS, point_value: null }), null);
  // and adds the skew at the open interest now: longs lean, so a buyer pays it on top of the
  // roll and a seller receives it. One lot, 0.019407 of a degree: 0.50 test USDC.
  const leaning = { ...DALLAS, net_open: 20_000, skew_per_day: 19_407 };
  assert.equal(skewOf(leaning), 19_407);
  assert.equal(skewOf(DALLAS), 0);
  assert.equal(skewAtRoll(1_000, leaning), 500_052);
  assert.equal(skewAtRoll(-1_000, leaning), -500_052);
  assert.equal(skewAtRoll(1_000, DALLAS), null);
  assert.equal(fundingAtRoll(1_000, leaning), moveMoney(1_000, 1_449_133 + 19_407, 25_766_555));
  // a roll the other way and a book leaning long: the skew takes from what a buyer receives
  const falling = { ...leaning, roll_per_day: -1_449_133 };
  assert.equal(fundingAtRoll(1_000, falling), moveMoney(1_000, -1_449_133 + 19_407, 25_766_555));
});

test("the ticket and the review say the same things about an order, in money", () => {
  const opening = {
    filled: 2_000, refused: 0, price: 10_500_000, fee: 400_000, pays: 240_400_000, receives: 0,
    after: { lots: 2_000, entry: 10_500_000, margin: 240_000_000, liquidation: 8_171_000 },
  };
  const rows = summaryRows(opening, DALLAS, "buy");
  assert.deepEqual(rows.map((row) => [row.label, row.text]), [
    ["Price", "10.50 °C"],
    ["The size moves the price by", "0.02 °C, 1.04 test USDC"],
    ["Above the mark by", "0.15 °C, 7.71 test USDC"],
    ["You pay now", "240.40 test USDC"],
    ["Of which fee", "0.40 test USDC"],
    ["Position after", "Long 2"],
    ["Margin held after", "240.00 test USDC"],
    ["Liquidation starts at", "8.17 °C"],
    ["That is", "2.18 °C below the mark"],
    ["Funding at the next roll", "you pay 74.68 test USDC"],
  ]);
  assert.equal(rows.find((row) => row.label === "Liquidation starts at").tone, "warn");
  // the few a newcomer needs first: the price, what is paid, and where liquidation starts
  // and how far that is
  assert.deepEqual(rows.filter((row) => row.key).map((row) => row.label),
    ["Price", "You pay now", "Liquidation starts at", "That is"]);
  // with the market's typical daily move, the room is also said in those
  const moved = summaryRows(opening, DALLAS, "buy", null, null, 0.3);
  assert.deepEqual(
    moved.slice(moved.findIndex((row) => row.label === "That is") + 1).map((row) => [row.label, row.text, row.key])[0],
    ["In typical daily moves of this price", "7.3", false],
  );

  // one lot at the house's own price: nothing is worse than one lot's price
  const one = { ...opening, filled: 1_000, price: DALLAS.buy, after: { ...opening.after, lots: 1_000 } };
  assert.ok(!summaryRows(one, DALLAS, "buy").some((row) => row.label.startsWith("The size moves")));
  // a difference too small for the market's digits is shown with as many as it needs
  const near = { ...opening, price: DALLAS.buy + 4_500 };
  assert.equal(
    summaryRows(near, DALLAS, "buy").find((row) => row.label.startsWith("The size moves")).text,
    "0.005 °C, 0.23 test USDC",
  );

  // a sale that closes a long, of which the house takes only part
  const closing = { filled: 1_500, refused: 500, price: 10_200_000, fee: 300_000, pays: 0, receives: 178_000_000, after: null };
  assert.deepEqual(summaryRows(closing, DALLAS, "sell", { lots: 2_000 }).map((row) => [row.label, row.text, row.tone]), [
    ["Price", "10.20 °C", ""],
    ["The size moves the price by", "0.02 °C, 0.81 test USDC", ""],
    ["Below the mark by", "0.15 °C, 5.81 test USDC", ""],
    ["The house fills", "1.5 of 2 lots", "warn"],
    ["You receive now", "178.00 test USDC", ""],
    ["Of which fee", "0.30 test USDC", "muted"],
    ["Position after", "closed", ""],
  ]);
  assert.equal(summaryRows(closing, DALLAS, "sell").at(-1).text, "none");
  const short = { ...opening, after: { lots: -2_000, entry: 10_200_000, margin: 240_000_000, liquidation: null } };
  const shortRows = summaryRows(short, DALLAS, "sell");
  assert.equal(shortRows.find((row) => row.label === "Liquidation starts at").text, "no price");
  assert.ok(!shortRows.some((row) => row.label === "That is"), "no price, no distance to it");
  const above = summaryRows({ ...short, after: { ...short.after, liquidation: 12_500_000 } }, DALLAS, "sell");
  assert.equal(above.find((row) => row.label === "That is").text, "2.15 °C above the mark");
  assert.equal(shortRows.at(-1).text, "you receive 74.68 test USDC");
  // the page gives the digits its market's prices show
  assert.equal(summaryRows(opening, DALLAS, "buy", null, 3)[0].text, "10.500 °C");
  assert.deepEqual(summaryRows(null, DALLAS, "buy"), []);
  assert.deepEqual(summaryRows(opening, null, "buy"), []);
});

test("an order that is out of the ordinary is always reviewed, and the review says why", () => {
  const plain = { filled: 1_000, refused: 0, price: DALLAS.buy, pays: 120_200_000 };
  assert.deepEqual(unusual(plain, DALLAS, "buy", 1_000_000_000), []);
  assert.match(unusual({ ...plain, filled: 600, refused: 400 }, DALLAS, "buy", 1_000_000_000)[0], /only 0\.6 of the 1 lots/);
  // the gap between the two prices is 0.258890: half of it is 0.129445
  assert.deepEqual(unusual({ ...plain, price: DALLAS.buy + 129_445 }, DALLAS, "buy", 1_000_000_000), []);
  assert.equal(unusual({ ...plain, price: DALLAS.buy + 129_446 }, DALLAS, "buy", 1_000_000_000).length, 1);
  assert.equal(unusual({ ...plain, price: DALLAS.sell - 129_446 }, DALLAS, "sell", 1_000_000_000).length, 1);
  assert.match(unusual(plain, DALLAS, "buy", 240_000_000)[0], /more than half of the test USDC/);
  assert.deepEqual(unusual(plain, DALLAS, "buy", 240_400_000), []);
  assert.deepEqual(unusual(plain, DALLAS, "buy", undefined), [], "an unknown balance warns of nothing");
  assert.deepEqual(unusual(null, DALLAS, "buy", 1), []);
});

test("the button says why an order cannot be sent, and what it does when it can", () => {
  const quote = { filled: 2_000, refused: 0, price: 10_500_000, pays: 240_400_000 };
  const ready = {
    running: true, wallet: {}, row: DALLAS, sizeText: "2", size: 2_000, quote, quoteError: "",
    balance: 1_000_000_000, busy: false, side: "buy", skipReview: false, forced: false,
  };
  const label = (change) => buttonState({ ...ready, ...change });
  assert.deepEqual(label({}), { label: "Review buy", enabled: true, review: true });
  assert.deepEqual(label({ side: "sell" }), { label: "Review sell", enabled: true, review: true });
  assert.deepEqual(label({ skipReview: true }), { label: "Buy 2 lots", enabled: true, review: false });
  assert.deepEqual(label({ skipReview: true, quote: { ...quote, filled: 1_000 } }).label, "Buy 1 lot");
  assert.deepEqual(label({ skipReview: true, forced: true }), { label: "Review buy", enabled: true, review: true });
  const stopped = [
    [{ busy: true }, "Sending…"],
    [{ running: false }, "The test is not running"],
    [{ wallet: null }, "This browser cannot keep a key"],
    [{ row: null }, "Choose a market"],
    [{ row: { ...DALLAS, paused: true } }, "This market is paused"],
    [{ row: { ...DALLAS, buy: null } }, "The house is not quoting this now"],
    [{ sizeText: "  ", size: null }, "Type a size"],
    [{ sizeText: "two", size: null }, "That is not a size"],
    [{ quote: null, quoteError: "Nothing can fill now." }, "Nothing can fill now."],
    [{ quote: null, quoteError: "x".repeat(60) }, "The house cannot fill this now"],
    [{ quote: null }, "Pricing…"],
    [{ quote: { ...quote, filled: 0 } }, "The house cannot fill this now"],
    [{ balance: 240_399_999 }, "Not enough test USDC"],
  ];
  for (const [change, text] of stopped) {
    assert.deepEqual(label(change), { label: text, enabled: false, review: false }, text);
  }
  // a sale is not stopped by the buy price being missing
  assert.equal(label({ side: "sell", row: { ...DALLAS, buy: null } }).enabled, true);
  assert.equal(
    orderSentence("buy", quote, "dallas_tavg", "1W", "deg C"),
    "Buy 2 lots of Dallas · Temperature · 1 week at about 10.500 °C.",
  );
  assert.equal(
    orderSentence("sell", { ...quote, filled: 1_000 }, "ercot_west_wind3", "1D", "(m/s)^3"),
    "Sell 1 lot of ERCOT West · Wind³ · 1 day at about 10.500 (m/s)³.",
  );
  assert.match(orderSentence("buy", quote, "dallas_tavg", "1W", "deg C", 2), /at about 10\.50 °C\.$/);
});


test("a place is named as the site names it, and lists the measures traded there", () => {
  const catalogue = catalogueOf({ markets: [
    { id: "dallas_tavg", place: "Dallas Fort Worth", region: "Texas, US" },
    { id: "dallas_hdd", place: "Dallas Fort Worth", region: "Texas, US" },
    { id: "ercot_west_wind3", place: "ERCOT West", region: "Texas, US" },
    { id: 7, place: "nowhere" }, { place: "no id" },
  ] });
  assert.equal(catalogue.size, 3);
  assert.equal(catalogueOf(null).size, 0);
  assert.equal(catalogueOf({ markets: "no" }).size, 0);
  assert.deepEqual(
    [describe("dallas_tavg", catalogue).place, describe("dallas_tavg", catalogue).region, describe("dallas_tavg", catalogue).measure],
    ["Dallas Fort Worth", "Texas, US", "Temperature"],
  );
  // a market the site does not list keeps the name made from its key
  assert.deepEqual([describe("new_york_cdd", catalogue).place, describe("new_york_cdd", catalogue).region], ["New York", ""]);

  const groups = groupMarkets([
    "dallas_hdd", "dallas_tavg", "new_york_cdd", "new_york_tavg", "ercot_west_wind3",
  ].map((market) => ({ market, tenor: "1W", days: 7 })));
  const shape = (places) => places.map((place) => [place.place, place.markets.map((market) => market.market)]);
  assert.deepEqual(shape(placesOf(groups, catalogue)), [
    ["Dallas Fort Worth", ["dallas_tavg", "dallas_hdd"]],
    ["ERCOT West", ["ercot_west_wind3"]],
    ["New York", ["new_york_tavg", "new_york_cdd"]],
  ]);
  assert.deepEqual(shape(placesOf(groups, catalogue, "texas")), [
    ["Dallas Fort Worth", ["dallas_tavg", "dallas_hdd"]], ["ERCOT West", ["ercot_west_wind3"]],
  ]);
  assert.deepEqual(shape(placesOf(groups, catalogue, "fort heating")), [["Dallas Fort Worth", ["dallas_hdd"]]]);
  assert.deepEqual(shape(placesOf(groups, catalogue, "", "tavg")), [
    ["Dallas Fort Worth", ["dallas_tavg"]], ["New York", ["new_york_tavg"]],
  ]);
  assert.deepEqual(shape(placesOf(groups, catalogue, "nowhere")), []);
});

test("the screen opens on the market this browser was on last, or one most people know", () => {
  const groups = groupMarkets([
    ["abilene_solar", "1D", 1], ["abilene_solar", "1W", 7], ["london_tavg", "1D", 1], ["london_tavg", "1W", 7],
    ["london_tavg", "1M", 30], ["pecos_wind3", "1D", 1],
  ].map(([market, tenor, days]) => ({ market, tenor, days })));
  assert.deepEqual(firstMarket(groups), { market: "london_tavg", tenor: "1W" });
  assert.deepEqual(firstMarket(groups, "abilene_solar|1D"), { market: "abilene_solar", tenor: "1D" });
  assert.deepEqual(firstMarket(groups, "abilene_solar|5Y"), { market: "abilene_solar", tenor: "1W" }, "a period it no longer has");
  assert.deepEqual(firstMarket(groups, "tokyo_cdd|1W"), { market: "london_tavg", tenor: "1W" }, "a market it no longer has");
  const few = groupMarkets([{ market: "pecos_wind3", tenor: "1D", days: 1 }, { market: "abilene_solar", tenor: "3D", days: 3 }]);
  assert.deepEqual(firstMarket(few), { market: "abilene_solar", tenor: "3D" });
  assert.equal(firstMarket([]), null);
});

test("a sum of test USDC opens as many lots as it covers at the market's margin and fee", () => {
  // 120.00 of margin and 0.20 of fee a lot
  assert.equal(lotsForAmount(240_400_000, DALLAS, 100_000), 2_000);
  assert.equal(lotsForAmount(250_000_000, DALLAS, 100_000), 2_079);
  assert.equal(lotsForAmount(120_199_999, DALLAS, 100_000), 999);
  assert.equal(lotsForAmount(1_000_000_000_000, DALLAS, 100_000), 100_000, "no more than the venue takes");
  assert.equal(lotsForAmount(100_000, DALLAS, 100_000), null, "too little for a thousandth of a lot");
  assert.equal(lotsForAmount(0, DALLAS, 100_000), null);
  assert.equal(lotsForAmount(240_400_000, { ...DALLAS, initial_per_lot: 0, fee_per_lot: 0 }, 100_000), null);
  assert.equal(lotsForAmount(240_400_000, null, 100_000), null);
});

test("a market's outlook joins the chain's prices to the model's range and the normal", () => {
  const rows = [
    { ...DALLAS, tenor: "1M", days: 30, sell: 10_500_000, buy: 10_700_000, mark: 10_600_000 },
    DALLAS,
  ];
  const priced = pricedIndex({ rows: [
    { target: "dallas_tavg", anchor: "1W", normal: 12.4,
      quantiles: { "0.05": 8.7, "0.25": 9.7, "0.5": 10.35, "0.75": 11.0, "0.95": 12.0 } },
    { target: "dallas_tavg" }, null,
  ] });
  assert.equal(priced.size, 1);
  assert.equal(pricedIndex(null).size, 0);
  const view = outlook(rows, priced);
  assert.deepEqual(view.points.map((point) => point.tenor), ["1W", "1M"], "shortest first");
  assert.deepEqual(view.points[0], {
    tenor: "1W", sell: 10.220882, buy: 10.479772, mark: 10.350327,
    low: 8.7, lower: 9.7, middle: 10.35, upper: 11.0, high: 12.0, normal: 12.4,
  });
  assert.deepEqual([view.points[1].low, view.points[1].normal, view.points[1].buy], [null, null, 10.7]);
  assert.equal(view.ranged, true);
  assert.equal(view.normal, true);
  assert.ok(view.low < 8.7 && view.high > 12.4, "room above and below what is drawn");
  // with no price file the chain's prices are still drawn, and nothing is said of a range
  const bare = outlook(rows);
  assert.equal(bare.ranged, false);
  assert.equal(bare.normal, false);
  assert.ok(bare.low < 10.220882 && bare.high > 10.7);
  assert.equal(outlook([{ market: "x", tenor: "1D", days: 1 }]), null);
  assert.equal(outlook([]), null);
});

test("an axis has a few round values", () => {
  assert.deepEqual(axisTicks(8.4, 12.6), [9, 10, 11, 12]);
  assert.deepEqual(axisTicks(0.03, 0.26), [0.05, 0.1, 0.15, 0.2, 0.25]);
  assert.deepEqual(axisTicks(150, 380), [150, 200, 250, 300, 350]);
  assert.deepEqual(axisTicks(-3.2, 3.1, 3), [-2, 0, 2]);
  assert.deepEqual(axisTicks(10, 10.4), [10, 10.1, 10.2, 10.3, 10.4]);
  assert.deepEqual(axisTicks(5, 5), []);
  assert.deepEqual(axisTicks(null, 5), []);
});


test("a market's facts say what is measured, where, over which days and what sets the price", () => {
  const catalogue = catalogueOf({ markets: [
    {
      id: "new_york_tavg", place: "New York", region: "New Jersey, US", latitude: 40.79, longitude: -74.06,
      measure: "Daily mean temperature: (daily high + daily low) / 2", station: null,
    },
    { id: "dallas_tmax_station", place: "Dallas Fort Worth", region: "Texas, US", latitude: 32.9, longitude: -97.04, measure: "Daily high temperature at station USW00003927 (NOAA GHCN-Daily)", station: "USW00003927" },
  ] });
  assert.deepEqual(catalogue.get("new_york_tavg"), {
    place: "New York", region: "New Jersey, US", measure: "Daily mean temperature: (daily high + daily low) / 2",
    latitude: 40.79, longitude: -74.06, station: "",
  });
  assert.equal(coordinates(40.79, -74.06), "40.79° N, 74.06° W");
  assert.equal(coordinates(-33.9, 151.2), "33.90° S, 151.20° E");
  assert.equal(coordinates(null, 3), "");

  const model = {
    window_days: 7, issue: "2026-11-25", settles_on: "fast", priced_by: "network and forecasts",
    models: ["ecmwf_aifs025_single", "ecmwf_ifs025", "gem_seamless", "gfs_seamless"],
  };
  assert.deepEqual(marketFacts("new_york_tavg", "1W", catalogue, model), [
    { label: "What is measured", text: "Daily mean temperature: (daily high + daily low) / 2. The index is its average over the period." },
    { label: "Where", text: "The one grid cell nearest 40.79° N, 74.06° W. It is a point in New York, not the whole of it." },
    { label: "Over which days", text: "The 7 days after 2026-11-25, the date of the model. The period rolls forward a day at a time. A day runs by the place's local standard time, with no daylight saving." },
    { label: "The index is taken from", text: "The opening hours of each run of ECMWF's 9 km forecast model, joined into one hourly record. It is out within hours." },
    { label: "What sets the price", text: "The house's model, from network and forecasts, with the newest runs of ECMWF AIFS, ECMWF IFS, ECCC GEM and NOAA GFS. No observation settles a position: it is valued at the house's mark." },
    { label: "A weather app", text: "Its figure for the place is a guide. It is not this index." },
  ]);
  // a long period is taken from the slow record, and one day reads as one day
  const long = marketFacts("new_york_tavg", "6M", catalogue, { ...model, window_days: 182, settles_on: "era5", priced_by: "forecasts and trailing model" });
  assert.match(long.find((row) => row.label === "The index is taken from").text, /^ERA5, .* five days after/);
  assert.match(long.find((row) => row.label === "What sets the price").text, /from forecasts and trailing model, with the newest runs/);
  assert.match(marketFacts("new_york_tavg", "1D", catalogue, { ...model, window_days: 1 })[2].text, /^The day after 2026-11-25/);
  // a record or a forecast this screen does not know is named as the price file names it
  const odd = marketFacts("new_york_tavg", "1W", catalogue, { ...model, settles_on: "buoy", models: ["new_model"], priced_by: "forecasts" });
  assert.equal(odd.find((row) => row.label === "The index is taken from").text, 'The record the price file calls "buoy".');
  assert.match(odd.find((row) => row.label === "What sets the price").text, /newest runs of new_model\./);
  // a station is a station, not a grid cell
  assert.equal(marketFacts("dallas_tmax_station", "1W", catalogue, null)[1].text, "The weather station USW00003927, at 32.90° N, 97.04° W.");
  // with neither the site's list nor the price file, only what the screen itself knows is said
  assert.deepEqual(marketFacts("dallas_tavg", "1W").map((row) => row.label), ["What is measured", "A weather app"]);
  assert.deepEqual(marketFacts("somewhere", "1W"), []);
});

test("a market the site's list describes in its own rows is shown with those and no others", () => {
  const catalogue = catalogueOf({ markets: [
    { id: "SOL-REV-PERP", place: "Solana fee burn", region: "Solana mainnet", measure_name: "Index", facts: [
      { label: "What is measured", text: "The SOL that Solana destroys in an epoch." },
      { label: "What sets the price", text: "The house's fair value is the index." },
      { label: "", text: "no label" }, { label: "no text" }, "not a row", null,
    ] },
    { id: "dallas_tavg", place: "Dallas Fort Worth", region: "Texas, US", facts: "none" },
  ] });
  assert.deepEqual(describe("SOL-REV-PERP", catalogue),
    { place: "Solana fee burn", measure: "Index", kind: "", about: "", market: "SOL-REV-PERP", region: "Solana mainnet" });
  // a key that ends in a kind the screen knows keeps that kind's name, whatever the list says
  assert.equal(describe("dallas_tavg", catalogueOf({ markets: [{ id: "dallas_tavg", place: "Dallas", measure_name: "Index" }] })).measure, "Temperature");
  assert.equal(placesOf(groupMarkets([{ market: "SOL-REV-PERP", tenor: "7E", days: 7 }]), catalogue)[0].markets[0].measure, "Index");
  // the price file's row is not read for such a market: nothing of days, a model or the weather
  const model = { window_days: 7, issue: "1973-01-03", settles_on: "index", priced_by: "index" };
  assert.deepEqual(marketFacts("SOL-REV-PERP", "7E", catalogue, model), [
    { label: "What is measured", text: "The SOL that Solana destroys in an epoch." },
    { label: "What sets the price", text: "The house's fair value is the index." },
  ]);
  // a place's weather is described as it was
  assert.equal(catalogue.get("dallas_tavg").facts, undefined);
  assert.deepEqual(marketFacts("dallas_tavg", "1W", catalogue).map((row) => row.label), ["What is measured", "A weather app"]);
  assert.equal(instrumentName("SOL-REV-PERP", "7E"), "SOL-REV-PERP · 7 epochs");
});

test("a position is watched by how much of its starting room is left", () => {
  // one lot: 120 to open, 60 to stay open, so the room it starts with is 60
  const held = {
    market: "dallas_tavg", tenor: "1W", lots: 1_000, entry: 10_500_000, mark: 10_500_000,
    equity: 120_000_000, initial: 120_000_000, maintenance: 60_000_000, liquidation: 8_171_000, liquidatable: false,
  };
  assert.deepEqual(liquidationWatch(held, 0.3), {
    level: "fine", share: 1, distance: 2_329_000, left: 60_000_000, moves: 2_329_000 / 300_000, falls: true,
  });
  assert.equal(liquidationWatch({ ...held, equity: 95_000_000 }).level, "fine");
  assert.equal(liquidationWatch({ ...held, equity: 89_000_000 }).level, "watch");
  assert.equal(liquidationWatch({ ...held, equity: 75_000_000 }).level, "watch", "a quarter left is not yet close");
  assert.equal(liquidationWatch({ ...held, equity: 74_999_999 }).level, "close");
  assert.equal(liquidationWatch({ ...held, equity: 74_999_999 }).share < WATCH_CLOSE, true);
  assert.equal(WATCH_NEAR, 0.5);
  // margin added past what it takes to open does not read as more than all of the room
  assert.equal(liquidationWatch({ ...held, equity: 500_000_000 }).share, 1);
  // below the margin to stay open: the relayer says so, and nothing is left
  const gone = liquidationWatch({ ...held, equity: 55_000_000, mark: 8_000_000, liquidatable: true });
  assert.deepEqual([gone.level, gone.share, gone.left], ["now", 0, 0]);
  // no price liquidates it, or the relayer sent no figures: nothing is claimed
  const padded = liquidationWatch({ ...held, liquidation: null });
  assert.deepEqual([padded.level, padded.distance, padded.moves], ["fine", null, null]);
  assert.deepEqual(liquidationWatch({ lots: -1_000 }), { level: "fine", share: null, distance: null, left: null, moves: null, falls: false });
  assert.equal(liquidationWatch(held).moves, null, "no daily move, no count of them");

  // the warnings: what may be liquidated now first, then the nearest
  const close = { ...held, tenor: "3D", equity: 70_000_000, mark: 8_600_000 };
  const closer = { ...held, tenor: "1M", lots: -1_000, equity: 62_000_000, mark: 12_700_000, liquidation: 12_780_000 };
  const now = { ...held, tenor: "1D", equity: 50_000_000, liquidatable: true };
  assert.deepEqual(watched([held, close, now, closer]).map((found) => found.position.tenor), ["1D", "1M", "3D"]);
  assert.deepEqual(watched(null), []);
  assert.equal(watched([close], () => 0.3)[0].watch.moves, 429_000 / 300_000);

  assert.equal(
    watchSentence("Dallas · Temperature · 3 days", liquidationWatch(close), "deg C", 2),
    "Dallas · Temperature · 3 days is close to liquidation: a keeper may start to close it if the price falls another 0.43 °C. It can lose 10.00 test USDC more before that.",
  );
  assert.match(watchSentence("X", liquidationWatch(closer), "deg C", 2), /if the price rises another 0\.08 °C\. It can lose 2\.00 test USDC/);
  assert.equal(watchSentence("X", liquidationWatch(now), "deg C", 2), "X: a keeper may close part of this position now.");
  // a distance too small for the market's digits is shown with as many as it needs
  assert.match(watchSentence("X", liquidationWatch({ ...closer, liquidation: 12_700_400 }), "deg C", 2), /another 0\.0004 °C/);
  assert.equal(awayText(liquidationWatch(held, 0.3), "deg C", 2), "2.33 °C away, 7.8 daily moves");
  assert.equal(awayText(liquidationWatch(held), "deg C", 2), "2.33 °C away");
  assert.equal(awayText(liquidationWatch({ ...held, mark: 8_471_000 }, 0.3), "deg C", 2), "0.30 °C away, 1.0 daily move");
  assert.equal(awayText(liquidationWatch({ ...held, mark: 20_171_000 }, 0.3), "deg C", 2), "12.00 °C away, 40 daily moves");
  assert.equal(awayText(padded, "deg C", 2), "");
});

test("a position that got smaller without an order is told from one that did not", () => {
  const before = [
    { market: "dallas_tavg", tenor: "1W", lots: 2_000 }, { market: "dallas_tavg", tenor: "1M", lots: -1_000 },
    { market: "dallas_hdd", tenor: "1W", lots: 500 }, { market: "dallas_cdd", tenor: "1W", lots: 500 },
  ];
  const after = [
    { market: "dallas_tavg", tenor: "1W", lots: 1_200 },    // part of it closed
    { market: "dallas_hdd", tenor: "1W", lots: 800 },       // grew
    { market: "dallas_cdd", tenor: "1W", lots: -500 },      // turned over
    { market: "new_york_tavg", tenor: "1W", lots: 1_000 },  // new
  ];
  assert.deepEqual(shrunk(before, after), [
    { market: "dallas_tavg", tenor: "1W", was: 2_000, now: 1_200 },
    { market: "dallas_tavg", tenor: "1M", was: -1_000, now: 0 },
    { market: "dallas_cdd", tenor: "1W", was: 500, now: -500 },
  ]);
  assert.deepEqual(shrunk(before, before), []);
  assert.deepEqual(shrunk(null, after), []);
  assert.deepEqual(shrunk(before, null).length, 4);
  assert.equal(
    shrunkSentence("Dallas · Temperature · 1 week", { was: 2_000, now: 1_200 }),
    "Dallas · Temperature · 1 week was long 2 and is now long 1.2. This page did not send that. If you did not do it in another tab, a keeper liquidated part of it.",
  );
  assert.match(shrunkSentence("X", { was: -1_000, now: 0 }), /was short 1 and is now closed\..* a keeper liquidated it\.$/);
});

test("the terminal page links to the zKPI methodology section", () => {
  const page = readFileSync(new URL("../zkpi/perps/index.html", import.meta.url), "utf8");
  const from = page.indexOf('<details class="how"');
  assert.ok(from > 0);
  const how = page.slice(from, page.indexOf("</details>", from));
  assert.match(how, /<a href="\/#methodology">/);
});

test("a link from the main page names a market, a period and perhaps a side", () => {
  assert.deepEqual(linked("#dallas_tavg/1M"), { market: "dallas_tavg", tenor: "1M", side: null });
  assert.deepEqual(linked("#ercot_west_wind3/1D/sell"), { market: "ercot_west_wind3", tenor: "1D", side: "sell" });
  // an index of a chain's own figures, as the zKPI page writes it
  assert.deepEqual(linked("#SOL-REV-PERP/7E"), { market: "SOL-REV-PERP", tenor: "7E", side: null });
  assert.deepEqual(linked("#JITO-MEV-PERP/7E/buy"), { market: "JITO-MEV-PERP", tenor: "7E", side: "buy" });
  assert.deepEqual(linked("#SOL-SOFR/7E"), { market: "SOL-SOFR", tenor: "7E", side: null });
  assert.deepEqual(linked("#JITO-TIP/7E"), { market: "JITO-MEV-PERP", tenor: "7E", side: null });
  assert.deepEqual(linked("", "?market=SOL-REV-PERP"), { market: "SOL-REV-PERP", tenor: "7E", side: null });
  assert.deepEqual(linked("", "?market=JITO-TIP"), { market: "JITO-MEV-PERP", tenor: "7E", side: null });
  assert.deepEqual(linked("", "?market=SOL-BURN&side=sell"), { market: "SOL-REV-PERP", tenor: "7E", side: "sell" });
  assert.deepEqual(linked("", "?market=STK-FLOW&tenor=7E&side=buy"), { market: "STK-FLOW", tenor: "7E", side: "buy" });
  for (const hash of ["", "#", "#dallas_tavg", "#dallas_tavg/month", "#dallas_tavg/1M/hold", "#/learn",
    "#Dallas/1M", "#dallas_tavg/1M/buy/more", "dallas_tavg/1M", "#SOL-REV-PERP", "#-SOL/7E", "#sol-rev/7E", null, undefined]) {
    assert.equal(linked(hash), null);
  }
  // a link to a market the test does not list opens the usual one
  const groups = groupMarkets([{ market: "new_york_tavg", tenor: "1W" }, { market: "dallas_tavg", tenor: "1M" }]);
  const link = linked("#dallas_tavg/1M/sell");
  assert.deepEqual(firstMarket(groups, `${link.market}|${link.tenor}`), { market: "dallas_tavg", tenor: "1M" });
  assert.deepEqual(firstMarket(groups, "nowhere_tavg|1M"), { market: "new_york_tavg", tenor: "1W" });
});

test("an order names its maker only where more than the house quotes the market", () => {
  const house = "HouseAddressAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
  const desk = "DeskAddressBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
  const both = { ...DALLAS, makers: [
    { maker: house, house: true, buy: DALLAS.buy, sell: DALLAS.sell, sequence: 21, paused: false },
    { maker: desk, house: false, buy: DALLAS.buy - 50_000, sell: DALLAS.sell - 90_000, sequence: 3, paused: false },
  ] };
  // a row from before there were several makers, or with the house alone, is the house's
  assert.equal(makerName(desk, DALLAS), "The house");
  assert.equal(makerName(house, both), "The house");
  assert.equal(makerName(desk, both), "Maker Desk…BBBB");
  assert.equal(makerName(desk, { ...DALLAS, makers: [both.makers[1]] }), "Maker Desk…BBBB");
  // a maker the operator named is called by its name
  assert.equal(makerName(desk, { ...DALLAS, makers: [both.makers[0], { ...both.makers[1], name: "Forecasts" }] }), "Forecasts");
  assert.equal(quoters(DALLAS), "The house");
  assert.equal(quoters(both), "No maker");

  const quote = { filled: 1_000, refused: 1_000, price: DALLAS.buy - 50_000, fee: 200_000, pays: 120_000_000,
                  receives: 0, after: { lots: 1_000, entry: DALLAS.buy - 50_000, margin: 120_000_000, liquidation: 8_000_000 },
                  maker: desk };
  const rows = summaryRows(quote, both, "buy");
  assert.deepEqual(rows.find((row) => row.label === "Fills against"), { label: "Fills against", text: "Maker Desk…BBBB", tone: "", key: false });
  assert.ok(rows.some((row) => row.label === "Maker Desk…BBBB fills"));
  // with the house alone nothing new is said
  assert.ok(!summaryRows({ ...quote, maker: house }, DALLAS, "buy").some((row) => row.label === "Fills against"));
  assert.match(unusual(quote, both, "buy", 1_000_000_000)[0], /^Maker Desk…BBBB fills only/);

  const button = (row, given) => buttonState({ running: true, wallet: {}, row, sizeText: "1", size: 1_000,
    quote: given, quoteError: null, balance: 1_000_000_000, busy: false, side: "buy", skipReview: false, forced: false });
  assert.equal(button({ ...both, buy: null }, null).label, "No maker is quoting this now");
  assert.equal(button({ ...DALLAS, buy: null }, null).label, "The house is not quoting this now");
  assert.equal(button(both, { ...quote, filled: 0 }).label, "Maker Desk…BBBB cannot fill this now");
});

test("makers that disagree so far that the buy price is below the sell price are said to", () => {
  const makers = [
    { maker: "HouseAddressAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", house: true, buy: 9_855_000, sell: 9_122_000 },
    { maker: "ForecastsBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB", house: false, buy: 8_981_000, sell: 8_460_000 },
    { maker: "ClimateCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC", house: false, buy: 12_769_000, sell: 12_248_000 },
  ];
  const row = { ...DALLAS, buy: 8_981_000, sell: 12_248_000, makers };
  assert.equal(crossedNote(row),
    "The makers disagree here. Maker Fore…BBBB sells to you for less than Maker Clim…CCCC buys from you, "
    + "so the buy price is below the sell price. A buy meets the first and a sell the second.");
  // the house named as the house, in the middle of a sentence
  const houseBuys = { ...row, sell: 9_900_000, makers: [{ ...makers[0], sell: 9_900_000 }, makers[1]] };
  assert.match(crossedNote(houseBuys), /for less than the house buys/);
  // makers that agree, one maker, or a side missing: nothing to say
  assert.equal(crossedNote({ ...row, buy: 12_769_000, sell: 9_122_000 }), null);
  assert.equal(crossedNote({ ...DALLAS, buy: 1, sell: 2 }), null);
  assert.equal(crossedNote({ ...row, buy: null }), null);
});
