// What the devnet screen computes from what the relayer tells it, kept apart from the screen
// so it can be tested on its own (node --test site/test). Every number the relayer sends is a
// whole number in the program's own scale: a price in millionths, a size in thousandths of a
// lot, money in millionths of a test USDC. Nothing here reaches the network or the page.

export const PRICE_ONE = 1_000_000;
export const LOT_ONE = 1_000;
export const USDC = 1_000_000;

const UNITS = {
  "deg C": "°C",
  "(m/s)^3": "(m/s)³",
  "W/m2": "W/m²",
  "degree days/day": "DD/day",
  "mm/day": "mm/day",
};

export function unitLabel(unit) {
  return unit ? (UNITS[unit] ?? unit) : "";
}

function grouped(value, digits) {
  const text = Math.abs(value).toLocaleString("en-US", {
    minimumFractionDigits: digits, maximumFractionDigits: digits,
  });
  // no "−0.00": a value that rounds to nothing has no sign
  return value < 0 && Number(text.replace(/,/g, "")) !== 0 ? `−${text}` : text;
}

// A price, from millionths. Missing is a dash, never a zero.
export function price(value, digits = 3) {
  return Number.isFinite(value) ? grouped(value / PRICE_ONE, digits) : "–";
}

// An amount of test USDC, from millionths.
export function money(value, digits = 2) {
  return Number.isFinite(value) ? grouped(value / USDC, digits) : "–";
}

export function signedMoney(value, digits = 2) {
  if (!Number.isFinite(value)) return "–";
  const text = money(value, digits);
  return value > 0 && Number(text.replace(/,/g, "")) !== 0 ? `+${text}` : text;
}

// A size in lots, from thousandths, with no more digits than it needs.
export function lots(value) {
  if (!Number.isFinite(value)) return "–";
  return grouped(value / LOT_ONE, 3).replace(/\.?0+$/, "");
}

// How a position reads: its side and its size.
export function sideText(positionLots) {
  return `${positionLots > 0 ? "Long" : "Short"} ${lots(Math.abs(positionLots))}`;
}

// Digits after the point for one market's prices: enough that the gap between its buy and
// sell prices shows with two significant figures.
export function digitsFor(rows) {
  const gaps = rows
    .filter((row) => Number.isFinite(row.buy) && Number.isFinite(row.sell) && row.buy > row.sell)
    .map((row) => (row.buy - row.sell) / PRICE_ONE);
  if (!gaps.length) return 3;
  const least = Math.min(...gaps);
  return Math.max(0, Math.min(4, 1 - Math.floor(Math.log10(least))));
}

// What the visitor typed as a size, in thousandths of a lot, or null if it is not one the
// screen takes: more than zero, no finer than a thousandth, no more than `most`.
export function lotsFromText(text, most) {
  const trimmed = String(text).trim();
  if (!/^\d+(\.\d{1,3})?$/.test(trimmed)) return null;
  const value = Math.round(Number(trimmed) * LOT_ONE);
  return value > 0 && value <= most ? value : null;
}

// What the visitor typed as an amount of test USDC, in millionths, or null.
export function moneyFromText(text) {
  const trimmed = String(text).trim();
  if (!/^\d+(\.\d{1,6})?$/.test(trimmed)) return null;
  const value = Math.round(Number(trimmed) * USDC);
  return value > 0 ? value : null;
}

// The markets as the picker lists them: one entry a market, its tenors shortest first.
export function groupMarkets(rows) {
  const groups = new Map();
  for (const row of rows) {
    if (!groups.has(row.market)) groups.set(row.market, []);
    groups.get(row.market).push(row);
  }
  return [...groups.entries()]
    .map(([market, tenors]) => ({ market, tenors: tenors.sort((a, b) => a.days - b.days) }))
    .sort((a, b) => a.market.localeCompare(b.market));
}

// The worst average price the visitor's trade may fill at, in millionths. It is the quoted
// price moved against them by half the gap between the market's buy and sell prices, so a
// price that moves a little between the quote and the chain still fills, and one that moves
// further does not.
export function limitFor(side, quoted, row) {
  const gap = Number.isFinite(row?.buy) && Number.isFinite(row?.sell) ? Math.abs(row.buy - row.sell) : 0;
  const give = Math.max(1, Math.ceil(gap / 2));
  return side === "buy" ? quoted + give : quoted - give;
}

// The order that closes a position: all of it, the other way.
export function closingOrder(position) {
  return { side: position.lots > 0 ? "sell" : "buy", lots: Math.abs(position.lots) };
}

// How far the mark is from the price at which the position may be liquidated, as a share of
// the margin's room: 1 when the mark is at the entry side with all its room, 0 at the
// liquidation price. Null when the position has no liquidation price.
export function room(position) {
  if (!Number.isFinite(position.liquidation) || !Number.isFinite(position.mark)) return null;
  const whole = Math.abs(position.entry - position.liquidation);
  if (whole === 0) return 0;
  const left = position.lots > 0 ? position.mark - position.liquidation : position.liquidation - position.mark;
  return Math.max(0, Math.min(1, left / whole));
}

