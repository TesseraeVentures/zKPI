// node --test site/test
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { webcrypto } from "node:crypto";

import {
  base58, base64, checkMessage, decodeMessage, expectedData, fromBase58, fromBase64, marginData,
  openWallet, signPrepared, tradeData,
} from "../perps/wallet.js";

const subtle = webcrypto.subtle;
// One message made by the relayer's own code, which its tests hold to these bytes too
// (program/services/src/relayer.rs).
const fixture = JSON.parse(readFileSync(new URL("./fixtures/perps-prepared.json", import.meta.url), "utf8"));

function memory() {
  let kept = null;
  return { get: async () => kept, set: async (pair) => { kept = pair; } };
}

// A message as Solana writes one, for the cases the fixture cannot show.
function encode({ signers = 2, keys, instructions }) {
  const out = [signers, 0, 0, keys.length];
  for (const key of keys) out.push(...key);
  out.push(...new Uint8Array(32).fill(5), instructions.length);
  for (const { program, accounts, data } of instructions) {
    out.push(program, accounts.length, ...accounts, data.length, ...data);
  }
  return Uint8Array.from(out);
}

const key = (n) => new Uint8Array(32).fill(n);
const [RELAYER, ME, PROGRAM, SYSTEM, OTHER, TOKENS] = [key(1), key(2), key(9), new Uint8Array(32), key(7), key(8)];
const KEYS = [RELAYER, ME, PROGRAM, SYSTEM, OTHER, TOKENS];
const REQUEST = { kind: "trade", side: "sell", lots: 1500, limit: -2_500_000 };
const rent = { program: 3, accounts: [0, 1], data: [2, 0, 0, 0, 0, 125, 25, 0, 0, 0, 0, 0] };
const asked = (data = expectedData(REQUEST)) => ({ program: 2, accounts: [1, 4, 5], data: [...data] });
const check = (message, data = expectedData(REQUEST)) =>
  checkMessage(message, { me: ME, relayer: RELAYER, program: PROGRAM, data });

test("an address is written as Solana writes it, and read back", () => {
  assert.equal(base58(new Uint8Array(32)), "11111111111111111111111111111111");
  assert.equal(base58(key(1)), fixture.relayer);
  assert.deepEqual(fromBase58(fixture.me), key(2));
  assert.deepEqual(fromBase58("11111111111111111111111111111111"), new Uint8Array(32));
  const mixed = Uint8Array.from([0, 0, 255, 1, 0, 200]);
  assert.deepEqual(fromBase58(base58(mixed)), mixed);
  assert.throws(() => fromBase58("0OIl"), /not base58/);
  assert.deepEqual(fromBase64(base64(mixed)), mixed);
});

test("a trade's data is what the program reads, byte for byte", () => {
  assert.deepEqual([...tradeData({ side: "buy", lots: 2000, limit: 20_130_860 })], [
    11, 0, 208, 7, 0, 0, 0, 0, 0, 0, 1, 44, 44, 51, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  ]);
  // a sell with no limit, and a limit below zero, as a temperature can be
  assert.deepEqual([...tradeData({ side: "sell", lots: 1, limit: null })].slice(0, 19), [
    11, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  ]);
  assert.deepEqual([...tradeData({ side: "sell", lots: 1, limit: -1 })].slice(10, 19), [1, 255, 255, 255, 255, 255, 255, 255, 255]);
  assert.equal(tradeData({ side: "buy", lots: 1, limit: 0 })[10], 1, "a limit of zero is a limit");
  assert.throws(() => tradeData({ side: "hold", lots: 1 }), /buy or sell/);
  assert.deepEqual([...marginData("add_margin", 50_000_000)], [12, 128, 240, 250, 2, 0, 0, 0, 0]);
  assert.deepEqual([...marginData("remove_margin", 1)], [13, 1, 0, 0, 0, 0, 0, 0, 0]);
  assert.throws(() => marginData("withdraw", 1), /not a margin/);
});

test("the relayer's own message is read, and is what its request asked for", () => {
  const bytes = fromBase64(fixture.message);
  const message = decodeMessage(bytes);
  // the maker's tag on the visitor is read only; its limits in the market are written
  assert.deepEqual(message.header, { signers: 2, readonlySigned: 0, readonlyUnsigned: 5 });
  assert.equal(base58(message.keys[0]), fixture.relayer);
  assert.equal(base58(message.keys[1]), fixture.me);
  assert.equal(message.instructions.length, 2);
  const [paid, trade] = message.instructions;
  assert.equal(base58(message.keys[paid.program]), "11111111111111111111111111111111");
  assert.deepEqual(paid.accounts, [0, 1]);
  assert.equal(base58(message.keys[trade.program]), fixture.program);
  assert.equal(trade.accounts.length, 15);
  assert.deepEqual(trade.data, expectedData(fixture.request));
  const context = {
    me: fromBase58(fixture.me), relayer: fromBase58(fixture.relayer),
    program: fromBase58(fixture.program), data: expectedData(fixture.request),
  };
  assert.doesNotThrow(() => checkMessage(bytes, context));
  // the same message is not a trade of another size, or another's, or another program's
  assert.throws(() => checkMessage(bytes, { ...context, data: expectedData({ ...fixture.request, lots: 2001 }) }), /not the one you asked for/);
  assert.throws(() => checkMessage(bytes, { ...context, data: expectedData({ ...fixture.request, limit: null }) }), /not the one you asked for/);
  assert.throws(() => checkMessage(bytes, { ...context, me: key(3) }), /other than you/);
  assert.throws(() => checkMessage(bytes, { ...context, relayer: key(3) }), /not the one paying/);
  assert.throws(() => checkMessage(bytes, { ...context, program: key(3) }), /did not ask for/);
});

