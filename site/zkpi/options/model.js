// What the options page works out from what it is given, kept apart from the screen so it
// can be tested on its own (node --test site/test). Nothing here reaches the network, and
// every figure it returns is one it was handed or one the settlement rule gives from those.
//
// An option here is a slope of the contract program: two levels on an index summed over a
// window's epochs, and a unit of exactly 1.00 test USDC that is split between its high side
// and its low side by where the sum falls between the levels. A call struck at K is the high
// side of the slope from K up to its cap. A put struck at K is the low side of the slope
// from its floor up to K. Whoever takes the other side writes the option.

import { checkEntry, inFull, millionths, shown } from "../model.js";

// what one unit holds, in the token's smallest unit, and one as a price
const ONE = 1_000_000n;
// one as a fee: a fee is in hundredths of a percent of the unit
const BPS = 10_000n;
// the fee on entering a slope is no more than one part in this many of what the taker pays
const FEE_PART = 10n;
const MOST_UNITS = 1_000_000_000n;
// the most legs one request for a quote may have: a call and a put taken together
export const MOST_LEGS = 2;

export const LOW = 0;
export const HIGH = 1;

function up(a, b) {
  return (a + b - 1n) / b;
}

// The settlement rule itself (`program/core/src/kpi.rs`, `slope`): what `units` of the slope
// from `low` to `high` pay at `value`. The high side's part is rounded down to the token's
// smallest unit, and the low side has the rest, so the two always make exactly 1.00 a unit.
// Every number is a whole number: the levels and the value in millionths of the index's
// unit, the parts in the token's smallest unit. The page draws its chart with this, says
// what an entry can pay with this, and so shows nothing the chain would not pay.
export function slopeSplit(units, value, low, high) {
  const [count, at, from, to] = [BigInt(units), BigInt(value), BigInt(low), BigInt(high)];
  if (count <= 0n || count > MOST_UNITS) throw new Error("the units are nothing or beyond the limit");
  if (from < 0n || from >= to) throw new Error("a slope's levels rise from a low that is not below nothing");
  if (at < 0n) throw new Error("a value is never negative");
  const total = count * ONE;
  const held = at < from ? from : at > to ? to : at;
  const toHigh = total * (held - from) / (to - from);
  return { high: toHigh, low: total - toHigh };
}

// The money of an entry of `units` at `price` into a slope (`enter_as` in the same file):
// what the taker pays into the escrow, what the maker locks there beside it, and the fee the
// taker pays on top. The fee is the lower of the fee on the unit and a tenth of what the
// taker pays, each rounded up. `price` is in millionths of the unit and `feeBps` in
// hundredths of a percent.
export function slopeEntry(units, price, feeBps) {
  const [count, each, fee] = [BigInt(units), BigInt(price), BigInt(feeBps)];
  if (count <= 0n || count > MOST_UNITS) throw new Error("the units are nothing or beyond the limit");
  if (each <= 0n || each >= ONE) throw new Error("a price is above nothing and below one");
  if (fee < 0n || fee > 1_000n) throw new Error("the fee is beyond the limit");
  const total = count * ONE;
  const taker = count * each;
  const ofUnit = up(total * fee, BPS);
  const aTenth = up(taker, FEE_PART);
  return { taker, maker: total - taker, fee: ofUnit < aTenth ? ofUnit : aTenth };
}

// Which option a slope is, by its number on the chain: a chain's contracts are numbered two
// a strike, the call and then the put.
export function optionOf(number) {
  if (!Number.isInteger(number) || number < 0 || number > 255) throw new Error(`not a contract's number: ${number}`);
  return number % 2 === 0 ? "call" : "put";
}

// The side of its slope that is the option: the high side for a call, the low for a put.
export function optionSide(option) {
  if (option === "call") return HIGH;
  if (option === "put") return LOW;
  throw new Error(`not an option: ${option}`);
}

// What taking a side of an option's slope does: buys the option, or writes it.
export function takes(option, side) {
  if (side !== LOW && side !== HIGH) throw new Error(`not a side of an option: ${side}`);
  return side === optionSide(option) ? "buy" : "write";
}