// How near a position is to the price at which a keeper may start to close it, from what the
// relayer says of it. `share` is how much is left of the room a position starts with: its
// equity above the margin to stay open, over the gap between the margin to open and the
// margin to stay open, held between 0 and 1. The level is "now" when it may be liquidated at
// this mark, "close" with under a quarter of that room left, "watch" with under a half,
// and "fine" otherwise. `distance` is how far the mark is from that price, in millionths of
// the index, `left` what the position can still lose before it, in millionths of a test USDC,
// and `moves` the distance in the market's typical daily moves, when the price file gives
// one (`dailyMove`, in the index's own unit).
export const WATCH_CLOSE = 0.25;
export const WATCH_NEAR = 0.5;
export function liquidationWatch(position, dailyMove = null) {
  const finite = (...values) => values.every(Number.isFinite);
  const { equity, maintenance, initial, mark, liquidation } = position ?? {};
  const cushion = finite(initial, maintenance) ? initial - maintenance : 0;
  const share = finite(equity) && cushion > 0 ? Math.max(0, Math.min(1, (equity - maintenance) / cushion)) : null;
  const distance = finite(mark, liquidation) ? Math.abs(mark - liquidation) : null;
  let level = "fine";
  if (position?.liquidatable) level = "now";
  else if (share !== null && share < WATCH_CLOSE) level = "close";
  else if (share !== null && share < WATCH_NEAR) level = "watch";
  return {
    level, share: position?.liquidatable ? 0 : share, distance,
    left: finite(equity, maintenance) ? Math.max(0, equity - maintenance) : null,
    moves: distance !== null && Number.isFinite(dailyMove) && dailyMove > 0 ? distance / (dailyMove * PRICE_ONE) : null,
    falls: position?.lots > 0,
  };
}

// The positions a visitor is warned about, the nearest to liquidation first: those that may
// be liquidated now, then those close to it. `dailyMoveOf(position)` gives the market's
// typical daily move, or nothing.
export function watched(positions, dailyMoveOf = () => null) {
  const order = { now: 0, close: 1 };
  return (positions ?? [])
    .map((position) => ({ position, watch: liquidationWatch(position, dailyMoveOf(position)) }))
    .filter((found) => found.watch.level in order)
    .sort((a, b) => order[a.watch.level] - order[b.watch.level] || (a.watch.share ?? 0) - (b.watch.share ?? 0));
}

// A difference of prices with as many more digits than `places` as it needs to show as more
// than nothing.
function gapText(gap, places) {
  let shown = places;
  while (shown < 6 && Number(price(gap, shown).replace(/,/g, "")) === 0) shown += 1;
  return price(gap, shown);
}

// The warning for one position, in words. `name` is the instrument as the screen names it.
export function watchSentence(name, watch, unit, places = 3) {
  if (watch.level === "now") return `${name}: a keeper may close part of this position now.`;
  const far = watch.distance === null ? "" : ` if the price ${watch.falls ? "falls" : "rises"} another ${`${gapText(watch.distance, places)} ${unitLabel(unit)}`.trim()}`;
  const loss = watch.left === null ? "" : ` It can lose ${money(watch.left)} test USDC more before that.`;
  return `${name} is close to liquidation: a keeper may start to close it${far}.${loss}`;
}

// How far the mark is from a position's liquidation price, in a few words for a narrow cell.
export function awayText(watch, unit, places = 3) {
  if (watch.distance === null) return "";
  const moves = watch.moves === null ? "" : `, ${watch.moves < 10 ? watch.moves.toFixed(1) : Math.round(watch.moves)} daily ${watch.moves.toFixed(1) === "1.0" ? "move" : "moves"}`;
  return `${`${gapText(watch.distance, places)} ${unitLabel(unit)}`.trim()} away${moves}`;
}

// The positions that got smaller, turned over or went away between two readings of the
// account, as { market, tenor, was, now } in thousandths of a lot. The screen shows them
// when it did not send the order itself: a keeper's liquidation looks like this.
export function shrunk(before, after) {
  const now = new Map((after ?? []).map((position) => [`${position.market}|${position.tenor}`, position.lots]));
  return (before ?? [])
    .map((position) => ({ market: position.market, tenor: position.tenor, was: position.lots, now: now.get(`${position.market}|${position.tenor}`) ?? 0 }))
    .filter((change) => change.was !== 0 && (Math.sign(change.now) !== Math.sign(change.was) || Math.abs(change.now) < Math.abs(change.was)));
}

