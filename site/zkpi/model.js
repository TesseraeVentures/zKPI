// What the zKPI page works out from what it is given, kept apart from the screen so it can be
// tested on its own (node --test site/test). Nothing here reaches the network, and every
// figure it returns is one it was handed: a value measured from Solana, a setting of a card,
// or the chain's own state.

import { base58, decodeMessage, fromBase58 } from "../perps/wallet.js";

// The key's code and its encodings, for a page in a folder of its own (`options/`): it
// takes them from here, so that only this file says where the terminal's script is.
export { base58, base64, fromBase58, fromBase64, openWallet } from "../perps/wallet.js";
// The reading of a transaction's message, for the pages that check a prepared request
// (`strategies/`).
export { decodeMessage } from "../perps/wallet.js";

const ONE = 1_000_000n;
// Solana's own program that checks a signature, which checks the house's on a quote.
export const ED25519_PROGRAM = "Ed25519SigVerify111111111111111111111111111";
const QUOTE_TAG = "KPIQUOTE";
const QUOTE_LENGTH = 169;
const ENTER = 12;

function same(a, b) {
  return a.length === b.length && a.every((byte, at) => byte === b[at]);
}

// A decimal with up to six places, as a whole number of millionths. Throws on anything else:
// the page never guesses at a number.
export function millionths(text) {
  const match = /^(-?)(\d+)(?:\.(\d{1,6}))?$/.exec(String(text));
  if (!match) throw new Error(`not a number of up to six decimals: ${text}`);
  const value = BigInt(match[2]) * ONE + BigInt((match[3] ?? "").padEnd(6, "0"));
  return match[1] ? -value : value;
}

// Millionths as a decimal for a person: `places` after the point, rounded down, with the
// thousands apart.
export function shown(value, places = 2) {
  const whole = BigInt(value);
  const sign = whole < 0n ? "-" : "";
  const size = whole < 0n ? -whole : whole;
  const units = (size / ONE).toString().replace(/\B(?=(\d{3})+$)/g, ",");
  const rest = (size % ONE).toString().padStart(6, "0").slice(0, places);
  return places > 0 ? `${sign}${units}.${rest}` : `${sign}${units}`;
}

// Millionths in full for a sum someone pays or is paid: every place that is not a trailing
// nought, and two at least. Nothing is rounded.
export function inFull(value) {
  const [whole, rest] = shown(value, 6).split(".");
  return `${whole}.${rest.replace(/0+$/, "").padEnd(2, "0")}`;
}

// How many places a market's figures are shown to: a return in percent moves in its
// thousandths, an amount of SOL in whole units.
export function placesFor(unit) {
  return /percent/.test(unit) ? 3 : 2;
}

// Where an index sits inside its collar, from 0 at the floor to 1 at the cap.
export function inCollar(index, floor, cap) {
  const [value, low, high] = [millionths(index), millionths(floor), millionths(cap)];
  if (high <= low) return 0;
  const place = Number(value - low) / Number(high - low);
  return Math.min(1, Math.max(0, place));
}

// The points of a market's history as a line in a box of `width` by `height`: the index of
// each epoch, oldest first. An epoch with no index is left out. Returns the path and the
// lowest and highest index it covers.
export function historyLine(history, width, height) {
  const rows = history.filter((row) => row.index !== null && row.index !== undefined);
  if (rows.length < 2) return { path: "", low: null, high: null, epochs: rows.length };
  const values = rows.map((row) => Number(millionths(row.index)));
  const [low, high] = [Math.min(...values), Math.max(...values)];
  const span = high - low || 1;
  const step = width / (rows.length - 1);
  const path = values.map((value, at) => {
    const x = (at * step).toFixed(1);
    const y = (height - ((value - low) / span) * height).toFixed(1);
    return `${at === 0 ? "M" : "L"}${x} ${y}`;
  }).join(" ");
  return {
    path, epochs: rows.length,
    low: rows[values.indexOf(low)].index, high: rows[values.indexOf(high)].index,
    from: rows[0].epoch, to: rows[rows.length - 1].epoch,
  };
}

// A perp's mark on devnet, as the perps relayer's rows give it, for a person. Nothing if the
// market is not listed there or has no mark yet.
export function markOf(rows, market, places) {
  const row = rows.find((found) => found.market === market);
  if (!row || row.mark === null || row.mark === undefined) return null;
  return shown(BigInt(row.mark), places);
}