// A sum of a window's observations as a mean an epoch, in millionths, rounded down. A
// chain's strikes, caps and floors are each a mean times the epochs, so theirs is exact.
export function meanOf(sum, epochs) {
  if (!Number.isInteger(epochs) || epochs < 1) throw new Error("a window has an epoch at least");
  return millionths(sum) / BigInt(epochs);
}

// A level as the page writes it: its mean an epoch in full, with nothing rounded. Throws for
// a level that is not a mean times the epochs, which no chain's level is.
export function levelText(sum, epochs) {
  const whole = millionths(sum);
  if (whole % BigInt(epochs) !== 0n) throw new Error("the level is not a mean times the window's epochs");
  return inFull(whole / BigInt(epochs));
}

// What an option is, in the page's plain name for it: "call, capped at X" or "put, floored
// at X", with X as a mean an epoch.
export function capWords(option, levels, epochs) {
  const [low, high] = levels;
  return option === "call"
    ? `call, capped at ${levelText(high, epochs)}`
    : `put, floored at ${levelText(low, epochs)}`;
}

// When an option pays, in a sentence: the two ends of its slope in the buyer's terms.
export function paysWhen(option, levels, epochs, unit) {
  const [low, high] = levels.map((level) => `${levelText(level, epochs)} ${unit}`.trim());
  return option === "call"
    ? `It pays nothing if the mean is at or below ${low}, the whole 1.00 a unit at or above ${high}, and in between in proportion.`
    : `It pays nothing if the mean is at or above ${high}, the whole 1.00 a unit at or below ${low}, and in between in proportion.`;
}

// What whoever writes an option receives, in a sentence: the rest of each unit, so the two
// ends of the slope the other way round.
export function writerReceives(option, levels, epochs, unit) {
  const [low, high] = levels.map((level) => `${levelText(level, epochs)} ${unit}`.trim());
  return option === "call"
    ? `You receive the whole 1.00 a unit if the mean is at or below ${low}, nothing at or above ${high}, and in between in proportion.`
    : `You receive the whole 1.00 a unit if the mean is at or above ${high}, nothing at or below ${low}, and in between in proportion.`;
}

// What a leg is paid and when, in a sentence, for whoever holds it: the option's own pay for
// its buyer, and the rest of each unit for its writer.
export function legPays(leg, epochs, unit) {
  return leg.take === "buy"
    ? paysWhen(leg.option, leg.levels, epochs, unit)
    : writerReceives(leg.option, leg.levels, epochs, unit);
}

// The chain the page draws for one expiry: a row a strike, lowest first, each with its call
// and its put. `chain` is the published file's (`data/options.json`): the strikes and each
// contract's number and levels. `live` is the quote service's answer to `options`, or null
// while it is down. A cell has the contract's address and state and what its two sides are
// offered at only where the chain holds that very contract: the same index, last epoch,
// number and levels. Anything else is shown with no price and nothing to press.
export function chainRows(chain, live) {
  if (!chain?.strikes) return [];
  const held = new Map();
  for (const row of live?.options ?? []) {
    if (row.index === chain.index && row.last_epoch === chain.last_epoch) held.set(row.number, row);
  }
  const same = (a, b) => a.length === b.length && a.every((level, at) => millionths(level) === millionths(b[at]));
  const cell = (made) => {
    const row = held.get(made.number);
    const on = row && row.kind === "slope" && same(row.levels, made.levels) ? row : null;
    const ask = (side) => on?.sides?.find((found) => found.side === side)?.ask ?? null;
    return {
      number: made.number, option: made.option, strike: made.strike, levels: made.levels,
      side: made.side, contract: on?.contract ?? null, state: on?.state ?? null,
      buy: on ? ask(made.side) : null, write: on ? ask(1 - made.side) : null,
    };
  };
  return chain.strikes.map((strike, position) => {
    const at = chain.options.filter((made) => made.position === position);
    const [call, put] = ["call", "put"].map((option) => at.find((made) => made.option === option));
    return { position, strike, call: call ? cell(call) : null, put: put ? cell(put) : null };
  });
}