// What the screen says of such a change. It says what the chain shows and what that may mean.
export function shrunkSentence(name, change) {
  const now = change.now === 0 ? "closed" : sideText(change.now).toLowerCase();
  return `${name} was ${sideText(change.was).toLowerCase()} and is now ${now}. This page did not send that. `
    + `If you did not do it in another tab, a keeper liquidated ${change.now === 0 ? "it" : "part of it"}.`;
}

// An address shortened for a narrow place: its first and last four letters.
export function shortAddress(address) {
  return address.length > 12 ? `${address.slice(0, 4)}…${address.slice(-4)}` : address;
}

// Who fills an order or holds the other side of a position: the house, or another maker by
// its address. `row` is the market's row, which lists the makers that quote it. Without that
// list, or for the house's own address, it is the house.
export function makerName(maker, row) {
  const makers = row?.makers;
  if (!Array.isArray(makers) || makers.length === 0) return "The house";
  const entry = makers.find((one) => one.maker === maker) ?? (makers.length === 1 ? makers[0] : null);
  if (!entry || entry.house) return "The house";
  // the name the operator gave the maker, where the relayer has one
  if (entry.name) return entry.name;
  return `Maker ${shortAddress(entry.maker)}`;
}

// Who a market's prices come from, in a sentence's subject: the house alone, or the makers.
export function quoters(row) {
  return Array.isArray(row?.makers) && row.makers.length > 1 ? "No maker" : "The house";
}

// What a market's prices say when its makers disagree so far that one sells below what another
// buys at: the best buy price is below the best sell price. A buy then meets one maker and a
// sell another, and the screen says so, so that the two prices do not look wrong. Null when the
// makers agree, or when one maker quotes the market.
export function crossedNote(row) {
  if (!Array.isArray(row?.makers) || row.makers.length < 2) return null;
  if (!Number.isFinite(row.buy) || !Number.isFinite(row.sell) || row.buy >= row.sell) return null;
  const at = (side, value) => row.makers.find((maker) => maker[side] === value);
  const [cheapest, dearest] = [at("buy", row.buy), at("sell", row.sell)];
  const seller = makerName(cheapest?.maker, row);
  const buyer = makerName(dearest?.maker, row).replace(/^The house$/, "the house");
  return `The makers disagree here. ${seller} sells to you for less than ${buyer} buys from you, `
    + "so the buy price is below the sell price. A buy meets the first and a sell the second.";
}

// ─── names: a market is a place and a measure, an instrument is those and a tenor ─────────────

// What each kind of market measures, in the order the picker's filter lists them. The key is
// the end of a market's name as the price file writes it.
export const MEASURES = [
  ["tavg", "Temperature", "The daily mean temperature, averaged over the period."],
  ["hdd", "Heating degree days", "For each day, how far the middle of its high and low is below 65 °F (18.33 °C), averaged over the period. It rises with the need for heating."],
  ["cdd", "Cooling degree days", "For each day, how far the middle of its high and low is above 65 °F (18.33 °C), averaged over the period. It rises with the need for cooling."],
  ["wetbulb", "Wet-bulb temperature", "The average wet-bulb temperature over the period, from temperature and humidity together. It follows the load on cooling."],
  ["wind3", "Wind³", "The average over the period of the hourly wind speed at 100 metres, cubed. A wind turbine's output follows it."],
  ["solar", "Solar", "The average sunlight reaching the ground over the period, counted over all 24 hours of the day."],
  ["precip", "Rain", "The average over the period of a day's rain and the water in its snow."],
];

const SMALL_WORDS = new Set(["de", "of"]);
const UPPER_WORDS = new Set(["uk", "ercot"]);

function titled(words) {
  return words.map((word, index) => {
    if (UPPER_WORDS.has(word)) return word.toUpperCase();
    if (index > 0 && SMALL_WORDS.has(word)) return word;
    return word.charAt(0).toUpperCase() + word.slice(1);
  }).join(" ");
}

// A market's name in two parts. `dallas_tavg` is the place "Dallas" and the measure
// "Temperature". A kind this screen does not know keeps the price file's own word for it.
export function nameOf(market) {
  const words = String(market).split("_");
  for (const [key, measure, about] of MEASURES) {
    if (words.length > 1 && words[words.length - 1] === key) {
      return { place: titled(words.slice(0, -1)), measure, kind: key, about };
    }
  }
  return words.length > 1
    ? { place: titled(words.slice(0, -1)), measure: titled(words.slice(-1)), kind: words[words.length - 1], about: "" }
    : { place: titled(words), measure: "", kind: "", about: "" };
}

const TENOR_WORDS = {
  D: ["day", "days"], W: ["week", "weeks"], M: ["month", "months"], Y: ["year", "years"],
  // an index that steps once an epoch of the chain it is read from is averaged over epochs
  E: ["epoch", "epochs"],
};