// Where an observation was read, in words.
export function sourceWords(source) {
  if (source === "chain") return "Solana, by the reader";
  if (source === "trillium") return "Trillium's history";
  return "nothing yet";
}

// How long from `now` to `moment`, both in seconds since 1970, in the two largest units that
// matter. Nothing once the moment has passed.
export function timeLeft(moment, now) {
  let left = Math.floor(moment - now);
  if (!(left > 0)) return null;
  const parts = [];
  for (const [name, seconds] of [["day", 86_400], ["hour", 3_600], ["minute", 60]]) {
    const count = Math.floor(left / seconds);
    left -= count * seconds;
    if (count > 0 || (name === "minute" && parts.length === 0)) {
      parts.push(`${count} ${name}${count === 1 ? "" : "s"}`);
    }
    if (parts.length === 2) break;
  }
  return parts.join(" ");
}

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

// When a contract's last observation is expected, for the notice bar: the day and the hour in
// UTC and how long that is from `now`. Both are seconds since 1970.
export function settleLine(moment, now) {
  const when = new Date(moment * 1000);
  const hour = `${String(when.getUTCHours()).padStart(2, "0")}:${String(when.getUTCMinutes()).padStart(2, "0")}`;
  const day = `${DAYS[when.getUTCDay()]} ${when.getUTCDate()} ${MONTHS[when.getUTCMonth()]} ${hour} UTC`;
  let left = Math.floor(moment - now);
  if (!(left > 0)) return `Settling since ${day}`;
  const parts = [];
  for (const [letter, seconds] of [["d", 86_400], ["h", 3_600], ["m", 60]]) {
    parts.push(`${Math.floor(left / seconds)}${letter}`);
    left %= seconds;
  }
  return `Settles ${day} · ${parts.join(" ")}`;
}

// The sides of a contract by its kind, in the chain's order: a side's number is how many of
// the contract's levels the value reaches. An over and under has NO and YES, and a range of
// three has LOW, MID and HIGH.
export const SIDES = { over_under: ["no", "yes"], range: ["low", "mid", "high"] };
const SIDE_NUMBER = { no: 0, yes: 1, low: 0, mid: 1, high: 2 };

// A side's name as the page writes it.
export function sideLabel(name) {
  if (!(name in SIDE_NUMBER)) throw new Error(`not a side: ${name}`);
  return name.toUpperCase();
}

// A side's number on the chain, from its name.
export function sideNumber(name) {
  if (!(name in SIDE_NUMBER)) throw new Error(`not a side: ${name}`);
  return SIDE_NUMBER[name];
}

// The words for what a contract sums, by what its index measures. `sums` is the index's own
// title, for a measure the page has no words of its own for. `noun` is what the sum is called,
// `plural` whether that noun takes a plural verb, `unit` what it is in, and the two questions
// are the over and under's and the range's.
export function wording(measure, sums) {
  if (measure === "burn") {
    return {
      noun: "the burn", plural: false, unit: "SOL",
      over: (level, epochs) => `Will Solana burn ${level} SOL or more over ${epochs}?`,
      range: (epochs) => `How much SOL will Solana burn over ${epochs}?`,
    };
  }
  if (measure === "tips") {
    return {
      noun: "the tips", plural: true, unit: "SOL",
      over: (level, epochs) => `Will Jito tips come to ${level} SOL or more over ${epochs}?`,
      range: (epochs) => `How much SOL will Jito tips come to over ${epochs}?`,
    };
  }
  if (measure === "apy") {
    // the level is a sum of one rate an epoch: the mean is said beside it, rounded down
    return {
      noun: "the summed staking return", plural: false, unit: "percent",
      over: (level, epochs, mean) => `Will Solana's staking return, summed over ${epochs}, come to ${level} percent or more? That is a mean of ${mean} percent a year, rounded down.`,
      range: (epochs) => `What will Solana's staking return, summed over ${epochs}, come to?`,
    };
  }
  if (measure === "raydium_usdc") {
    return {
      noun: "Raydium's treasury USDC", plural: false, unit: "USDC",
      over: (level, epochs) => `Will Raydium's treasury receive ${level} USDC or more over ${epochs}?`,
      range: (epochs) => `How much USDC will Raydium's treasury receive over ${epochs}?`,
    };
  }
  if (measure === "jupiter_jup") {
    return {
      noun: "Jupiter's JUP buyback", plural: false, unit: "JUP",
      over: (level, epochs) => `Will Jupiter buy back ${level} JUP or more over ${epochs}?`,
      range: (epochs) => `How much JUP will Jupiter buy back over ${epochs}?`,
    };
  }
  const title = sums?.title ?? "the index";
  const unit = sums?.unit ?? "";
  return {
    noun: "the sum", plural: false, unit,
    over: (level, epochs) => `Will ${title}, summed over ${epochs}, come to ${level} ${unit} or more?`.replace("  ", " "),
    range: (epochs) => `What will ${title}, summed over ${epochs}, come to?`,
  };
}

