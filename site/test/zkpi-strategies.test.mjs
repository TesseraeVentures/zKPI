// node --test site/test
//
// The Strategies page of the zKPI test: what its model works out from a vault's state, the
// check of a prepared deposit, cancel or withdrawal before the key signs it, held to the
// transactions the vaults' service itself prepared (`fixtures/zkpi-vault-requests.json`,
// written by `program/services/tests/vaults.rs`), and the page as files.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { test } from "node:test";

import {
  GLOSSARY, TOKEN_PROGRAM, checkRequest, depositState, fromBase58, fromBase64, gateOf, holdingLines,
  indexText, lotsText, marketName, money, perShare, periodWords, plainShares, positionWords,
  requestData, requestLines, ruleWords, settlementLine, sharesText, typedMoney, typedShares,
  whole, withdrawState,
} from "../zkpi/strategies/model.js";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const KEPT = JSON.parse(read("test/fixtures/zkpi-vault-requests.json"));
const USDC = 1_000_000;
const WEEK = 604_800;

// A vault as the service's `vaults` gives one: the yield lock of the first slate, a week
// after its first settlement, short 4.8 lots with the index at 125.
const LOCK = {
  vault: KEPT.vault, number: 1, rule: "yield-lock", maker: KEPT.relayer,
  markets: [{
    place: 0, market: "SOL-APY-PERP", tenor: "7E", number: 3, days: 7, index: 125_000_000,
    point_value: 1_000_000, terms_slot: 500, target: -4_800, lots: -4_800, entry: 100_000_000,
    margin: 720 * USDC, equity: 600 * USDC, notional: 600 * USDC,
  }],
  cap: 10_000 * USDC, period: WEEK, min_deposit: 10 * USDC, max_age_slots: 0,
  shares: 800 * USDC, value_per_share: 750_000, settlements: 2, next_settlement: 1_800_489_600,
  due: false, waiting_in: 40 * USDC, asked_out: 600 * USDC, owed_out: 0, requests: 2, unsettled: 0,
  cash: 0, value: 600 * USDC, holders: 2,
  last: { value: 600 * USDC, shares: 800 * USDC, waiting: 0, take: 0, asked: 0, burn: 0, value_after: 600 * USDC },
};
const BASKET = {
  ...LOCK, number: 2, rule: "basket",
  markets: ["SOL-REV-PERP", "JITO-MEV-PERP", "SOL-APY-PERP"].map((market, place) => ({ ...LOCK.markets[0], place, market })),
};
const TITLES = { "SOL-APY-PERP": "Solana staking return", "SOL-REV-PERP": "Solana fee burn", "JITO-MEV-PERP": "Jito tips" };

// ─── figures ─────────────────────────────────────────────────────────────────

test("money, shares, lots and an index are written from what the chain counts in", () => {
  assert.equal(money(600 * USDC), "600.00");
  assert.equal(money(1_234_567_891), "1,234.56");
  assert.equal(money(null), "–");
  assert.equal(money(2 ** 60), "–", "a number the page cannot hold exactly is not shown");
  // a million of the chain's shares are one: a vault's first settlement mints one a test USDC
  assert.equal(sharesText(800 * USDC), "800.00");
  assert.equal(sharesText(1_500_001), "1.500001");
  assert.equal(plainShares(1_250 * USDC), "1250");
  assert.equal(plainShares(1_500_001), "1.500001");
  assert.equal(typedShares(plainShares(123_456_789)), 123_456_789);
  assert.equal(lotsText(-4_800), "4.800");
  assert.equal(positionWords(-4_800), "short 4.800 lots");
  assert.equal(positionWords(3_000), "long 3.000 lots");
  assert.equal(positionWords(0), "nothing");
  assert.equal(positionWords(null), "not known");
  assert.equal(indexText(5_044_975, "percent a year"), "5.044");
  assert.equal(indexText(427_336_257, "SOL an epoch"), "427.33");
  assert.equal(whole(1.5), null);
  assert.equal(whole(7), 7n);
});