// A tenor in words: `1W` is "1 week", `3M` is "3 months", `7E` is "7 epochs".
export function tenorWords(tenor) {
  const found = /^(\d+)([DWMYE])$/.exec(String(tenor));
  if (!found) return String(tenor);
  const count = Number(found[1]);
  return `${count} ${TENOR_WORDS[found[2]][count === 1 ? 0 : 1]}`;
}

// An instrument's name, always in this order: place, measure, tenor.
export function instrumentName(market, tenor) {
  const { place, measure } = nameOf(market);
  return [place, measure, tenorWords(tenor)].filter(Boolean).join(" · ");
}

// The kinds of market the picker can filter by: those the list holds, in the order above,
// then any this screen does not know.
export function kindsOf(groups) {
  const held = new Set(groups.map((group) => nameOf(group.market).kind));
  const known = MEASURES.filter(([key]) => held.has(key)).map(([key, measure]) => ({ kind: key, measure }));
  const others = [...held].filter((kind) => kind && !MEASURES.some(([key]) => key === kind)).sort()
    .map((kind) => ({ kind, measure: titled([kind]) }));
  return [...known, ...others];
}

// The markets the picker shows for what was typed and the kind chosen. Every word typed must
// be in the place or the measure. They are listed by place and then by the order of the kinds.
export function findMarkets(groups, text = "", kind = "") {
  const words = String(text).toLowerCase().split(/\s+/).filter(Boolean);
  const order = new Map(MEASURES.map(([key], index) => [key, index]));
  return groups
    .map((group) => ({ ...group, ...nameOf(group.market) }))
    .filter((group) => !kind || group.kind === kind)
    .filter((group) => {
      const hay = `${group.place} ${group.measure} ${group.market}`.toLowerCase();
      return words.every((word) => hay.includes(word));
    })
    .sort((a, b) => a.place.localeCompare(b.place)
      || (order.get(a.kind) ?? 99) - (order.get(b.kind) ?? 99)
      || a.market.localeCompare(b.market));
}

// ─── what a lot is, and what a size costs ─────────────────────────────────────────────────────

// What one lot gains or loses for one unit of the index, in millionths of a test USDC. It is
// the market's own point value: the program multiplies it by the lots and by the price's move.
export function lotValue(row) {
  return Number.isFinite(row?.point_value) && row.point_value > 0 ? row.point_value : null;
}

// The sizes the price-by-size ladder shows, in thousandths of a lot: 1, 5, 10 and 25 lots,
// those the venue takes.
export function ladderSizes(most) {
  return [1, 5, 10, 25].map((size) => size * LOT_ONE).filter((size) => size <= most);
}

// Money for a move of the price: `lots` thousandths of a lot, `move` millionths of the index,
// at the market's point value. Rounded to a millionth of a test USDC, a half away from zero
// whichever way the move is.
export function moveMoney(lotsHeld, move, pointValue) {
  if (![lotsHeld, move, pointValue].every(Number.isFinite)) return null;
  const exact = (lotsHeld / LOT_ONE) * (move / PRICE_ONE) * pointValue;
  return Math.sign(exact) * Math.round(Math.abs(exact));
}