// A contract's kind: what its row says, or by how many levels it has.
export function kindOf(contract) {
  if (contract.kind === "range" || contract.kind === "over_under") return contract.kind;
  return (contract.levels?.length ?? 1) > 1 ? "range" : "over_under";
}

// A contract's levels as decimals, lowest first, or nothing while they are not set. A row
// written before a range existed has its one level under `level`.
export function levelsOf(contract) {
  if (Array.isArray(contract.levels) && contract.levels.length > 0) return contract.levels;
  if (contract.level !== null && contract.level !== undefined) return [contract.level];
  return null;
}

// The question a contract asks, in plain words. Each level is written in full: it is the
// figure the chain compares the sum with. `words` is `wording` of what the contract sums.
export function question(contract, words = wording("burn")) {
  const epochs = `epochs ${contract.first_epoch} to ${contract.last_epoch}`;
  const levels = levelsOf(contract);
  const range = kindOf(contract) === "range";
  if (levels === null) return `The ${range ? "levels" : "level"} for ${epochs} ${range ? "are" : "is"} not set yet.`;
  if (range) return words.range(epochs);
  const level = millionths(levels[0]);
  const count = BigInt(contract.last_epoch - contract.first_epoch + 1);
  return words.over(shown(level, 6), epochs, shown(level / count, 3));
}

// What a side of a contract is, in words: where the sum must fall for it to be paid. The
// levels are written in full.
export function sideBounds(contract, name, words = wording("burn")) {
  const levels = levelsOf(contract);
  if (levels === null) return null;
  const at = (level) => `${shown(millionths(level), 6)} ${words.unit}`.trim();
  if (kindOf(contract) === "range") {
    return {
      low: `Below ${at(levels[0])}`,
      mid: `${at(levels[0])} or more, and below ${at(levels[1])}`,
      high: `${at(levels[1])} or more`,
    }[name] ?? null;
  }
  return { yes: `${at(levels[0])} or more`, no: `Below ${at(levels[0])}` }[name] ?? null;
}

// A contract's sides as the page draws them, in the order it draws them: YES then NO for an
// over and under, and LOW, MID, HIGH for a range. Each has its name, its label, what the
// house offers it at (null for no offer, and for a contract no service has priced) and its
// bounds in words. The service gives a side's ask under `sides` by its number, and an over
// and under's also under `asks`, which is where a service built before a range has them.
export function sidesOf(contract, words = wording("burn")) {
  const kind = kindOf(contract);
  const order = kind === "range" ? SIDES.range : ["yes", "no"];
  return order.map((name) => {
    const given = (contract.sides ?? []).find((side) => side.name === name);
    const ask = given ? given.ask : contract.asks?.[name];
    return { name, label: sideLabel(name), ask: ask ?? null, bounds: sideBounds(contract, name, words) };
  });
}

// What the house offers a side at, or null.
export function askOf(contract, name) {
  return sidesOf(contract).find((side) => side.name === name)?.ask ?? null;
}

// The words for what a contract card sums. `entry` is the card as the published file gives
// it, or nothing for a contract the file does not name.
export function wordsFor(entry) {
  return entry ? wording(entry.card.measure, entry.sums) : wording(null, null);
}