test("a share's value is the last settlement's, and there is none before a first", () => {
  assert.equal(perShare(LOCK), "0.750000");
  assert.equal(perShare({ ...LOCK, settlements: 0, value_per_share: 1_000_000 }), null);
  assert.equal(perShare({ ...LOCK, value_per_share: 2 ** 62 }), null);
  // the gate: a quarter of what the vault is worth, rounded down
  assert.equal(gateOf(600 * USDC), 150_000_000n);
  assert.equal(gateOf(3), 0n);
  assert.equal(gateOf(null), null);
});

test("each rule is said in plain words, with when it loses said once", () => {
  const lock = ruleWords(LOCK, TITLES);
  assert.equal(lock.name, "Validator Yield Lock");
  assert.equal(lock.does, "Short SOL-APY-PERP for as many lots as the vault's value buys at 1x. The size follows the vault's value and the index each time the vault is rebalanced.");
  assert.equal(lock.loses, "It loses when the index of Solana staking return rises, and gains when it falls.");
  const basket = ruleWords(BASKET, TITLES);
  assert.equal(basket.name, "Equal-weight basket");
  assert.match(basket.does, /^Long SOL-REV-PERP, JITO-MEV-PERP and SOL-APY-PERP in equal parts, 1x in all\./);
  assert.equal(basket.loses, "It loses when the index of Solana fee burn, the index of Jito tips and the index of Solana staking return fall, and gains when they rise.");
  // without the published file a market is named by its ticker, and without the registry by
  // its number
  assert.match(ruleWords(LOCK).loses, /the index of SOL-APY-PERP rises/);
  const bare = { ...LOCK, markets: [{ ...LOCK.markets[0], market: null }] };
  assert.equal(marketName(bare.markets[0]), "market 3 at 7 days");
  assert.match(ruleWords(bare).does, /^Short market 3 at 7 days for/);
  const one = ruleWords({ ...BASKET, markets: [BASKET.markets[0]] }, TITLES);
  assert.equal(one.loses, "It loses when the index of Solana fee burn falls, and gains when it rises.");
  // a rule this page has no words for has none, and nothing is made up for it
  assert.equal(ruleWords({ ...LOCK, rule: null }), null);
  assert.equal(ruleWords({ ...LOCK, rule: "write-options" }), null);
  for (const words of [lock, basket, one]) {
    assert.equal(`${words.does} ${words.loses}`.match(/loses/g).length, 1);
  }
});

test("when a vault next settles is said from the cluster's own clock", () => {
  const now = LOCK.next_settlement - 3 * 86_400 - 2 * 3_600;
  assert.equal(settlementLine(LOCK, now), "It may settle again from 2027-01-21 00:00 UTC, in about 3 days 2 hours.");
  assert.equal(settlementLine({ ...LOCK, due: true }, now), "A settlement is due. Anyone may send it, and the keeper does.");
  assert.equal(settlementLine({ ...LOCK, due: true, unsettled: 1 }, now),
    "The last settlement dealt 1 request that the keeper has still to pay. The next settlement waits for that.");
  assert.equal(periodWords(WEEK), "a week");
  assert.equal(periodWords(2 * 86_400), "2 days");
  assert.equal(periodWords(7_200), "2 hours");
  assert.equal(periodWords(90), "90 seconds");
  // a week's epoch begins on a Thursday at 00:00 UTC
  assert.equal(new Date(LOCK.next_settlement * 1000).getUTCDay(), 4);
  assert.equal(LOCK.next_settlement % WEEK, 0);
});

test("a sum and a number of shares are read as typed, or not at all", () => {
  assert.equal(typedMoney("250"), 250 * USDC);
  assert.equal(typedMoney(" 0.5 "), 500_000);
  assert.equal(typedMoney("12.345678"), 12_345_678);
  for (const bad of ["", "0", "0.0", "-1", "1e3", "1,000", "1.2345678", "abc", ".5", "5."]) {
    assert.equal(typedMoney(bad), null, bad);
  }
  assert.equal(typedShares("600"), 600 * USDC);
  assert.equal(typedShares("0"), 0, "nothing takes a mark away");
  assert.equal(typedShares("x"), null);
  assert.equal(typedShares(""), null);
});