// What a trade's preview says, as the rows the ticket and the review both show. Each row is
// { label, text, tone } where tone is "", "warn" or "muted". `held` is the position already
// open in this instrument, or null. `places` is how many digits the market's prices show,
// and `dailyMove` the market's typical daily move in the index's unit, where the price file
// gives one.
export function summaryRows(preview, row, side, held = null, places = null, dailyMove = null) {
  if (!preview || !row) return [];
  const unit = unitLabel(row.unit);
  places ??= digitsFor([row]);
  const withUnit = (value) => `${price(value, places)} ${unit}`.trim();
  const rows = [];
  rows.push({ label: "Price", text: withUnit(preview.price), tone: "", key: true });
  const touch = side === "buy" ? row.buy : row.sell;
  const gapWithUnit = (gap) => `${gapText(gap, places)} ${unit}`.trim();
  const inMoney = (gap) => `${money(moveMoney(preview.filled, gap, lotValue(row)))} test USDC`;
  if (Number.isFinite(touch) && Number.isFinite(preview.price) && preview.price !== touch) {
    const worse = Math.abs(preview.price - touch);
    rows.push({ label: "The size moves the price by", text: `${gapWithUnit(worse)}, ${inMoney(worse)}`, tone: "" });
  }
  if (Number.isFinite(row.mark) && Number.isFinite(preview.price) && preview.price !== row.mark) {
    const gap = Math.abs(preview.price - row.mark);
    rows.push({
      label: preview.price > row.mark ? "Above the mark by" : "Below the mark by",
      text: `${gapWithUnit(gap)}, ${inMoney(gap)}`,
      tone: "",
    });
  }
  if (Array.isArray(row.makers) && row.makers.length > 1 && preview.maker) {
    rows.push({ label: "Fills against", text: makerName(preview.maker, row), tone: "" });
  }
  if (preview.refused > 0) {
    rows.push({
      label: `${makerName(preview.maker, row)} fills`,
      text: `${lots(preview.filled)} of ${lots(preview.filled + preview.refused)} lots`,
      tone: "warn",
      key: true,
    });
  }
  if (preview.pays > 0) rows.push({ label: "You pay now", text: `${money(preview.pays)} test USDC`, tone: "", key: true });
  if (preview.receives > 0) rows.push({ label: "You receive now", text: `${money(preview.receives)} test USDC`, tone: "", key: true });
  rows.push({ label: "Of which fee", text: `${money(preview.fee)} test USDC`, tone: "muted" });
  if (preview.after) {
    rows.push({ label: "Position after", text: sideText(preview.after.lots), tone: "" });
    rows.push({ label: "Margin held after", text: `${money(preview.after.margin)} test USDC`, tone: "" });
    rows.push({
      label: "Liquidation starts at",
      text: Number.isFinite(preview.after.liquidation) ? withUnit(preview.after.liquidation) : "no price",
      tone: "warn",
      key: true,
    });
    // how far the mark is from there now: the room the position starts with
    if (Number.isFinite(preview.after.liquidation) && Number.isFinite(row.mark)) {
      const away = Math.abs(row.mark - preview.after.liquidation);
      const text = `${gapWithUnit(away)} ${preview.after.liquidation < row.mark ? "below" : "above"} the mark`;
      rows.push({ label: "That is", text, tone: "muted", key: true });
      if (Number.isFinite(dailyMove) && dailyMove > 0) {
        const moves = away / (dailyMove * PRICE_ONE);
        rows.push({ label: "In typical daily moves of this price", text: moves < 10 ? moves.toFixed(1) : String(Math.round(moves)), tone: "muted" });
      }
    }
    const funding = fundingAtRoll(preview.after.lots, row);
    if (funding !== null) {
      rows.push({
        label: "Funding at the next roll",
        text: funding === 0 ? "none" : `you ${funding > 0 ? "pay" : "receive"} ${money(Math.abs(funding))} test USDC`,
        tone: "muted",
      });
    }
  } else {
    rows.push({ label: "Position after", text: held ? "closed" : "none", tone: "", key: true });
  }
  return rows.map((row) => ({ key: false, ...row }));
}

// What a position pays in funding when its market next rolls, in millionths of a test USDC:
// more than zero is paid by the holder, less is received. The program charges a day's roll to
// the long and pays it to the short, and the mark moves by the same roll that day. It adds
// the skew: a charge on the side most positions are on, paid to the other side. The skew
// here is at the open interest now. The program takes the open interest at the roll.
export function fundingAtRoll(lotsHeld, row) {
  const value = lotValue(row);
  if (value === null || !Number.isFinite(row?.roll_per_day) || !Number.isFinite(lotsHeld)) return null;
  return moveMoney(lotsHeld, row.roll_per_day + skewOf(row), value);
}

// The skew term of a day's funding for one lot, in the price's own millionths: more than zero
// is paid by a buyer. Zero when the relayer gives none, which is a market with the skew off.
export function skewOf(row) {
  return Number.isFinite(row?.skew_per_day) ? row.skew_per_day : 0;
}

// The part of a lot's funding that is the skew, in millionths of a test USDC, or null when
// there is none to speak of.
export function skewAtRoll(lotsHeld, row) {
  const value = lotValue(row);
  if (value === null || !Number.isFinite(lotsHeld) || skewOf(row) === 0) return null;
  return moveMoney(lotsHeld, skewOf(row), value);
}

// Why an order is out of the ordinary, as sentences. An order with any of these is always
// reviewed before it is sent, whatever the visitor has chosen. `balance` is the free test
// USDC in millionths.
export function unusual(preview, row, side, balance) {
  if (!preview || !row) return [];
  const why = [];
  if (preview.refused > 0) {
    why.push(`${makerName(preview.maker, row)} fills only ${lots(preview.filled)} of the ${lots(preview.filled + preview.refused)} lots you asked for.`);
  }
  const touch = side === "buy" ? row.buy : row.sell;
  const gap = Number.isFinite(row.buy) && Number.isFinite(row.sell) ? row.buy - row.sell : null;
  if (gap !== null && gap > 0 && Number.isFinite(touch) && Math.abs(preview.price - touch) > gap / 2) {
    why.push("At this size the price is worse than one lot's by more than half the gap between the buy and sell prices.");
  }
  if (Number.isFinite(balance) && balance > 0 && preview.pays > balance / 2) {
    why.push("It takes more than half of the test USDC in your wallet.");
  }
  return why;
}