// The contracts the board shows, each as `{ row, entry, proposed }`: `row` is the contract,
// `entry` its card in the published file (`data`), if the file names it, and `proposed`
// whether that card is not approved. `live` is the quote service's answer, or null while it
// is down.
//   - The chain's contracts come first, as the service reads them.
//   - While the service is down, the contracts the file names of each approved card stand in
//     for them, with their levels and times and no state and no price.
//   - A proposed card's contracts are always the file's, since nothing lists them. One the
//     chain holds all the same is shown once, as the chain has it, and still as proposed.
export function shownContracts(data, live) {
  const entries = data?.contracts ?? [];
  const out = [];
  const held = new Set();
  for (const row of live?.contracts ?? []) {
    if (!row.card && row.open_units === 0 && (row.state === "pays back" || row.state === "settled")) {
      continue;
    }
    const entry = entries.find((found) => found.card.id === row.card) ?? null;
    held.add(`${row.card}/${row.last_epoch}`);
    out.push({ row, entry, proposed: entry?.status === "proposed" });
  }
  for (const entry of entries) {
    const proposed = entry.status === "proposed";
    if (!proposed && live) continue;
    for (const named of entry.contracts) {
      if (held.has(`${named.card}/${named.last_epoch}`)) continue;
      out.push({
        row: { ...named, kind: entry.kind, contract: null, state: null, asks: null, sides: null },
        entry, proposed,
      });
    }
  }
  return out;
}

// Whether the board draws a ticket for a contract: its sides to press, a size and the button
// that asks for a quote. Only for a contract the chain holds open, of a card that is approved.
export function enterable({ row, proposed }) {
  return !proposed && row.state === "open" && Boolean(row.contract);
}

// Contracts in groups by when they settle, soonest first. A contract with no such moment, one
// the published file no longer names, is in a last group of its own. Each `item` has `row`,
// the contract. The order inside a group is the order given.
export function bySettlement(items) {
  const groups = new Map();
  for (const item of items) {
    const key = item.row.settles_on ?? null;
    if (!groups.has(key)) groups.set(key, []);
    groups.get(key).push(item);
  }
  return [...groups.entries()]
    .sort(([a], [b]) => (a === null) - (b === null) || a - b)
    .map(([settles_on, held]) => ({ settles_on, items: held }));
}

// How a card's price rule did on the index's history, in a sentence or two, from the figures
// the published file gives. Nothing where the history was too short to measure.
export function measuredLine(measured, sides) {
  if (!measured) return null;
  const share = (value) => `${Math.round(value * 100)}%`;
  const paid = sides.map((name, at) => `${sideLabel(name)} in ${share(measured.shares[at])}`);
  return `Measured on ${measured.windows} windows of epochs ${measured.epochs[0]} to ${measured.epochs[1]}: `
    + `the house's price rule scores ${measured.brier}, where even odds score ${measured.brier_of_even_odds}. Lower is better. `
    + `Paid: ${paid.join(", ")}.`;
}

// What `units` at `price` a unit cost and pay, before the fee, for the ticket's rows. Null
// for a size that is not a whole number of units, one at least.
export function ticketRows(price, units) {
  if (!Number.isInteger(units) || units < 1 || price === null || price === undefined) return null;
  const [each, count] = [millionths(price), BigInt(units)];
  return {
    pays: inFull(count * each), receives: inFull(count * ONE), profit: inFull(count * (ONE - each)),
  };
}

// The words the page explains, in one place. Each is true of this test as it is built.
export const GLOSSARY = {
  collar: "A floor and a cap on the index. Neither the index nor a price ever leaves them, so the most either side can lose on a perp is known in advance.",
  average: "The index is a moving average of one observation an epoch, which weights the newest epochs most. One unusual epoch cannot move it far.",
  mark: "The price the perp's positions are valued at on devnet. It follows the index and is held inside the collar.",
  observation: "What was measured for one epoch of Solana, from the readings the card names.",
  unit: "One unit pays 1.00 test USDC to the side that is right when the contract settles, and nothing to the other.",
  window: "After an observation is posted it can be replaced for a time, the challenge window. It becomes final only once that has passed, and nothing is paid before.",
  range: "A contract with two levels and three sides: LOW below the lower level, MID from the lower up to the upper, HIGH at or above the upper. One side is paid.",
  proposed: "A card that is written and measured on history, and not approved. No contract of it is listed, and the house quotes no price for it.",
};

// A moment as a date and time in UTC, to the minute.
export function utc(moment) {
  return `${new Date(moment * 1000).toISOString().slice(0, 16).replace("T", " ")} UTC`;
}