test("a message that would do more than was asked is not signed", () => {
  assert.doesNotThrow(() => check(encode({ keys: KEYS, instructions: [rent, asked()] })));
  assert.doesNotThrow(() => check(encode({ keys: KEYS, instructions: [asked()] })));
  const refused = [
    [{ keys: KEYS, instructions: [rent] }, /exactly the one instruction/],
    [{ keys: KEYS, instructions: [asked(), asked()] }, /exactly the one instruction/],
    [{ keys: KEYS, instructions: [asked(expectedData({ ...REQUEST, side: "buy" }))] }, /not the one you asked for/],
    // the visitor's key used by a program that is not the perps program
    [{ keys: KEYS, instructions: [asked(), { program: 5, accounts: [1, 4], data: [3, 1, 0, 0, 0, 0, 0, 0, 0] }] }, /did not ask for/],
    // lamports leaving the visitor, or going to someone else
    [{ keys: KEYS, instructions: [{ ...rent, accounts: [1, 0] }, asked()] }, /lamports/],
    [{ keys: KEYS, instructions: [{ ...rent, accounts: [0, 4] }, asked()] }, /lamports/],
    // the system program asked for something that is not a transfer
    [{ keys: KEYS, instructions: [{ ...rent, data: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] }, asked()] }, /lamports/],
    // the perps instruction in someone else's name
    [{ keys: KEYS, instructions: [{ ...asked(), accounts: [4, 1, 5] }] }, /not yours/],
    // a third signer, and the visitor paying
    [{ signers: 3, keys: KEYS, instructions: [asked()] }, /other than you/],
    [{ keys: [ME, RELAYER, PROGRAM, SYSTEM, OTHER, TOKENS], instructions: [{ ...asked(), accounts: [0, 4, 5] }] }, /not the one paying/],
  ];
  for (const [message, why] of refused) assert.throws(() => check(encode(message)), why);
});

test("bytes that are not a whole message are refused, not guessed at", () => {
  const whole = encode({ keys: KEYS, instructions: [rent, asked()] });
  assert.throws(() => decodeMessage(whole.slice(0, whole.length - 1)), /ends early/);
  assert.throws(() => decodeMessage(Uint8Array.from([...whole, 0])), /after its end/);
  assert.throws(() => decodeMessage(Uint8Array.from([0x80, ...whole])), /not a message/);
  assert.throws(() => decodeMessage(new Uint8Array(2)), /not a message/);
  assert.throws(() => decodeMessage(encode({ keys: KEYS, instructions: [{ program: 9, accounts: [], data: [] }] })), /does not carry/);
  assert.throws(() => decodeMessage(encode({ keys: KEYS, instructions: [{ program: 2, accounts: [6], data: [] }] })), /does not carry/);
});

test("the key is made once, kept, never readable, and signs", async () => {
  const store = memory();
  const first = await openWallet(store, subtle);
  assert.equal(first.made, true);
  assert.equal(first.publicKey.length, 32);
  assert.equal(first.address, base58(first.publicKey));
  const again = await openWallet(store, subtle);
  assert.equal(again.made, false);
  assert.equal(again.address, first.address);
  const pair = await store.get();
  assert.equal(pair.privateKey.extractable, false);
  await assert.rejects(subtle.exportKey("pkcs8", pair.privateKey));
  const words = new TextEncoder().encode("a message");
  const signature = await first.sign(words);
  assert.equal(signature.length, 64);
  assert.equal(await subtle.verify({ name: "Ed25519" }, pair.publicKey, signature, words), true);
  // another browser's key is another address
  assert.notEqual((await openWallet(memory(), subtle)).address, first.address);
});

test("a prepared message is signed only when it is what was asked for", async () => {
  const wallet = await openWallet(memory(), subtle);
  const info = { relayer: base58(RELAYER), program: base58(PROGRAM) };
  const keys = [RELAYER, wallet.publicKey, PROGRAM, SYSTEM, OTHER, TOKENS];
  const request = { kind: "add_margin", market: "dallas_tavg", tenor: "1W", amount: 10_000_000 };
  const instruction = { program: 2, accounts: [1, 4, 5], data: [...expectedData(request)] };
  const message = encode({ keys, instructions: [instruction] });
  const signature = await signPrepared(wallet, { message: base64(message) }, request, info);
  const pair = { publicKey: await subtle.importKey("raw", wallet.publicKey, { name: "Ed25519" }, true, ["verify"]) };
  assert.equal(await subtle.verify({ name: "Ed25519" }, pair.publicKey, fromBase64(signature), message), true);
  // the same bytes for a request of another amount, or to take margin out, are not signed
  await assert.rejects(signPrepared(wallet, { message: base64(message) }, { ...request, amount: 11_000_000 }, info), /not the one you asked for/);
  await assert.rejects(signPrepared(wallet, { message: base64(message) }, { ...request, kind: "remove_margin" }, info), /not the one you asked for/);
  await assert.rejects(signPrepared(wallet, { message: "AAAA" }, request, info));
});