// What the ticket's button says and whether it can be pressed. The reason an order cannot be
// sent is said on the button itself.
export function buttonState({ running, wallet, row, sizeText, size, quote, quoteError, balance, busy, side, skipReview, forced }) {
  const verb = side === "buy" ? "Buy" : "Sell";
  const stop = (label) => ({ label, enabled: false, review: false });
  if (busy) return stop("Sending…");
  if (!running) return stop("The test is not running");
  if (!wallet) return stop("This browser cannot keep a key");
  if (!row) return stop("Choose a market");
  if (row.paused) return stop("This market is paused");
  if (!Number.isFinite(side === "buy" ? row.buy : row.sell)) {
    return stop(quoters(row) === "No maker" ? "No maker is quoting this now" : "The house is not quoting this now");
  }
  if (String(sizeText ?? "").trim() === "") return stop("Type a size");
  if (size === null) return stop("That is not a size");
  const cannot = `${makerName(quote?.maker, row)} cannot fill this now`;
  if (quoteError) return stop(quoteError.length <= 44 ? quoteError : cannot);
  if (!quote) return stop("Pricing…");
  if (quote.filled <= 0) return stop(cannot);
  if (Number.isFinite(balance) && quote.pays > balance) return stop("Not enough test USDC");
  const review = !skipReview || forced;
  return { label: review ? `Review ${verb.toLowerCase()}` : `${verb} ${lots(quote.filled)} ${quote.filled === LOT_ONE ? "lot" : "lots"}`, enabled: true, review };
}

// The order in words, as the review states it.
export function orderSentence(side, preview, market, tenor, unit, places = 3) {
  const count = `${lots(preview.filled)} ${preview.filled === LOT_ONE ? "lot" : "lots"}`;
  return `${side === "buy" ? "Buy" : "Sell"} ${count} of ${instrumentName(market, tenor)} at about ${price(preview.price, places)} ${unitLabel(unit)}`.trim() + ".";
}


// ─── the site's own list of markets, and the price file ───────────────────────────────────────

// The published list of markets (`/data/markets.json`) by market, for the names a person
// knows a place by. Anything that is not such a list gives an empty one.
export function catalogueOf(published) {
  const found = new Map();
  for (const entry of Array.isArray(published?.markets) ? published.markets : []) {
    if (typeof entry?.id !== "string" || typeof entry.place !== "string") continue;
    const text = (value) => (typeof value === "string" ? value : "");
    const number = (value) => (Number.isFinite(value) ? value : null);
    // a list may say what a market is in its own rows, where it is not a place's weather
    const facts = (Array.isArray(entry.facts) ? entry.facts : [])
      .filter((row) => typeof row?.label === "string" && typeof row.text === "string" && row.label && row.text)
      .map((row) => ({ label: row.label, text: row.text }));
    found.set(entry.id, {
      place: entry.place, region: text(entry.region), measure: text(entry.measure),
      latitude: number(entry.latitude), longitude: number(entry.longitude), station: text(entry.station),
      ...(facts.length ? { facts } : {}),
      // and what it measures in a word, where its key does not end in a kind this screen knows
      ...(text(entry.measure_name) ? { name: text(entry.measure_name) } : {}),
    });
  }
  return found;
}

// The record each tenor's index is taken from, as the price file names it (`settles_on`).
const RECORDS = {
  fast: "The opening hours of each run of ECMWF's 9 km forecast model, joined into one hourly record. It is out within hours.",
  era5: "ERA5, the reanalysis of ECMWF and Copernicus, on its 0.25° grid. It is out five days after the day it describes.",
  station: "The station's own daily record, from NOAA.",
};

// The forecast models the price file names, as people write them.
const FORECASTS = {
  ecmwf_aifs025_single: "ECMWF AIFS", ecmwf_ifs025: "ECMWF IFS", gem_seamless: "ECCC GEM",
  gfs_seamless: "NOAA GFS", icon_seamless: "DWD ICON",
};

function listed(words) {
  return words.length < 2 ? words.join("") : `${words.slice(0, -1).join(", ")} and ${words.at(-1)}`;
}

// A latitude and a longitude as a person reads them: 40.79° N, 74.06° W.
export function coordinates(latitude, longitude) {
  if (!Number.isFinite(latitude) || !Number.isFinite(longitude)) return "";
  const part = (value, plus, minus) => `${Math.abs(value).toFixed(2)}° ${value < 0 ? minus : plus}`;
  return `${part(latitude, "N", "S")}, ${part(longitude, "E", "W")}`;
}