// What a contract's row says of where it stands, in a sentence. `contract` is the service's
// row, `now` the time in seconds since 1970, and `words` the wording of what it sums.
export function contractLine(contract, now, words = wording("burn")) {
  const sum = `${contract.sum} ${words.unit}`.trim();
  if (contract.state === "settled") {
    const noun = words.noun.charAt(0).toUpperCase() + words.noun.slice(1);
    return `Settled. ${noun} over its epochs came to ${sum}, so ${sideLabel(contract.outcome)} was paid.`;
  }
  if (contract.state === "pays back") {
    return "Not settled in time. Each side is paid back what it put in.";
  }
  const counted = `${contract.counted} of ${contract.last_epoch - contract.first_epoch + 1} epochs counted, ${sum} so far.`;
  if (contract.state === "closed") return `Entries have stopped. ${counted}`;
  const left = contract.closes_at ? timeLeft(contract.closes_at, now) : null;
  return `${left ? `Entries stop in about ${left}.` : "Open."} ${counted}`;
}

// What a stake's row says. A stake on an option says which option, whether it was bought or
// written, and once the option has settled what the stake is paid: its part of each unit.
export function stakeLine(stake) {
  if (stake.kind === "slope") {
    const count = `${stake.units} unit${stake.units === 1 ? "" : "s"}`;
    const what = `${stake.option} struck at a sum of ${inFull(millionths(stake.strike))}`;
    const held = stake.takes === "write"
      ? `${count} of the ${what}, written, with ${inFull(millionths(stake.paid))} test USDC locked`
      : `${count} of the ${what}, bought for ${inFull(millionths(stake.paid))} test USDC`;
    const then = {
      open: "It is paid its part of each unit when the option settles.",
      settled: stake.receives === null || stake.receives === undefined
        ? "It has settled." : `It has settled, and is paid ${inFull(millionths(stake.receives))} test USDC, by anyone's transaction.`,
      "pays back": "The option did not settle. It is paid back.",
    }[stake.state] ?? "";
    return `${held}. ${then}`.trim();
  }
  const held = `${stake.units} unit${stake.units === 1 ? "" : "s"} of ${sideLabel(stake.side)}, for ${stake.paid} test USDC`;
  const then = {
    open: "It is paid when the contract settles.",
    won: "It won. It is paid 1.00 a unit, by anyone's transaction.",
    lost: "It lost.",
    "pays back": "The contract did not settle. It is paid back.",
  }[stake.state] ?? "";
  return `${held}. ${then}`.trim();
}

function u64(bytes, at) {
  return new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getBigUint64(at, true);
}

// A quote as the house's key signed it, from its bytes.
export function readQuote(bytes) {
  if (bytes.length !== QUOTE_LENGTH || new TextDecoder().decode(bytes.slice(0, 8)) !== QUOTE_TAG) {
    throw new Error("what the house signed is not a quote");
  }
  return {
    program: bytes.slice(8, 40), maker: bytes.slice(40, 72), taker: bytes.slice(72, 104),
    contract: bytes.slice(104, 136), side: bytes[136], units: u64(bytes, 137),
    price: u64(bytes, 145), lastSlot: u64(bytes, 153), id: u64(bytes, 161),
  };
}