// Where a chain stands, in the words of its badge. A card that is not approved is proposed
// whatever the chain holds.
export function chainStatus(entry, chain, live) {
  if (entry.status === "proposed") return "proposed, not listed";
  if (!chain?.strikes) return "strikes not set yet";
  if (!live) return "no price: the quote service is not running";
  const states = chainRows(chain, live).flatMap((row) => [row.call, row.put])
    .filter((cell) => cell?.contract).map((cell) => cell.state);
  if (states.length === 0) return "not listed yet";
  return ["open", "closed", "settled", "pays back"].find((state) => states.includes(state)) ?? states[0];
}

// Whether a cell's side can be put on the ticket: only a contract the chain holds open, of
// a card that is approved, on a side the house offers.
export function pickable(entry, cell, take) {
  return entry.status === "listed" && Boolean(cell?.contract) && cell.state === "open"
    && cell[take] !== null && cell[take] !== undefined;
}

// A leg of the ticket, from a cell of the chain and whether it is bought or written: the
// contract, its side by number, its levels, the price shown for one unit and the size.
export function legOf(cell, take, units) {
  const side = take === "buy" ? cell.side : 1 - cell.side;
  return {
    contract: cell.contract, number: cell.number, option: cell.option, take, side,
    strike: cell.strike, levels: cell.levels, price: cell[take], units,
  };
}

// The ticket's legs with one more picked. A leg on a contract and side already there takes
// its place. A third leg takes the place of the oldest: a request has two at most.
export function withLeg(legs, leg) {
  const others = legs.filter((held) => !(held.contract === leg.contract && held.side === leg.side));
  return [...others, leg].slice(-MOST_LEGS);
}

// What a leg receives at `value`, the window's sum in millionths: its side's part of the
// settlement rule's split, in the token's smallest unit.
export function legReceives(leg, value) {
  const [low, high] = leg.levels.map(millionths);
  const split = slopeSplit(leg.units, value, low, high);
  return leg.side === HIGH ? split.high : split.low;
}