// What a market and a period are, as the rows of the facts panel: what is measured, where,
// over which days, which record the index is taken from and what sets the price. A row is
// left out when neither the site's list nor the price file says it, so nothing is guessed.
// `model` is the price file's row for the instrument, or nothing.
export function marketFacts(market, tenor, catalogue = new Map(), model = null) {
  const named = describe(market, catalogue);
  const listing = catalogue.get(market);
  // a market the site's list describes in its own rows is shown with those and no others
  if (listing?.facts?.length) return listing.facts.map((row) => ({ ...row }));
  const rows = [];
  const measured = listing?.measure ? `${listing.measure}. The index is its average over the period.` : named.about;
  if (measured) rows.push({ label: "What is measured", text: measured });
  const point = coordinates(listing?.latitude, listing?.longitude);
  if (listing?.station) {
    rows.push({ label: "Where", text: `The weather station ${listing.station}${point ? `, at ${point}` : ""}.` });
  } else if (point) {
    rows.push({ label: "Where", text: `The one grid cell nearest ${point}. It is a point in ${named.place}, not the whole of it.` });
  }
  const days = Number.isFinite(model?.window_days) ? model.window_days : null;
  const issue = typeof model?.issue === "string" ? model.issue : "";
  if (days !== null && issue) {
    rows.push({
      label: "Over which days",
      text: `${days === 1 ? "The day" : `The ${days} days`} after ${issue}, the date of the model. `
        + "The period rolls forward a day at a time. A day runs by the place's local standard time, with no daylight saving.",
    });
  }
  const record = typeof model?.settles_on === "string" ? model.settles_on : "";
  if (record) rows.push({ label: "The index is taken from", text: RECORDS[record] ?? `The record the price file calls "${record}".` });
  if (typeof model?.priced_by === "string" && model.priced_by) {
    const runs = (Array.isArray(model.models) ? model.models : [])
      .filter((name) => typeof name === "string").map((name) => FORECASTS[name] ?? name);
    rows.push({
      label: "What sets the price",
      text: `The house's model, from ${model.priced_by}${runs.length ? `, with the newest runs of ${listed(runs)}` : ""}. `
        + "No observation settles a position: it is valued at the house's mark.",
    });
  }
  if (rows.length) rows.push({ label: "A weather app", text: "Its figure for the place is a guide. It is not this index." });
  return rows;
}

// A market as the screen names it: the published place and region where the site lists it,
// and the name made from its key where it does not.
export function describe(market, catalogue = new Map()) {
  const own = nameOf(market);
  const listed = catalogue.get(market);
  return {
    ...own, market, place: listed?.place ?? own.place, region: listed?.region ?? "",
    measure: own.measure || (listed?.name ?? ""),
  };
}

// The places the markets are in, by name, each with the measures traded there in the order of
// the kinds. Every word typed must be in the place, its region or one of its measures, and
// a measure that does not match what was typed is left out of a place that does.
export function placesOf(groups, catalogue = new Map(), text = "", kind = "") {
  const words = String(text).toLowerCase().split(/\s+/).filter(Boolean);
  const order = new Map(MEASURES.map(([key], index) => [key, index]));
  const places = new Map();
  for (const group of groups) {
    const named = describe(group.market, catalogue);
    if (kind && named.kind !== kind) continue;
    const key = `${named.place}|${named.region}`;
    if (!places.has(key)) places.set(key, { place: named.place, region: named.region, markets: [] });
    places.get(key).markets.push({ ...named, tenors: group.tenors });
  }
  const matches = (hay) => words.every((word) => hay.toLowerCase().includes(word));
  const found = [];
  for (const place of places.values()) {
    place.markets.sort((a, b) => (order.get(a.kind) ?? 99) - (order.get(b.kind) ?? 99) || a.market.localeCompare(b.market));
    const whole = matches(`${place.place} ${place.region}`);
    const markets = whole ? place.markets
      : place.markets.filter((market) => matches(`${place.place} ${place.region} ${market.measure} ${market.market}`));
    if (markets.length) found.push({ ...place, markets });
  }
  return found.sort((a, b) => a.place.localeCompare(b.place) || a.region.localeCompare(b.region));
}

const MARKET_ALIASES = {
  "JITO-TIP": "JITO-MEV-PERP",
  "SOL-BURN": "SOL-REV-PERP",
  "SOL-APY": "SOL-APY-PERP",
  "VAL-CNT": "VAT-BURN",
  "STAKE-FLOW": "STK-FLOW",
  "SOL-USDC-RATE": "SOL-SOFR",
  "PRIV-TVL": "PRIV-TX",
  "SOL-EQTY": "EQTY-MCAP",
  "X402-AGENT-VOL": "X402-VOL",
  "RWA/PUMP": "RWA-PUMP",
};

export function canonicalMarket(name) {
  const key = String(name ?? "").trim();
  return MARKET_ALIASES[key] ?? key;
}