test("what an address holds in a vault is said in sentences", () => {
  assert.deepEqual(holdingLines(null), ["You hold nothing in this vault."]);
  assert.deepEqual(holdingLines({ shares: 0, waiting: 0, asked: 0, due: false, worth: null }), ["You hold nothing in this vault."]);
  const lines = holdingLines({ shares: 600 * USDC, waiting: 40 * USDC, asked: 200 * USDC, due: false, worth: 450 * USDC });
  assert.equal(lines.length, 3);
  assert.equal(lines[0], "You hold 600.00 shares, worth 450.00 test USDC at the index now.");
  assert.match(lines[1], /^40\.00 test USDC of yours waits to come in at the next settlement\. Until then you can take it back\.$/);
  assert.match(lines[2], /^200\.00 of your shares are marked to be paid out at the next settlement\./);
  // Dealt by the last settlement and not paid yet: it is not said to wait, nor that it can be
  // taken back, since it no longer can.
  const dealt = holdingLines({ shares: 0, waiting: 40 * USDC, asked: 0, due: true, worth: null });
  assert.deepEqual(dealt, ["The last settlement has dealt the 40.00 test USDC of yours that waited to come in. The keeper has still to pay it, and nothing more can be asked here until it has."]);
  const both = holdingLines({ shares: 600 * USDC, waiting: 40 * USDC, asked: 200 * USDC, due: true, worth: 450 * USDC });
  assert.equal(both.length, 2);
  assert.match(both[1], /has dealt the 40\.00 test USDC of yours that waited to come in and the 200\.00 shares you marked to be paid out\./);
  assert.doesNotMatch(both.join(" "), /take it back/);
  // a worth that is not known is not said
  assert.equal(holdingLines({ shares: 5 * USDC, waiting: 0, asked: 0, due: false, worth: null })[0], "You hold 5.00 shares.");
});

// ─── the check before a signature ────────────────────────────────────────────

test("a request is the data the vault program reads, and nothing else", () => {
  const deposit = requestData({ kind: "deposit", amount: 250 * USDC });
  assert.equal(deposit[0], 2);
  assert.equal(new DataView(deposit.buffer).getBigInt64(1, true), 250_000_000n);
  assert.equal(deposit.length, 9);
  assert.deepEqual([...requestData({ kind: "cancel" })], [3]);
  const withdraw = requestData({ kind: "withdraw", shares: 100 * USDC });
  assert.equal(withdraw[0], 4);
  assert.equal(new DataView(withdraw.buffer).getBigInt64(1, true), 100_000_000n);
  assert.deepEqual([...requestData({ kind: "withdraw", shares: 0 })], [4, 0, 0, 0, 0, 0, 0, 0, 0]);
  for (const bad of [
    { kind: "deposit", amount: 0 }, { kind: "deposit", amount: -5 }, { kind: "deposit", amount: 1.5 },
    { kind: "deposit", amount: null }, { kind: "withdraw", shares: -1 }, { kind: "withdraw" },
    { kind: "settle" }, { kind: "rebalance", lots: 1 },
  ]) {
    assert.throws(() => requestData(bad), JSON.stringify(bad));
  }
});

const parties = () => ({
  me: fromBase58(KEPT.owner), relayer: fromBase58(KEPT.relayer),
  program: fromBase58(KEPT.program), vault: fromBase58(KEPT.vault),
});
const messageOf = (kind) => fromBase64(KEPT[kind].prepared.message);
const asked = (kind) => {
  const { owner, vault, ...request } = KEPT[kind].request;
  return request;
};
const check = (kind, change = {}) => checkRequest(messageOf(kind), { ...parties(), request: asked(kind), ...change });

test("each transaction the service prepared passes the page's check, as the request it was made for", () => {
  const first = check("deposit");
  assert.deepEqual([first.kind, first.amount, first.shares], ["deposit", 250_000_000n, null]);
  // a first deposit carries the rent of the holding, sent by the service: the same sum the
  // service says
  assert.equal(first.rent, BigInt(KEPT.deposit.prepared.rent));
  assert.ok(first.rent > 0n);
  const second = check("second");
  assert.deepEqual([second.amount, second.rent], [50_000_000n, 0n]);
  const cancel = check("cancel");
  assert.deepEqual([cancel.kind, cancel.amount, cancel.shares, cancel.rent], ["cancel", null, null, 0n]);
  const withdraw = check("withdraw");
  assert.deepEqual([withdraw.kind, withdraw.shares, withdraw.rent], ["withdraw", 100_000_000n, 0n]);
});