// Every level of the legs, in rising order, each once: where what they pay together turns.
function turns(legs) {
  const seen = new Set(legs.flatMap((leg) => leg.levels.map(millionths)));
  return [...seen].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

// What the legs pay together across the window's sum, at each turn and a little beyond the
// first and the last: enough to draw it, since between two turns it runs in a straight line.
export function payoff(legs, epochs) {
  if (legs.length === 0) return [];
  const at = turns(legs);
  const margin = (at.at(-1) - at[0]) / 8n || 1n;
  const first = at[0] > margin ? at[0] - margin : 0n;
  const points = [...new Set([first, ...at, at.at(-1) + margin])];
  return points.map((sum) => ({
    sum, mean: sum / BigInt(epochs),
    receives: legs.reduce((total, leg) => total + legReceives(leg, sum), 0n),
  }));
}

// The ticket's figures, from the legs, the prices shown and the program's fee: what the
// taker pays into the escrow and the fee on top, what the escrow then holds, 1.00 for each
// unit, how much of that the house locks, and the most and the least the legs can pay back
// together. The least and the most are at a turn, since between turns the pay runs straight.
export function ticket(legs, feeBps) {
  if (legs.length === 0) return null;
  const sized = legs.every((leg) => Number.isInteger(leg.units) && leg.units >= 1 && leg.price !== null && leg.price !== undefined);
  if (!sized) return null;
  const entries = legs.map((leg) => slopeEntry(leg.units, millionths(leg.price), feeBps ?? 0));
  const sum = (pick) => entries.reduce((total, entry) => total + pick(entry), 0n);
  const paid = turns(legs).map((value) => legs.reduce((total, leg) => total + legReceives(leg, value), 0n));
  const [most, least] = [paid.reduce((a, b) => (a > b ? a : b)), paid.reduce((a, b) => (a < b ? a : b))];
  const pays = sum((entry) => entry.taker);
  return {
    pays, fee: feeBps === null || feeBps === undefined ? null : sum((entry) => entry.fee),
    locked: pays + sum((entry) => entry.maker), house: sum((entry) => entry.maker),
    most, least, worst: pays - least,
  };
}

// The chart of what the legs pay together, in a box of `width` by `height`: the line of the
// pay across the window's mean, the height of what the taker pays, and what the ends of
// both axes are. Nothing if there is no leg.
export function payoffChart(legs, epochs, width, height) {
  const figures = ticket(legs, null);
  if (!figures) return null;
  const points = payoff(legs, epochs);
  const [from, to] = [points[0].sum, points.at(-1).sum];
  // the chart is as tall as the most the legs can pay, or what they cost if that is more
  const top = figures.most > figures.pays ? figures.most : figures.pays;
  const x = (sum) => (Number(sum - from) / Number(to - from) * width).toFixed(1);
  const y = (amount) => (height - Number(amount) / Number(top) * height).toFixed(1);
  return {
    path: points.map((point, at) => `${at === 0 ? "M" : "L"}${x(point.sum)} ${y(point.receives)}`).join(" "),
    paysY: y(figures.pays),
    from: inFull(from / BigInt(epochs)), to: inFull(to / BigInt(epochs)),
    top: inFull(top), most: inFull(figures.most), least: inFull(figures.least), pays: inFull(figures.pays),
    turns: turns(legs).map((sum) => ({ x: x(sum), mean: inFull(sum / BigInt(epochs)) })),
  };
}

// A leg in a line of the ticket: what is bought or written, at which strike, for how much.
export function legWords(leg, epochs, unit) {
  const count = `${leg.units} unit${leg.units === 1 ? "" : "s"}`;
  const what = `${capWords(leg.option, leg.levels, epochs)}, struck at ${levelText(leg.strike, epochs)} ${unit}`.trim();
  return leg.take === "buy" ? `Buy ${count} of the ${what}` : `Write ${count} of the ${what}`;
}

// What a taker is told of a quote, in the page's own words, once every leg's transaction
// has been read (`checked`, from `checkLegs`). Each of the service's figures is held to what
// the transaction says and to the program's own rule for the fee, and the summary is made
// from the transaction and the settlement rule alone. `answers` are the service's rows, one
// a leg. Throws if a figure of the service's is not the transaction's.
export function quoteSummary(checked, answers, legs, feeBps, epochs, unit) {
  if (checked.length !== legs.length || answers.length !== legs.length) {
    throw new Error("there is not one entry for each leg asked for");
  }
  const lines = [];
  let [pays, fee] = [0n, 0n];
  legs.forEach((leg, at) => {
    const entry = slopeEntry(leg.units, millionths(leg.price), feeBps);
    const answer = answers[at];
    if (checked[at].pays !== entry.taker || millionths(answer.pays) !== entry.taker
      || millionths(answer.wins) !== checked[at].wins || millionths(answer.price) !== millionths(leg.price)) {
      throw new Error("the service's figures are not the ones in the transaction");
    }
    if (millionths(answer.fee) !== entry.fee) throw new Error("the fee is not the program's fee for this entry");
    pays += entry.taker;
    fee += entry.fee;
    const at_most = inFull(BigInt(leg.units) * ONE);
    lines.push(leg.take === "buy"
      ? `${legWords(leg, epochs, unit)}, for ${inFull(entry.taker)} test USDC and a fee of ${inFull(entry.fee)}. ${paysWhen(leg.option, leg.levels, epochs, unit)} At most ${at_most} test USDC.`
      : `${legWords(leg, epochs, unit)}: you lock ${inFull(entry.taker)} test USDC and pay a fee of ${inFull(entry.fee)}. ${writerReceives(leg.option, leg.levels, epochs, unit)} At most ${at_most} test USDC.`);
  });
  const figures = ticket(legs, feeBps);
  return {
    lines, pays: inFull(pays), fee: inFull(fee),
    most: `Most you can receive: ${inFull(figures.most)} test USDC.`,
    worst: `Most you can lose: ${inFull(figures.worst)} test USDC, plus the fee of ${inFull(fee)}.`,
  };
}

// Is each message the entry asked for by its leg, and nothing more? One message a leg, each
// read as the board reads an entry (`checkEntry`): only the service and the visitor sign,
// the service pays, there is Solana's check of the house's signature on a quote and the
// program's entry and no other instruction, and the quote is for this program, this maker,
// this visitor, this leg's contract, its side, the price shown and its size. Returns what
// each costs. Throws with the reason, and names the leg, if not.
export function checkLegs(messages, { me, relayer, program, maker, contracts }, legs) {
  if (messages.length !== legs.length || contracts.length !== legs.length) {
    throw new Error("there is not one entry for each leg asked for");
  }
  return legs.map((leg, at) => {
    try {
      return checkEntry(messages[at], {
        me, relayer, program, maker, contract: contracts[at],
        asked: { sideNumber: leg.side, units: leg.units, price: leg.price },
      });
    } catch (refused) {
      throw new Error(legs.length > 1 ? `leg ${at + 1}: ${refused.message}` : refused.message);
    }
  });
}

// What a stake on an option says on this page: which option, with its strike and its cap or
// floor as means an epoch, whether it was bought or written, and once the option has settled
// what the stake is paid. `stake` is the service's row, `epochs` the option's window and
// `unit` what its index is in. Throws for a stake whose levels are not means times the
// epochs, which the page then says in the board's words (`stakeLine`).
export function stakeWords(stake, epochs, unit) {
  const count = `${stake.units} unit${stake.units === 1 ? "" : "s"}`;
  const what = `${capWords(stake.option, stake.levels, epochs)}, struck at ${levelText(stake.strike, epochs)} ${unit}`.trim();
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

// How a card's price rule did on the index's history, in a sentence or two, from the
// figures the published file gives. Nothing where the history was too short to measure.
export function measuredLine(measured) {
  if (!measured) return null;
  return `Measured on ${shown(BigInt(measured.chains) * ONE, 0)} chains of epochs ${measured.epochs[0]} to ${measured.epochs[1]}: `
    + `the house's price rule has an error of ${measured.error}, where a half every time has ${measured.error_of_a_half}. Lower is better. `
    + `The window's sum landed among a chain's strikes in ${Math.round(measured.inside * 100)}% of them.`;
}

// The same for the chains of one expiry: those whose strikes are set as this one's are.
export function expiryLine(measured, weeks) {
  const row = measured?.by_expiry?.find((found) => found.weeks === weeks);
  if (!row) return null;
  return `For chains whose strikes are set ${row.lead_epochs} epochs before the last, as this one's are: `
    + `an error of ${row.error} on ${shown(BigInt(row.chains) * ONE, 0)} chains, and the sum among the strikes in ${Math.round(row.inside * 100)}% of them.`;
}

// The words the page explains, in one place. Each is true of this test as it is built.
export const GLOSSARY = {
  unit: "One unit of an option holds exactly 1.00 test USDC, locked when it is opened by the buyer and the writer together. At settlement it is split between them, and nobody is ever owed more.",
  call: "A call pays as the index's mean over the window rises above its strike: nothing at or below the strike, the whole 1.00 a unit at or above its cap, and in proportion in between.",
  put: "A put pays as the index's mean over the window falls below its strike: nothing at or above the strike, the whole 1.00 a unit at or below its floor, and in proportion in between.",
  cap: "An option here stops paying more at a set distance from its strike: a call at its cap and a put at its floor. That is what lets each unit be backed in full by 1.00.",
  write: "Writing an option is taking the other side of it. You lock most of the unit and receive whatever the option does not pay its buyer.",
  mean: "An option settles on the index summed over its seven epochs. The page writes that sum, and every strike, as a mean an epoch, which is the sum divided by seven.",
  proposed: "A card that is written and measured on history, and not approved. No chain of it is listed, and the house quotes no price for it.",
  legs: "Two options taken together, such as a call and a put at one strike. Each is a transaction of its own, sent one after the other, so the first can be entered where the second is refused.",
};