// The market a link to this screen names: "#dallas_tavg/1M", "#SOL-REV-PERP/7E", or
// "?market=SOL-REV-PERP&tenor=7E" (also resolving Day-1 market aliases like JITO-TIP or
// SOL-BURN). Null for anything else, so an odd address opens the usual market.
export function linked(hash, search = "") {
  const match = /^#([a-z0-9_]+|[A-Z][A-Z0-9-]*)\/(\d+[DWMYE])(?:\/(buy|sell))?$/.exec(String(hash ?? ""));
  if (match) {
    return { market: canonicalMarket(match[1]), tenor: match[2], side: match[3] ?? null };
  }
  if (search) {
    const params = new URLSearchParams(String(search).replace(/^\?/, ""));
    const rawMarket = params.get("market");
    if (rawMarket) {
      const market = canonicalMarket(rawMarket);
      if (/^([a-z0-9_]+|[A-Z][A-Z0-9-]*)$/.test(market)) {
        const rawTenor = params.get("tenor");
        const tenor = rawTenor && /^\d+[DWMYE]$/.test(rawTenor) ? rawTenor : "7E";
        const rawSide = params.get("side");
        const side = rawSide === "buy" || rawSide === "sell" ? rawSide : null;
        return { market, tenor, side };
      }
    }
  }
  return null;
}

// The market the screen opens on: the one this browser was on last if the venue still has
// it, else the first it has of a few places most people know, else the first by place.
export function firstMarket(groups, remembered = null) {
  const has = (market) => groups.find((group) => group.market === market);
  const tenorOf = (group, wanted) => (group.tenors.find((row) => row.tenor === wanted)
    ?? group.tenors.find((row) => row.tenor === "1W") ?? group.tenors[0])?.tenor ?? null;
  if (!groups.length) return null;
  const [market, tenor] = String(remembered ?? "").split("|");
  const group = has(market)
    ?? ["new_york_tavg", "london_tavg", "dallas_tavg", "tokyo_tavg"].map(has).find(Boolean)
    ?? findMarkets(groups)[0];
  return { market: group.market, tenor: tenorOf(group, group.market === market ? tenor : "1W") };
}

// The size a sum of test USDC opens, in thousandths of a lot: as many as the sum covers at
// the market's margin and fee a lot, no more than the venue takes. Null when it covers none.
export function lotsForAmount(amount, row, most) {
  const each = (row?.initial_per_lot ?? 0) + (row?.fee_per_lot ?? 0);
  if (!Number.isFinite(amount) || amount <= 0 || !(each > 0)) return null;
  const size = Math.min(Math.floor((amount * LOT_ONE) / each), Number.isFinite(most) ? most : Infinity);
  return size > 0 ? size : null;
}

// The price file's rows by market and period, for the model's range and the normal.
export function pricedIndex(file) {
  const found = new Map();
  for (const row of Array.isArray(file?.rows) ? file.rows : []) {
    if (typeof row?.target === "string" && typeof row.anchor === "string") found.set(`${row.target}|${row.anchor}`, row);
  }
  return found;
}

// One market's outlook over its periods, in the index's own unit: the house's two prices and
// the mark from the chain, and the model's range and the normal from the price file where it
// has them. `low` and `high` span everything drawn. Null when there is nothing to draw.
export function outlook(rows, priced = new Map()) {
  const number = (value) => (Number.isFinite(value) ? value : null);
  const points = [...rows].sort((a, b) => a.days - b.days).map((row) => {
    const model = priced.get(`${row.market}|${row.tenor}`);
    const quantile = (name) => number(model?.quantiles?.[name]);
    return {
      tenor: row.tenor,
      sell: Number.isFinite(row.sell) ? row.sell / PRICE_ONE : null,
      buy: Number.isFinite(row.buy) ? row.buy / PRICE_ONE : null,
      mark: Number.isFinite(row.mark) ? row.mark / PRICE_ONE : null,
      low: quantile("0.05"), lower: quantile("0.25"), middle: quantile("0.5"),
      upper: quantile("0.75"), high: quantile("0.95"),
      normal: number(model?.normal),
    };
  });
  const drawn = points.flatMap((point) => [point.sell, point.buy, point.mark, point.low, point.high, point.normal])
    .filter((value) => value !== null);
  if (!drawn.length) return null;
  const [low, high] = [Math.min(...drawn), Math.max(...drawn)];
  const room = high > low ? (high - low) * 0.08 : Math.max(Math.abs(high) * 0.05, 0.5);
  return {
    points, low: low - room, high: high + room,
    ranged: points.some((point) => point.low !== null && point.high !== null),
    normal: points.some((point) => point.normal !== null),
  };
}

// Round values for an axis from `low` to `high`: the finest step of 1, 2 or 5 times a power
// of ten that gives no more than `count` and one of them.
export function axisTicks(low, high, count = 4) {
  if (!Number.isFinite(low) || !Number.isFinite(high) || high <= low) return [];
  const power = 10 ** Math.floor(Math.log10((high - low) / count));
  for (const times of [1, 2, 5, 10, 20, 50, 100]) {
    const step = times * power;
    const first = Math.ceil(low / step - 1e-9);
    const last = Math.floor(high / step + 1e-9);
    if (last - first + 1 <= count + 1) {
      const ticks = [];
      for (let index = first; index <= last; index += 1) ticks.push(Number((index * step).toFixed(10)));
      return ticks;
    }
  }
  return [];
}