// Is this message the entry the visitor asked for, and nothing more? The service makes the
// message, so the page checks it before the key signs:
//   - only the service and the visitor sign, and the service pays;
//   - it holds two instructions and no other: Solana's own check of the house's signature on
//     a quote, and the program's `Enter`;
//   - the quote is for this program, this maker, this visitor and this contract, on the side
//     asked for, at the price shown, for at least the units asked;
//   - `Enter` takes exactly that quote, for exactly the units asked, with the visitor as the
//     taker and the service paying the rent.
// So the signature can do the one thing asked and no other. `asked` has `side` (the side's
// name: "yes" or "no" of an over and under, "low", "mid" or "high" of a range), `units` and
// `price` (a decimal, as shown). The quote names its side by number, and a range's three
// sides are three numbers, so a quote for another side of the same range is refused as one
// for the other side of an over and under is. An option is a slope, whose two sides are 0,
// its low side, and 1, its high side: for one, `asked` has `sideNumber` in place of `side`,
// since "high" is the third side of a range and the second of a slope. Returns the quote and
// what it costs. Throws with the reason if not.
export function checkEntry(bytes, { me, relayer, program, maker, contract, asked }) {
  const message = decodeMessage(bytes);
  const index = (address) => message.keys.findIndex((key) => same(key, address));
  const [mine, theirs] = [index(me), index(relayer)];
  if (theirs !== 0) throw new Error("the service is not the one paying");
  if (message.header.signers !== 2 || mine !== 1) {
    throw new Error("someone other than you and the service would sign");
  }
  if (message.instructions.length !== 2) {
    throw new Error("it does not hold exactly the check of a quote and the entry");
  }
  const [check, entry] = message.instructions;
  if (!same(message.keys[check.program], fromBase58(ED25519_PROGRAM))) {
    throw new Error("its first instruction is not Solana's check of a signature");
  }
  if (!same(message.keys[entry.program], program)) {
    throw new Error("it calls a program you did not ask for");
  }
  // one signature, with its key, itself and its message inside the instruction
  const data = check.data;
  const word = (at) => data[at] | (data[at + 1] << 8);
  const usual = data.length === 112 + QUOTE_LENGTH && data[0] === 1 && word(2) === 48
    && word(4) === 0xffff && word(6) === 16 && word(8) === 0xffff && word(10) === 112
    && word(12) === QUOTE_LENGTH && word(14) === 0xffff;
  if (!usual) throw new Error("the check is not of one signature on one quote");
  const quote = readQuote(data.slice(112));
  const numbered = asked.sideNumber !== undefined && asked.sideNumber !== null;
  if (numbered && !(asked.sideNumber === 0 || asked.sideNumber === 1)) {
    throw new Error("not a side of an option");
  }
  const side = numbered ? asked.sideNumber : sideNumber(asked.side);
  const [units, price] = [BigInt(asked.units), millionths(asked.price)];
  if (!same(quote.program, program) || !same(quote.maker, maker)) {
    throw new Error("the quote is not this program's and this maker's");
  }
  if (!same(quote.taker, me)) throw new Error("the quote is for someone else");
  if (!same(quote.contract, contract)) throw new Error("the quote is for another contract");
  if (quote.side !== side) throw new Error("the quote is for another side");
  if (quote.price !== price) throw new Error("the quote's price is not the one shown");
  if (units < 1n || quote.units < units) throw new Error("the quote is for fewer units");

  const sent = entry.data;
  if (sent.length !== 42 || sent[0] !== ENTER) throw new Error("its second instruction is not an entry");
  const matches = u64(sent, 1) === units && sent[9] === quote.side && u64(sent, 10) === quote.units
    && u64(sent, 18) === quote.price && u64(sent, 26) === quote.lastSlot && u64(sent, 34) === quote.id;
  if (!matches) throw new Error("the entry is not for the quote the house signed");
  const [taker, rent, , named] = entry.accounts;
  if (taker !== mine || rent !== theirs) {
    throw new Error("the entry is not yours, or the service is not paying its rent");
  }
  if (!same(message.keys[named], contract)) throw new Error("the entry is into another contract");
  return {
    quote: { ...quote, id: quote.id.toString(), lastSlot: Number(quote.lastSlot) },
    // the price a unit, for each unit: what leaves the visitor's tokens for the escrow
    pays: units * price,
    wins: units * ONE,
    maker: base58(quote.maker),
  };
}

// When a side is paid, as the end of a sentence that begins "You receive ...": the condition
// on the sum, with a range's levels written in full.
export function paidWhen(contract, name, words = wording("burn")) {
  if (kindOf(contract) !== "range") {
    return `${name === "yes" ? "if" : "unless"} ${words.noun} ${words.plural ? "reach" : "reaches"} the level`;
  }
  const bounds = sideBounds(contract, name, words);
  if (bounds === null) throw new Error("the contract's levels are not set");
  return `if ${words.noun} ${words.plural ? "come" : "comes"} to ${bounds.charAt(0).toLowerCase()}${bounds.slice(1)}`;
}

// The page's own words for what a quote would do, from what `checkEntry` returned and the
// service's answer: what is bought and for how much, what it pays and when, and the most
// that can be lost. `when` is `paidWhen` of the contract and the side. Throws if the
// service's figures are not the message's.
export function quoteLines(checked, answer, units, side, when = paidWhen({}, side)) {
  if (millionths(answer.pays) !== checked.pays || millionths(answer.wins) !== checked.wins) {
    throw new Error("the service's figures are not the ones in the transaction");
  }
  const pays = inFull(checked.pays);
  return {
    price: answer.price,
    lines: [
      `You buy ${units} ${sideLabel(side)} for ${pays} test USDC, and pay a fee of ${inFull(millionths(answer.fee))}.`,
      `You receive ${inFull(checked.wins)} test USDC ${when}. Otherwise you receive nothing.`,
    ],
    worst: `Most you can lose: ${pays} test USDC, plus the fee.`,
  };
}