test("a transaction that is not the request made is not signed", () => {
  const other = fromBase58(TOKEN_PROGRAM);
  // another sum, another number of shares, another kind
  assert.throws(() => check("deposit", { request: { kind: "deposit", amount: 250 * USDC + 1 } }), /not the one you made/);
  assert.throws(() => check("withdraw", { request: { kind: "withdraw", shares: 250 * USDC } }), /not the one you made/);
  assert.throws(() => check("withdraw", { request: { kind: "withdraw", shares: 0 } }), /not the one you made/);
  assert.throws(() => check("cancel", { request: { kind: "withdraw", shares: 1 } }), /not the one you made/);
  assert.throws(() => check("second", { request: { kind: "cancel" } }), /not the one you made/);
  // a second instruction where the request has none: a cancel that also moves lamports
  assert.throws(() => check("deposit", { request: { kind: "cancel" } }), /exactly the one request/);
  assert.throws(() => check("deposit", { request: { kind: "withdraw", shares: 1 } }), /exactly the one request/);
  // another vault, another program, another payer, another depositor
  assert.throws(() => check("deposit", { vault: other }), /another vault/);
  assert.throws(() => check("withdraw", { vault: fromBase58(KEPT.owner) }), /another vault/);
  assert.throws(() => check("deposit", { program: other }), /a program you did not ask for/);
  assert.throws(() => check("deposit", { relayer: other }), /not the one paying/);
  assert.throws(() => check("deposit", { relayer: fromBase58(KEPT.owner) }), /not the one paying/);
  assert.throws(() => check("deposit", { me: other }), /someone other than you/);
  assert.throws(() => check("cancel", { me: fromBase58(KEPT.relayer) }), /someone other than you|not who they should be/);
  // and bytes that are no message at all
  assert.throws(() => checkRequest(new Uint8Array(10), { ...parties(), request: asked("cancel") }));
  assert.throws(() => checkRequest(messageOf("cancel").slice(0, -1), { ...parties(), request: asked("cancel") }));
});

// Where a run of bytes lies in a message.
function find(bytes, run) {
  for (let at = 0; at + run.length <= bytes.length; at += 1) {
    if (run.every((byte, n) => bytes[at + n] === byte)) return at;
  }
  throw new Error("the message does not hold what was looked for");
}

test("a message changed by one bit in what the page reads is not signed", () => {
  for (const kind of ["deposit", "second", "cancel", "withdraw"]) {
    const bytes = messageOf(kind);
    const read = parties();
    const data = requestData(asked(kind));
    // the header's count of signers, the two who sign, the vault, the program, and the
    // request's own data: each bit of each is flipped in turn
    const places = [[0, 1], [find(bytes, read.relayer), 32], [find(bytes, read.me), 32],
      [find(bytes, read.vault), 32], [find(bytes, read.program), 32]];
    // the request is the message's last instruction, and its data the message's last bytes
    assert.deepEqual([...bytes.slice(-data.length)], [...data]);
    places.push([bytes.length - data.length, data.length]);
    let flipped = 0;
    for (const [start, length] of places) {
      for (let at = start; at < start + length; at += 1) {
        for (let bit = 0; bit < 8; bit += 1) {
          const changed = Uint8Array.from(bytes);
          changed[at] ^= 1 << bit;
          assert.throws(() => checkRequest(changed, { ...read, request: asked(kind) }), `${kind}: byte ${at}, bit ${bit}`);
          flipped += 1;
        }
      }
    }
    assert.equal(flipped, 8 * (1 + 4 * 32 + data.length));
  }
  // And the rent's own instruction, which is a program, two accounts, and twelve bytes of
  // data that open with the system program's number for a transfer: another program,
  // another sender, another receiver and another kind of step are each refused.
  const bytes = messageOf("deposit");
  const transfer = find(bytes, [2, 0, 1, 12, 2, 0, 0, 0]) + 4;
  for (const at of [transfer - 5, transfer - 3, transfer - 2, transfer, transfer + 1]) {
    const changed = Uint8Array.from(bytes);
    changed[at] ^= 1;
    assert.throws(() => checkRequest(changed, { ...parties(), request: asked("deposit") }), `byte ${at}`);
  }
});

