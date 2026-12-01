// What the Strategies page works out from what it is given, kept apart from the screen so it
// can be tested on its own (node --test site/test). Nothing here reaches the network, and
// every figure it returns is one it was handed: a vault's state as the chain holds it, or an
// index's unit from the published file.
//
// Money is raw test USDC, a millionth of one. A number of shares is counted the same way: a
// vault's first settlement mints a million shares for one test USDC, and the page writes
// that as one share. A size is in thousandths of a lot, signed from the vault's side, and an
// index in millionths of its own unit.

import { decodeMessage, fromBase58, inFull, shown, timeLeft, utc } from "../model.js";

// The key's code and its encodings, from the board's model, which alone says where the
// terminal's script is.
export { base58, base64, fromBase58, fromBase64, inFull, openWallet, shown, timeLeft, utc } from "../model.js";

// The token program every vault's test USDC is a token of.
export const TOKEN_PROGRAM = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const SYSTEM_PROGRAM = new Uint8Array(32);
const ONE = 1_000_000n;
// One settlement pays out at most the vault's value over this.
export const GATE = 4n;

function same(a, b) {
  return a.length === b.length && a.every((byte, at) => byte === b[at]);
}

// A whole number the chain counts in, from what a service's answer gives: a number that is
// one exactly, or nothing.
export function whole(value) {
  return Number.isSafeInteger(value) ? BigInt(value) : null;
}

// Money for a person: two places, rounded down, or a dash where it is not known.
export function money(raw) {
  const value = typeof raw === "bigint" ? raw : whole(raw);
  return value === null ? "–" : shown(value, 2);
}

// A number of shares for a person, in full: a million of the chain's are one.
export function sharesText(raw) {
  const value = typeof raw === "bigint" ? raw : whole(raw);
  return value === null ? "–" : inFull(value);
}

// A number of shares as a person types one: its six places with no thousands apart, so that
// what the page writes into a field is what `typedShares` reads back.
export function plainShares(raw) {
  const value = whole(raw);
  if (value === null || value < 0n) return "";
  const rest = (value % ONE).toString().padStart(6, "0").replace(/0+$/, "");
  return rest ? `${value / ONE}.${rest}` : `${value / ONE}`;
}

// A size in lots, with its three places and no sign.
export function lotsText(thousandths) {
  const value = whole(thousandths);
  if (value === null) return "–";
  const size = value < 0n ? -value : value;
  return `${size / 1000n}.${(size % 1000n).toString().padStart(3, "0")}`;
}

// What a vault holds in a market, in words.
export function positionWords(thousandths) {
  if (!Number.isSafeInteger(thousandths)) return "not known";
  if (thousandths === 0) return "nothing";
  return `${thousandths < 0 ? "short" : "long"} ${lotsText(thousandths)} lots`;
}

// An index for a person, in its own unit's places: a return in percent moves in its
// thousandths, an amount in whole units.
export function indexText(index, unit) {
  const value = whole(index);
  if (value === null) return "–";
  return shown(value, /percent/.test(unit ?? "") ? 3 : 2);
}

// What one share was worth at the vault's last settlement, to six places. Nothing before a
// first settlement: a vault that has never settled has no such value.
export function perShare(vault) {
  const value = whole(vault.value_per_share);
  if (!(vault.settlements > 0) || value === null) return null;
  return shown(value, 6);
}

// A market's name: the one the platform's registry gives it, or its number in the program.
export function marketName(market) {
  return market.market ?? `market ${market.number} at ${market.days} days`;
}