test("the sheet's words are made from the transaction that was read, and from nothing else", () => {
  const holding = { number: 1, shares: 250 * USDC, waiting: 250 * USDC, asked: 0, due: false, worth: 250 * USDC };
  const deposit = requestLines(check("deposit"), KEPT.deposit.prepared, LOCK, null);
  assert.equal(deposit.title, "A deposit");
  assert.equal(deposit.lines[0], "You pay 250.00 test USDC into the waiting account of Validator Yield Lock.");
  assert.match(deposit.lines[1], /at the vault's value then, not at today's\. Until that settlement you can take it back whole\./);
  assert.match(deposit.lines[2], /its cap of 10,000\.00 test USDC/);
  assert.match(deposit.lines[3], /your first deposit here.*The service pays for it\./);
  assert.match(deposit.worst, /whose value falls when the vault loses\. They leave only through the gate: at most a quarter of the vault at each settlement, a week apart\./);
  // a later deposit makes no holding, and does not say it does
  assert.equal(requestLines(check("second"), KEPT.second.prepared, LOCK, holding).lines.length, 3);
  const cancel = requestLines(check("cancel"), KEPT.cancel.prepared, LOCK, holding);
  assert.equal(cancel.lines[0], "The 250.00 test USDC of yours that waits in Validator Yield Lock is sent back to your own tokens, all of it.");
  const withdraw = requestLines(check("withdraw"), KEPT.withdraw.prepared, LOCK, holding);
  assert.equal(withdraw.title, "A withdrawal");
  assert.match(withdraw.lines[0], /^You mark 100\.00 of your shares of Validator Yield Lock to be paid out at the next settlement, in place of any you had marked\.$/);
  assert.match(withdraw.lines[2], /at most a quarter of the vault's value/);
  assert.match(withdraw.worst, /not known until the settlement/);
  const none = requestLines({ kind: "withdraw", amount: null, shares: 0n, rent: 0n }, { shares: 0 }, LOCK, holding);
  assert.equal(none.title, "Take the mark away");
  // the service's own figures are held to the transaction's, and to what waits
  assert.throws(() => requestLines(check("deposit"), { ...KEPT.deposit.prepared, amount: 1 }, LOCK, null), /not the ones in the transaction/);
  assert.throws(() => requestLines(check("withdraw"), { ...KEPT.withdraw.prepared, shares: 5 }, LOCK, holding), /not the ones in the transaction/);
  assert.throws(() => requestLines(check("cancel"), KEPT.cancel.prepared, LOCK, { ...holding, waiting: 10 * USDC }), /not what waits for you/);
  assert.throws(() => requestLines(check("cancel"), KEPT.cancel.prepared, LOCK, null), /not what waits for you/);
  // no line promises anything
  for (const made of [deposit, cancel, withdraw, none]) {
    for (const text of [...made.lines, made.worst]) {
      assert.doesNotMatch(text, /guarant|safe|risk-free|insur|return of|earn/i);
      assert.doesNotMatch(text, /—|–/);
    }
  }
});

test("a button says why it cannot be pressed", () => {
  const wallet = {};
  const holding = { shares: 600 * USDC, waiting: 0, asked: 0, due: false };
  const deposit = (change) => depositState({ live: {}, vault: LOCK, holding: null, wallet, balance: 500n * 1_000_000n, amount: 100 * USDC, ...change });
  assert.deepEqual(deposit({}), { enabled: true, label: "Review a deposit of 100.00" });
  assert.equal(deposit({ live: null }).label, "The service is not running");
  assert.equal(deposit({ wallet: null }).label, "This browser keeps no key");
  assert.equal(deposit({ amount: null }).label, "Type an amount");
  assert.equal(deposit({ amount: 9 * USDC }).label, "At least 10.00 test USDC");
  // a deposit that tops one up is held to what waits with it
  assert.equal(deposit({ amount: 5 * USDC, holding: { ...holding, waiting: 5 * USDC } }).enabled, true);
  assert.equal(deposit({ amount: 600 * USDC }).label, "More than you hold");
  assert.equal(deposit({ amount: 600 * USDC, balance: null }).enabled, true, "an unknown balance stops nothing: the service checks it");
  assert.equal(deposit({ holding: { ...holding, due: true } }).label, "Waiting to be paid");
  assert.equal(deposit({ vault: { ...LOCK, rule: null } }).label, "Not a rule this page knows");
  const withdraw = (change) => withdrawState({ live: {}, vault: LOCK, holding, wallet, shares: 200 * USDC, ...change });
  assert.deepEqual(withdraw({}), { enabled: true, label: "Review a withdrawal of 200.00 shares" });
  assert.equal(withdraw({ holding: null }).label, "You hold no shares");
  assert.equal(withdraw({ shares: null }).label, "Type a number of shares");
  assert.equal(withdraw({ shares: 600 * USDC + 1 }).label, "More than you hold");
  assert.equal(withdraw({ shares: 0 }).enabled, false);
  assert.deepEqual(withdraw({ shares: 0, holding: { ...holding, asked: 5 } }), { enabled: true, label: "Review taking the mark away" });
  assert.equal(withdraw({ holding: { ...holding, due: true } }).label, "Waiting to be paid");
  assert.equal(withdraw({ live: null }).enabled, false);
});

test("the glossary explains each word and overclaims nothing", () => {
  assert.deepEqual(Object.keys(GLOSSARY).sort(), ["cap", "gate", "index", "onex", "rebalance", "settlement", "share"]);
  for (const text of Object.values(GLOSSARY)) {
    assert.ok(text.length > 40 && text.length < 320);
    assert.doesNotMatch(text, /guarantee|risk-free|insur|trustless|anonymous/i);
    assert.doesNotMatch(text, /—|–/);
  }
});

// ─── the page as files ───────────────────────────────────────────────────────

const PAGE = read("zkpi/strategies/index.html");
const SCRIPT = read("zkpi/strategies/app.js");
const MODEL = read("zkpi/strategies/model.js");
const CSS = read("zkpi/strategies/strategies.css");
const ids = (html) => [...html.matchAll(/\sid="([^"]+)"/g)].map((found) => found[1]).sort();
const text = (html) => html.replace(/<script[\s\S]*?<\/script>|<!--[\s\S]*?-->|<[^>]+>/g, " ").replace(/\s+/g, " ");

test("every element the strategies page's script reaches for by name is on the page", () => {
  const reached = new Set([...SCRIPT.matchAll(/\$\("([^"]+)"\)/g)].map((found) => found[1]));
  assert.ok(reached.size > 12);
  const held = new Set(ids(PAGE));
  for (const id of reached) assert.ok(held.has(id), `no element with the id ${id}`);
  assert.equal(held.size, ids(PAGE).length, "an id is on the page twice");
});

test("the strategies page says it is a test, what a vault can lose, the gate and that holdings are public", () => {
  const notice = /<div class="notice">([^<]+)<\/div>/.exec(PAGE)?.[1] ?? "";
  // the board's own notice, word for word
  assert.equal(notice, /<div class="notice">([^<]+)<\/div>/.exec(read("zkpi/index.html"))[1]);
  assert.match(PAGE, /<meta name="robots" content="noindex, nofollow">/);
  assert.match(text(PAGE), /there is no money, and nothing here is an offer of any product/);
  assert.match(text(PAGE), /private by default through the Privacy Ring on devnet/);
  assert.match(PAGE, /TEST TOKENS/);
  // what a depositor should know, each said once and plainly
  const know = text(/<div class="panel settling">[\s\S]*?<\/div>/.exec(PAGE)[0]);
  assert.match(know, /fixed when it is made\. After that every step that moves what is in it is open to anyone and does only what the rule gives\./);
  assert.match(know, /can be taken back before it\. It is taken in at the vault's value at that settlement, not at the value on the day it was asked for\./);
  assert.match(know, /at its market's index, the value the platform last published\. It is never valued at the mark\./);
  assert.match(know, /One settlement pays out at most a quarter of the vault's value\..*So a holder who is alone in a vault can take out a quarter of what is left at each settlement, and never all of it at once\./);
  assert.match(know, /within a hundredth of the index, or not at all\. The holders bear the cost of each trade together/);
  assert.match(know, /Every holding and every position here is public: anyone can read which address holds what\./);
  assert.equal(text(PAGE).match(/a holder who is alone/g).length, 1);
  // what others see is said where a depositor confirms
  const sheet = text(/<dialog[\s\S]*?<\/dialog>/.exec(PAGE)[0]);
  assert.match(sheet, /What others see Everything\. Your address, the vault, what you put in, what you hold and what you ask to take out are public on devnet\. Nothing on this page is sealed\./);
  assert.match(sheet, /Decline/);
  assert.match(sheet, /Confirm and sign/);
  // each vault's own loss is the model's sentence, drawn once in its panel
  assert.match(SCRIPT, /words \? el\("p", \{ class: "vault-risk", text: words\.loses \}\) : null/);
  assert.equal(SCRIPT.match(/words\.loses/g).length, 1);
  assert.match(SCRIPT, /Who holds what · public/);
  assert.match(SCRIPT, /Your holding · public/);
});

test("the strategies page names no money, bans the spec's words, and names a yield only in a vault's own name", () => {
  for (const file of [PAGE, SCRIPT, MODEL]) {
    const words = text(file);
    for (const word of [/weather/i, /open-meteo/i, /forecast/i, /\bfund\b/i, /\blaunch/i, /mainnet-beta/i,
      /formally verified/i, /\$\d/, /anonymous/i, /untraceable/i, /guaranteed/i, /trustless/i, /oracle-free/i,
      /ZKPI|zkKPI/, /\bAPR\b/, /\bearns?\b/i, /risk-free/i, /\binsur/i, /\binvest/i]) {
      assert.doesNotMatch(words, word);
    }
    // the specification's name for the first vault, and its rule's code, and nothing else
    assert.equal(words.replace(/Validator Yield Lock|yield-lock|yield lock/g, "").match(/yield/i), null);
    assert.doesNotMatch(file, /—/);
    assert.doesNotMatch(file, /\w ?– ?\w/);
  }
  assert.match(SCRIPT, /History before the reader began is from Trillium/);
});

test("the strategies page is one of the site's pages: its links, scripts and styles are ones the site has", () => {
  const anchors = [...new Set([...PAGE.matchAll(/<a [^>]*href="([^"]+)"/g)].map((found) => found[1]))].sort();
  assert.deepEqual(anchors, ["#view", "../", "../#friday", "../#indices", "../#methodology", "../makers/", "../options/", "../perps/",
    "../portfolio/", "../private/", "../protocols/", "../start/", "./"]);
  // every zKPI page has the same streamlined sections in its navigation
  const labels = (html) => [.../<nav class="nav"[\s\S]*?<\/nav>/.exec(html)[0].matchAll(/<a [^>]*>([^<]+)<\/a>/g)].map((found) => found[1]);
  const sections = ["Start", "All markets", "Earnings Friday", "Options", "Perps", "Strategies", "Protocols", "Indices", "Methodology", "Private", "Portfolio", "Makers"];
  for (const page of ["zkpi/start/index.html", "zkpi/index.html", "zkpi/protocols/index.html", "zkpi/options/index.html",
    "zkpi/perps/index.html", "zkpi/private/index.html", "zkpi/strategies/index.html", "zkpi/portfolio/index.html", "zkpi/makers/index.html"]) {
    assert.deepEqual(labels(read(page)), sections, page);
  }
  const loaded = [...PAGE.matchAll(/(?:src|href)="([^"#]+\.(?:js|css))"/g)].map((found) => found[1]);
  assert.deepEqual(loaded, ["/assets/style.css", "../zkpi.css", "strategies.css", "app.js"]);
  for (const file of ["zkpi/strategies/app.js", "zkpi/strategies/model.js", "zkpi/strategies/strategies.css", "zkpi/zkpi.css"]) {
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
  // Its scripts import from the board's model and its own, and from nowhere else: only the
  // board's model says where the key's code is, so the page works wherever the site is put.
  for (const file of [SCRIPT, MODEL]) {
    const from = [...file.matchAll(/from "([^"]+)"/g)].map((found) => found[1]);
    for (const path of from) assert.ok(["../model.js", "./model.js"].includes(path), path);
  }
  assert.match(read("zkpi/model.js"), /export \{ decodeMessage \} from "\.\.\/perps\/wallet\.js";/);
  // the services and the data are asked for one folder up, where the board asks for them
  assert.match(SCRIPT, /new URL\(`\.\.\/\$\{path\}`, document\.baseURI\)/);
  assert.match(SCRIPT, /new URL\("\.\.\/data\/zkpi\.json", document\.baseURI\)/);
  for (const path of ["vaults/api/vaults", "vaults/api/holdings", "vaults/api/holders", "vaults/api/prepare",
    "vaults/api/submit", "perps/api/account"]) {
    assert.ok(SCRIPT.includes(`ask("${path}"`), path);
  }
  // the deploy puts the four files where the page asks for them
  const site = read("../deploy/zkpi/site.sh");
  assert.match(site, /for file in index\.html app\.js model\.js strategies\.css; do\s+install -m 0644 "\$src\/zkpi\/strategies\/\$file" "\$dest\/strategies\/\$file"/);
});

test("the strategies page follows the design system's rules", () => {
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
  const classes = (source) => new Set([...source.matchAll(/class(?:="|: ")([^"$`]+)"/g)].flatMap((found) => found[1].trim().split(/\s+/)));
  const given = classes(`${PAGE}\n${SCRIPT}`);
  assert.ok(given.size > 25);
  // a class the board's own page carries with no rule of its own is a name and not a style
  const boards = classes(read("zkpi/index.html"));
  for (const name of given) {
    if (!boards.has(name)) assert.match(known, new RegExp(`\\.${name}\\b`), name);
  }
  // A name this stylesheet brings in is not one the site's own stylesheet has for another
  // thing: `.held` there places a line inside a chart, and the portfolio's panels were once
  // placed by it.
  const [boardsOwn, sites] = [read("zkpi/zkpi.css"), read("assets/style.css")];
  const has = (sheet, name) => new RegExp(`\\.${name}(?![\\w-])`).test(sheet);
  const brought = new Set([...CSS.matchAll(/\.([a-z][\w-]*)/g)].map((found) => found[1]));
  assert.ok(brought.has("held-part") && !brought.has("held"));
  for (const name of brought) {
    if (!has(boardsOwn, name)) assert.ok(!has(sites, name), `${name} is the site's own`);
  }
});

test("a request is read before the key signs it, and the bytes signed are the bytes that were read", () => {
  const request = SCRIPT.slice(SCRIPT.indexOf("async function request("), SCRIPT.indexOf("async function confirm("));
  assert.ok(request.indexOf('ask("vaults/api/prepare"') < request.indexOf("checkRequest(bytes"));
  assert.ok(request.indexOf("checkRequest(bytes") < request.indexOf("requestLines(checked"));
  assert.ok(request.indexOf("requestLines(checked") < request.indexOf('$("review").showModal()'));
  // the check is given the service's key, the program and the vault the page was told of
  // when it drew the vault, and the request as the visitor made it
  assert.match(request, /relayer: fromBase58\(state\.live\.relayer\),\s+program: fromBase58\(state\.live\.program\),\s+vault: fromBase58\(vault\.vault\),\s+request: wanted,/);
  assert.match(request, /state\.ask\.pending = \{ id: prepared\.id, bytes, vault, kind: wanted\.kind \};/);
  // a transaction that is not the one asked for is not signed, and the page says so
  assert.match(request, /`Nothing was signed: \$\{refused\.message\}\.`/);
  assert.doesNotMatch(request, /\.sign\(/);
  const confirm = SCRIPT.slice(SCRIPT.indexOf("async function confirm("), SCRIPT.indexOf("function decline("));
  assert.match(confirm, /const signature = base64\(await state\.wallet\.sign\(pending\.bytes\)\);/);
  assert.equal(SCRIPT.match(/\.sign\(/g).length, 1, "the key signs in one place");
  // a vault whose rule the page has no words for is shown, and nothing can be asked of it
  const draw = SCRIPT.slice(SCRIPT.indexOf("function drawVault("), SCRIPT.indexOf("function draw()"));
  assert.ok(draw.indexOf("if (!words) return panel;") < draw.indexOf('class: "asks-of"'));
  // what a vault holds is the service's reading at the index, with the words that say so
  assert.match(draw, /valued at the ", term\("index", "index"\),\s+", never at the mark\./);
});