function listed(names) {
  if (names.length <= 1) return names.join("");
  return `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;
}

// Each rule's own name and words. `markets` are the tickers it trades and `indices` what
// each of those measures, in words. A rule the page does not know has no words here: its
// vault is shown with what the chain holds, and nothing can be asked of it from this page.
const RULES = {
  "yield-lock": {
    name: "Validator Yield Lock",
    does: (markets) => `Short ${listed(markets)} for as many lots as the vault's value buys at 1x. The size follows the vault's value and the index each time the vault is rebalanced.`,
    loses: (indices) => `It loses when ${listed(indices)} rises, and gains when it falls.`,
  },
  basket: {
    name: "Equal-weight basket",
    does: (markets) => markets.length === 1
      ? `Long ${markets[0]} at 1x. The size is set again at each settlement.`
      : `Long ${listed(markets)} in equal parts, 1x in all. The parts are set equal again at each settlement, and drift with the indices between two.`,
    loses: (indices) => indices.length === 1
      ? `It loses when ${indices[0]} falls, and gains when it rises.`
      : `It loses when ${listed(indices)} fall, and gains when they rise.`,
  },
};

// What a market's index measures, in words, for a sentence: the title the published file
// gives it, or its ticker where the file does not name it.
function measured(market, titles) {
  const title = titles?.[market.market];
  return title ? `the index of ${title}` : `the index of ${marketName(market)}`;
}

// A vault's rule in words: its name, what it does and when it loses. `titles` is each
// market's title by its ticker, from the published file, or nothing. Null for a rule this
// page has no words for.
export function ruleWords(vault, titles = null) {
  const rule = RULES[vault.rule];
  if (!rule) return null;
  return {
    name: rule.name,
    does: rule.does(vault.markets.map(marketName)),
    loses: rule.loses(vault.markets.map((market) => measured(market, titles))),
  };
}

// When a vault next settles, in a sentence. `now` is the cluster's time, in seconds since
// 1970: a settlement epoch is counted on the cluster's clock and not on this browser's.
export function settlementLine(vault, now) {
  if (vault.unsettled > 0) {
    return `The last settlement dealt ${vault.unsettled} request${vault.unsettled === 1 ? "" : "s"} that the keeper has still to pay. The next settlement waits for that.`;
  }
  if (vault.due) return "A settlement is due. Anyone may send it, and the keeper does.";
  const left = timeLeft(vault.next_settlement, now);
  return `It may settle again from ${utc(vault.next_settlement)}${left ? `, in about ${left}` : ""}.`;
}

// How long a vault's settlement epoch is, in words.
export function periodWords(seconds) {
  if (seconds === 604_800) return "a week";
  if (seconds % 86_400 === 0) return `${seconds / 86_400} days`;
  if (seconds % 3_600 === 0) return `${seconds / 3_600} hours`;
  return `${seconds} seconds`;
}

// The most one settlement pays out of a vault worth `value`: a quarter, rounded down.
export function gateOf(value) {
  const worth = whole(value);
  return worth === null || worth < 0n ? null : worth / GATE;
}

// A sum a person typed, as raw money: up to six decimals, more than nothing. Null for
// anything else: the page never guesses at a number.
export function typedMoney(text) {
  const match = /^(\d{1,12})(?:\.(\d{1,6}))?$/.exec(String(text).trim());
  if (!match) return null;
  const value = BigInt(match[1]) * ONE + BigInt((match[2] ?? "").padEnd(6, "0"));
  return value > 0n ? Number(value) : null;
}

// A number of shares a person typed, as the chain counts them: the same six decimals. Null
// for anything that is not a number, and nothing for nothing, which takes a mark away.
export function typedShares(text) {
  const match = /^(\d{1,12})(?:\.(\d{1,6}))?$/.exec(String(text).trim());
  if (!match) return null;
  return Number(BigInt(match[1]) * ONE + BigInt((match[2] ?? "").padEnd(6, "0")));
}

// What an address holds in a vault, in sentences: its shares and what they are worth at the
// index now, the deposit that waits, and the shares marked to be paid out.
export function holdingLines(holding) {
  if (!holding) return ["You hold nothing in this vault."];
  const lines = [];
  if (holding.shares > 0) {
    const worth = holding.worth === null || holding.worth === undefined ? ""
      : `, worth ${money(holding.worth)} test USDC at the index now`;
    lines.push(`You hold ${sharesText(holding.shares)} shares${worth}.`);
  }
  if (holding.due) {
    // dealt and not yet paid: what waited can no longer be taken back or changed
    const dealt = [];
    if (holding.waiting > 0) dealt.push(`the ${money(holding.waiting)} test USDC of yours that waited to come in`);
    if (holding.asked > 0) dealt.push(`the ${sharesText(holding.asked)} shares you marked to be paid out`);
    lines.push(`The last settlement has dealt ${dealt.join(" and ")}. The keeper has still to pay it, and nothing more can be asked here until it has.`);
    return lines;
  }
  if (holding.waiting > 0) {
    lines.push(`${money(holding.waiting)} test USDC of yours waits to come in at the next settlement. Until then you can take it back.`);
  }
  if (holding.asked > 0) {
    lines.push(`${sharesText(holding.asked)} of your shares are marked to be paid out at the next settlement. They stay yours, and share in what the vault makes or loses, until then.`);
  }
  return lines.length > 0 ? lines : ["You hold nothing in this vault."];
}

// A whole number as the program reads one: eight bytes, low byte first.
function i64(value) {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigInt64(0, BigInt(value), true);
  return out;
}

// The data of the vault program's instruction for a request: what the depositor asked for
// and nothing else. `amount` is raw test USDC and `shares` a number of shares.
export function requestData(request) {
  if (request.kind === "deposit") {
    if (!Number.isSafeInteger(request.amount) || request.amount <= 0) throw new Error("a deposit is of more than nothing");
    return Uint8Array.from([2, ...i64(request.amount)]);
  }
  if (request.kind === "cancel") return Uint8Array.from([3]);
  if (request.kind === "withdraw") {
    if (!Number.isSafeInteger(request.shares) || request.shares < 0) throw new Error("a number of shares is nothing or more");
    return Uint8Array.from([4, ...i64(request.shares)]);
  }
  throw new Error("not a request this page makes");
}

// How many accounts each instruction names, as the program reads them.
const ACCOUNTS = { deposit: 7, cancel: 7, withdraw: 3 };

// Is this message the request the depositor made, and nothing more? The service makes the
// message, so the page checks it before the key signs:
//   - only the service and the depositor sign, and the service pays;
//   - it holds one instruction of the vault program: exactly the data the page would have
//     written for the request, with the depositor as its first account and the vault shown
//     as its second, and as many accounts as that instruction reads;
//   - a deposit names the token program where the program reads it, so the tokens that move
//     are moved by that program under the depositor's signature, into the vault's own
//     waiting account, which the vault program checks;
//   - a deposit may have one instruction before it and no other: the service sending the
//     depositor lamports, which is the rent of a first holding. A cancel and a withdrawal
//     have none.
// So the signature can do the one thing asked and no other. The vault program itself sends a
// cancelled deposit only to a token account its depositor holds, and marks only the
// depositor's own holding. Returns the request as the message has it, and the lamports the
// service sends. Throws with the reason if not.
export function checkRequest(bytes, { me, relayer, program, vault, request }) {
  const message = decodeMessage(bytes);
  const index = (address) => message.keys.findIndex((key) => same(key, address));
  const [mine, theirs] = [index(me), index(relayer)];
  if (theirs !== 0) throw new Error("the service is not the one paying");
  if (message.header.signers !== 2 || mine !== 1) {
    throw new Error("someone other than you and the service would sign");
  }
  if (same(me, relayer) || same(program, SYSTEM_PROGRAM)) throw new Error("the parties are not who they should be");
  const data = requestData(request);
  const wanted = request.kind === "deposit" ? [1, 2] : [1];
  if (!wanted.includes(message.instructions.length)) {
    throw new Error("it does not hold exactly the one request you made");
  }
  const asked = message.instructions.at(-1);
  if (!same(message.keys[asked.program], program)) throw new Error("it calls a program you did not ask for");
  if (!same(asked.data, data)) throw new Error("the request is not the one you made");
  if (asked.accounts.length !== ACCOUNTS[request.kind]) throw new Error("the request names accounts it should not");
  if (asked.accounts[0] !== mine) throw new Error("the request is not yours");
  if (!same(message.keys[asked.accounts[1]], vault)) throw new Error("the request is for another vault");
  // the service's key is the payer and nothing else: it is no account of the request
  if (asked.accounts.includes(theirs)) throw new Error("the service is named in the request");
  const token = fromBase58(TOKEN_PROGRAM);
  const names = (at, address) => same(message.keys[asked.accounts[at]], address);
  if (request.kind === "deposit" && !(names(5, token) && names(6, SYSTEM_PROGRAM))) {
    throw new Error("the deposit is not moved by the token program");
  }
  if (request.kind === "cancel" && !names(6, token)) {
    throw new Error("the deposit is not sent back by the token program");
  }
  let rent = 0n;
  if (message.instructions.length === 2) {
    const paid = message.instructions[0];
    const sent = paid.data;
    const transfer = same(message.keys[paid.program], SYSTEM_PROGRAM) && sent.length === 12
      && sent[0] === 2 && sent[1] === 0 && sent[2] === 0 && sent[3] === 0;
    if (!transfer || paid.accounts.length !== 2 || paid.accounts[0] !== theirs || paid.accounts[1] !== mine) {
      throw new Error("it does something that is not the service paying a holding's rent");
    }
    rent = new DataView(sent.buffer, sent.byteOffset, sent.byteLength).getBigUint64(4, true);
  }
  return {
    kind: request.kind,
    amount: request.kind === "deposit" ? BigInt(request.amount) : null,
    shares: request.kind === "withdraw" ? BigInt(request.shares) : null,
    rent,
  };
}

// The page's own words for what a checked request does, for the sheet a depositor confirms
// on. `checked` is what `checkRequest` returned, `vault` the vault's row and `holding` the
// depositor's holding in it, or nothing. Throws if the service's own figures are not the
// transaction's.
export function requestLines(checked, prepared, vault, holding) {
  const name = ruleWords(vault)?.name ?? `Vault ${vault.number}`;
  const period = periodWords(vault.period);
  if (checked.kind === "deposit") {
    if (whole(prepared.amount) !== checked.amount) throw new Error("the service's figures are not the ones in the transaction");
    const lines = [
      `You pay ${inFull(checked.amount)} test USDC into the waiting account of ${name}.`,
      "It is taken in at the next settlement, at the vault's value then, not at today's. Until that settlement you can take it back whole.",
      `If the vault is at its cap of ${money(vault.cap)} test USDC, part or all of it is sent back to you.`,
    ];
    if (checked.rent > 0n) lines.push("This is your first deposit here, so it makes your holding's account. The service pays for it.");
    return {
      title: "A deposit",
      lines,
      worst: `Once it is taken in it is shares of the vault, whose value falls when the vault loses. They leave only through the gate: at most a quarter of the vault at each settlement, ${period} apart.`,
    };
  }
  if (checked.kind === "cancel") {
    const waits = whole(holding?.waiting ?? null);
    if (waits === null || waits <= 0n || whole(prepared.amount) !== waits) {
      throw new Error("the service's figures are not what waits for you");
    }
    return {
      title: "Take a deposit back",
      lines: [`The ${inFull(waits)} test USDC of yours that waits in ${name} is sent back to your own tokens, all of it.`],
      worst: "Nothing of yours is put in the vault by this.",
    };
  }
  if (whole(prepared.shares) !== checked.shares) throw new Error("the service's figures are not the ones in the transaction");
  if (checked.shares === 0n) {
    return {
      title: "Take the mark away",
      lines: [`None of your shares of ${name} are marked to be paid out any more. They stay in the vault.`],
      worst: "Your shares stay in the vault, and their value falls when the vault loses.",
    };
  }
  return {
    title: "A withdrawal",
    lines: [
      `You mark ${inFull(checked.shares)} of your shares of ${name} to be paid out at the next settlement, in place of any you had marked.`,
      "They are paid at the vault's value at that settlement, not at today's. Until then they stay yours and share in what the vault makes or loses.",
      "One settlement pays out at most a quarter of the vault's value. If more is asked for, each request is paid in the same proportion, and the rest of yours waits for the next one.",
    ],
    worst: `What you are paid is not known until the settlement. The rest of a request the gate holds back waits ${period} for the next.`,
  };
}

// Whether a deposit can be asked for, and what its button says. `amount` is raw money, or
// null for a sum that is not one.
export function depositState({ live, vault, holding, wallet, balance, amount }) {
  if (!live) return { enabled: false, label: "The service is not running" };
  if (!ruleWords(vault)) return { enabled: false, label: "Not a rule this page knows" };
  if (!wallet) return { enabled: false, label: "This browser keeps no key" };
  if (holding?.due) return { enabled: false, label: "Waiting to be paid" };
  if (amount === null) return { enabled: false, label: "Type an amount" };
  if ((holding?.waiting ?? 0) + amount < vault.min_deposit) {
    return { enabled: false, label: `At least ${money(vault.min_deposit)} test USDC` };
  }
  if (balance !== null && balance !== undefined && BigInt(amount) > BigInt(balance)) {
    return { enabled: false, label: "More than you hold" };
  }
  return { enabled: true, label: `Review a deposit of ${money(amount)}` };
}

// Whether shares can be marked to be paid out, and what the button says. `shares` is a
// number of shares as the chain counts them, or null.
export function withdrawState({ live, vault, holding, wallet, shares }) {
  if (!live) return { enabled: false, label: "The service is not running" };
  if (!ruleWords(vault)) return { enabled: false, label: "Not a rule this page knows" };
  if (!wallet) return { enabled: false, label: "This browser keeps no key" };
  if (!holding || !(holding.shares > 0)) return { enabled: false, label: "You hold no shares" };
  if (holding.due) return { enabled: false, label: "Waiting to be paid" };
  if (shares === null) return { enabled: false, label: "Type a number of shares" };
  if (shares > holding.shares) return { enabled: false, label: "More than you hold" };
  if (shares === 0) {
    return holding.asked > 0
      ? { enabled: true, label: "Review taking the mark away" }
      : { enabled: false, label: "Type a number of shares" };
  }
  return { enabled: true, label: `Review a withdrawal of ${sharesText(shares)} shares` };
}

// The words the page explains, in one place. Each is true of this test as it is built.
export const GLOSSARY = {
  share: "A part of a vault. A deposit taken in at a settlement is given shares at the vault's value then, and a share's value moves with what the vault makes or loses.",
  settlement: "The one moment in each settlement epoch at which a vault is valued and every waiting request is dealt at that one value. A week's epoch begins on a Thursday at 00:00 UTC.",
  gate: "One settlement pays out at most a quarter of the vault's value. If more is asked for, each request is paid in the same proportion and the rest waits for the next settlement.",
  cap: "The most a vault is worth before it takes no more deposits. When the deposits that wait would pass it, each is taken in the same proportion and the rest is sent back.",
  index: "The value the platform last published for a market. A vault is valued at it, and its trades are limited by it. It is not the mark, which a maker's own price enters.",
  onex: "A position whose margin is all it is worth at the index. A vault keeps its positions there, so it is liquidated only if the index moves by about the vault's whole value.",
  rebalance: "A trade that carries a vault toward what its rule gives. Anyone may send one. The program refuses any that is not toward the rule's target, or that fills more than a hundredth from the index.",
};
