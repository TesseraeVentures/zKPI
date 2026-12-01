// The browser build of the wallet, run under Node with no packages and no network: the venue is
// a function in this file. It is given the same seed, instance, grant and quotes as the native
// build was (fixture.json, which rings/wallet/tests/browser_fixture.rs keeps true), and must
// derive the same address and secrets, work out the same amounts, and show a page the same.
//
//   ../build-browser.sh && node --test browser/test/
//
// BROWSER_BUILD names the folder build-browser.sh wrote, if it is not ../../build/browser.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import test from "node:test";

const here = path.dirname(fileURLToPath(import.meta.url));
const build = process.env.BROWSER_BUILD ?? path.join(here, "../../build/browser");
const fixture = JSON.parse(readFileSync(path.join(here, "fixture.json"), "utf8"));
const { RingWallet } = await import(pathToFileURL(path.join(build, "ring-wallet.js")).href);
const wasm = readFileSync(path.join(build, "ring_wallet_bg.wasm"));

const KEY = "whether.devnet.account-wallet";

function hexBytes(text) {
  return Uint8Array.from(text.match(/../g).map((byte) => parseInt(byte, 16)));
}

class Storage {
  #items = new Map();
  getItem(key) {
    return this.#items.has(key) ? this.#items.get(key) : null;
  }
  setItem(key, value) {
    this.#items.set(key, String(value));
  }
  saved() {
    return JSON.parse(this.getItem(KEY));
  }
}

// A venue that answers from the fixture and remembers what it was sent. It lands every request,
// naming it by the id the wallet saved before sending, and says every note asked after is in
// the tree, unless a test gives it other answers.
function venue(storage, overrides = {}) {
  const calls = [];
  const places = new Map();
  let next = 11;
  const place = (hash) => {
    if (!places.has(hash)) places.set(hash, next++);
    return places.get(hash);
  };
  const landed = (extra = {}) => {
    const id = storage.saved().pending.id;
    return [200, { signature: "a-signature", ...extra, answer: { kind: "done", id, landed: true, signature: "a-signature" } }];
  };
  const answers = {
    "GET /devnet/api/ring/info": () => [200, fixture.info],
    "GET /devnet/api/health": () => [200, { ok: true, clock: Math.floor(Date.now() / 1000) }],
    "POST /devnet/api/ring/faucet": () => [200, { amount: "500.000000", answer: fixture.grant.answer }],
    "POST /devnet/api/ring/leaves": (body) => [200, { leaves: Object.fromEntries(body.hashes.map((hash) => [hash, place(hash)])) }],
    "POST /devnet/api/ring/request": () => landed(),
    "POST /devnet/api/ring/positions": (body) => [200, { positions: Object.fromEntries(body.positions.map((each) => [each.id, null])) }],
    ...overrides,
  };
  const fetch = async (url, options) => {
    const key = `${options.method} ${url.split("?")[0]}`;
    const body = options.body === undefined ? undefined : JSON.parse(options.body);
    calls.push({ key, url, body });
    const answer = answers[key];
    if (!answer) return { ok: false, status: 404, json: async () => ({ error: "not_found", message: "no such call" }) };
    const [status, json] = answer(body, url);
    return { ok: status >= 200 && status < 300, status, json: async () => json };
  };
  const sent = (kind) => calls.filter((call) => call.key === "POST /devnet/api/ring/request" && call.body.request.body.kind === kind);
  return { fetch, calls, sent, landed };
}

async function open(storage, service, extra = {}) {
  return RingWallet.open({ storage, fetch: service.fetch, wasm, ...extra });
}

// A wallet whose test USDC waits in the tree, with no account yet.
async function granted(storage, service) {
  const wallet = await open(storage, service, { seed: hexBytes(fixture.seed) });
  await wallet.faucet();
  await wallet.refresh();
  return wallet;
}

// A wallet whose account holds the grant.
async function funded(storage, service) {
  const wallet = await granted(storage, service);
  await wallet.deposit();
  await wallet.refresh();
  return wallet;
}

// A wallet with the fixture's position open, its note placed in the tree.
async function holding(storage, service) {
  const wallet = await funded(storage, service);
  await wallet.trade(fixture.quote);
  await wallet.refresh();
  return wallet;
}

test("the browser build derives the address the native build does", async () => {
  const storage = new Storage();
  const wallet = await open(storage, venue(storage), { seed: hexBytes(fixture.seed) });
  assert.equal(wallet.address(), fixture.address);
  assert.equal(wallet.seed(), fixture.seed);
  assert.deepEqual(wallet.funds(), fixture.expected.funds.empty);
  assert.equal(wallet.inFlight(), null);
  // It was saved at once, and opens again as the same wallet with no seed handed in.
  const again = await open(storage, venue(storage));
  assert.equal(again.address(), fixture.address);
});

test("a new wallet takes its seed from the device and keeps it", async () => {
  const storage = new Storage();
  const wallet = await open(storage, venue(storage));
  assert.match(wallet.seed(), /^[0-9a-f]{64}$/);
  assert.notEqual(wallet.seed(), fixture.seed);
  assert.notEqual(wallet.address(), fixture.address);
  const elsewhere = new Storage();
  const other = await open(elsewhere, venue(elsewhere));
  assert.notEqual(other.seed(), wallet.seed());
  assert.equal((await open(storage, venue(storage))).seed(), wallet.seed());
});

test("test funds wait until the tree shows their note, and a deposit makes the account", async () => {
  const storage = new Storage();
  const service = venue(storage);
  const wallet = await open(storage, service, { seed: hexBytes(fixture.seed) });
  const answer = await wallet.faucet();
  assert.equal(answer.amount, "500.000000");
  assert.deepEqual(service.calls.at(-1).body, { address: fixture.address });
  assert.deepEqual(wallet.funds(), fixture.expected.funds.arriving);
  assert.equal(await wallet.refresh(), true);
  // The note's hash is the one the native build computed for the same grant.
  assert.deepEqual(service.calls.at(-1).body, { hashes: [fixture.grant.hash] });
  assert.deepEqual(wallet.funds(), fixture.expected.funds.waiting);
  assert.equal(await wallet.refresh(), false);

  // The first deposit opens the account. It was saved, in flight, before it left.
  let saved_when_sent = null;
  const opening = venue(storage, {
    "POST /devnet/api/ring/request": () => {
      saved_when_sent = storage.saved();
      return opening.landed({ kind: "open", account: "500.000000" });
    },
  });
  const opened = await open(storage, opening);
  const done = await opened.deposit();
  assert.equal(done.account, "500.000000");
  assert.equal(saved_when_sent.pending.kind, "open");
  const [{ body }] = opening.sent("open");
  assert.equal(body.request.body.funding.amount, 500000000);
  assert.equal(body.request.member.address, fixture.address);
  assert.equal(opened.inFlight(), null);
  await opened.refresh();
  assert.deepEqual(opened.funds(), fixture.expected.funds.funded);
});

test("a trade is signed here and sent without the seed", async () => {
  const storage = new Storage();
  let saved_when_sent = null;
  const service = venue(storage, {
    "POST /devnet/api/ring/request": () => {
      saved_when_sent = storage.saved();
      return service.landed();
    },
  });
  const wallet = await funded(storage, service);
  assert.equal(wallet.notice("limit", fixture.quote.ring.limit), "You trade at your limit price of 100.010000.");
  const answer = await wallet.trade(fixture.quote);
  assert.equal(answer.signature, "a-signature");

  const [{ body }] = service.sent("trade");
  const sent = body.request;
  assert.equal(sent.body.terms.limit, 100010000);
  assert.equal(sent.body.terms.lots, 3000);
  assert.equal(sent.body.terms.token, "0a0b");
  assert.equal(sent.deadline, fixture.quote.ring.deadline);
  assert.equal(sent.member.address, fixture.address);
  // The same secrets the native build derives from the same seed.
  assert.equal(sent.member.nullifier_secret, fixture.expected.nullifier_secret);
  assert.equal(sent.body.close_key, fixture.expected.close_key);
  assert.match(sent.signature, /^[0-9a-f]{128}$/);
  // Neither the seed nor the position's closing secret is in what was sent.
  const text = JSON.stringify(sent);
  assert.ok(!text.includes(fixture.seed));
  assert.ok(!text.includes(saved_when_sent.positions[0].close_secret));

  // The wallet was saved, with the position pending, before the request left.
  assert.equal(saved_when_sent.positions[0].state, "pending");
  assert.equal(saved_when_sent.pending.kind, "trade");
  await wallet.refresh();
  // What the page is shown is what the native build shows, and it names no secret.
  assert.deepEqual(wallet.positions(), [fixture.expected.held]);
  assert.deepEqual(wallet.funds(), fixture.expected.funds.traded);
  assert.deepEqual(wallet.value(fixture.expected.position, fixture.exit), fixture.expected.value);

  // What the member hands an auditor is what the native build makes: the same close key and
  // the same signature. It names the close key, which the venue was sent, and not the closing
  // secret, and making it calls no one.
  const calls = service.calls.length;
  const shown = wallet.showPosition(fixture.expected.position, fixture.expected.challenge);
  assert.deepEqual(shown, fixture.expected.shown);
  assert.equal(shown.close_key, fixture.expected.close_key);
  assert.ok(!JSON.stringify(shown).includes(saved_when_sent.positions[0].close_secret));
  assert.equal(service.calls.length, calls);
  assert.throws(() => wallet.showPosition(fixture.expected.position, "5a5a"), (error) => error.code === "proof");
  assert.throws(() => wallet.showPosition("00".repeat(32), fixture.expected.challenge), (error) => error.code === "position");
});

test("the whole account is shown to an auditor with a proof the venue makes", async () => {
  const storage = new Storage();
  const asked = [];
  let audit = (body) => {
    asked.push(body);
    return [200, fixture.proved];
  };
  const service = venue(storage, { "POST /devnet/api/ring/audit": (body) => audit(body) });
  const wallet = await holding(storage, service);
  // The venue is sent what a proof needs, as the native build sends it: the member by their
  // address and nullifier secret, the account note opened, the auditor's value and a signature.
  const shown = await wallet.showAccount(fixture.expected.challenge);
  assert.equal(asked.length, 1);
  const ask = asked[0].ask;
  assert.deepEqual(ask.member, { address: fixture.address, nullifier_secret: fixture.expected.nullifier_secret });
  assert.equal(ask.challenge, fixture.expected.challenge);
  assert.deepEqual(Object.keys(ask.account).sort(), ["amount", "blinding", "leaf", "list"]);
  assert.match(ask.signature, /^[0-9a-f]{128}$/);
  // What the member is handed is the wallet's own but for the proof and its two roots: the
  // whole list, with the position on it, the note's nullifier, and the signature made before
  // the venue was asked.
  assert.match(shown.nullifier, /^[0-9a-f]{64}$/);
  assert.deepEqual(shown, {
    kind: "account",
    address: fixture.address,
    challenge: fixture.expected.challenge,
    list: [fixture.expected.position, ...Array(15).fill("00".repeat(32))],
    nullifier: shown.nullifier,
    ...fixture.proved,
    signature: ask.signature,
  });
  // It names no amount and none of what the venue was sent to prove with.
  const handed = JSON.stringify(shown);
  for (const kept of ["amount", "blinding", "nullifier_secret", "close_secret"]) assert.ok(!handed.includes(kept), kept);
  assert.ok(!handed.includes(ask.member.nullifier_secret));
  assert.ok(!handed.includes(ask.account.blinding));
  // For the same value it is the same ask again, and for another auditor's another signature.
  await wallet.showAccount(fixture.expected.challenge);
  assert.deepEqual(asked[1], asked[0]);
  await wallet.showAccount("5b".repeat(32));
  assert.notEqual(asked[2].ask.signature, ask.signature);
  // A value that is not 32 bytes is refused before the venue is asked.
  await assert.rejects(wallet.showAccount("5a5a"), (error) => error.code === "proof");
  assert.equal(asked.length, 3);
  // The venue's refusal reaches the page with its code, and an answer that is no proof is not
  // handed on.
  audit = () => [409, { error: "account", message: "That is not the account note that stands now." }];
  await assert.rejects(wallet.showAccount(fixture.expected.challenge), (error) => error.code === "account" && error.status === 409);
  audit = () => [200, { ...fixture.proved, proof: "33" }];
  await assert.rejects(wallet.showAccount(fixture.expected.challenge), (error) => error.code === "proof");
});

test("an account is not shown before there is one, nor while a request is in flight", async () => {
  const storage = new Storage();
  const service = venue(storage, {
    "POST /devnet/api/ring/request": () => [502, { error: "chain", message: "No clear answer.", may_land: true }],
    "GET /devnet/api/ring/request": () => [409, { error: "pending", message: "sent, no answer yet" }],
  });
  const wallet = await granted(storage, service);
  await assert.rejects(wallet.showAccount(fixture.expected.challenge), (error) => error.code === "account");
  await assert.rejects(wallet.deposit(), (error) => error.code === "chain");
  await assert.rejects(wallet.showAccount(fixture.expected.challenge), (error) => error.code === "busy");
  assert.ok(!service.calls.some((call) => call.key === "POST /devnet/api/ring/audit"));
});

test("a request the venue did not send is undone", async () => {
  const storage = new Storage();
  const service = venue(storage, {
    "POST /devnet/api/ring/request": () => {
      const id = storage.saved().pending.id;
      return [409, { error: "moved", message: "The maker's price moved.", answer: { kind: "done", id, landed: false, signature: null } }];
    },
  });
  const wallet = await granted(storage, service);
  // the deposit did not land, so the note waits again
  await assert.rejects(wallet.deposit(), (error) => error.code === "moved" && error.status === 409);
  assert.deepEqual(wallet.funds(), fixture.expected.funds.waiting);
  assert.equal(wallet.inFlight(), null);
  assert.equal(storage.saved().pending, null);
});

test("a trade that did not land leaves no position", async () => {
  const storage = new Storage();
  let refuse = false;
  const service = venue(storage, {
    "POST /devnet/api/ring/request": () => {
      if (!refuse) return service.landed();
      const id = storage.saved().pending.id;
      return [409, { error: "moved", message: "The maker's price moved.", answer: { kind: "done", id, landed: false, signature: null } }];
    },
  });
  const wallet = await funded(storage, service);
  refuse = true;
  await assert.rejects(wallet.trade(fixture.quote), (error) => error.code === "moved");
  assert.deepEqual(wallet.positions(), []);
  assert.deepEqual(wallet.funds(), fixture.expected.funds.funded);
  assert.deepEqual(storage.saved().positions, []);
});

test("one request is in flight at a time, and the tree says when it has landed", async () => {
  const storage = new Storage();
  let shown = false;
  const service = venue(storage, {
    // like a dropped connection: nothing is said of whether the request was sent
    "POST /devnet/api/ring/request": () => [502, { error: "chain", message: "No clear answer.", may_land: true }],
    "GET /devnet/api/ring/request": () => [409, { error: "pending", message: "sent, no answer yet" }],
    "POST /devnet/api/ring/leaves": (body) => [
      200,
      { leaves: Object.fromEntries(body.hashes.map((hash) => [hash, hash === fixture.grant.hash ? fixture.grant.leaf : shown ? 12 : null])) },
    ],
  });
  const wallet = await granted(storage, service);
  await assert.rejects(wallet.deposit(), (error) => error.code === "chain" && error.answer.may_land === true);
  const flying = wallet.inFlight();
  assert.equal(flying.kind, "open");
  assert.match(flying.id, /^[0-9a-f]{64}$/);
  // Nothing else can be asked for while it is.
  await assert.rejects(wallet.deposit(), (error) => error.code === "busy");
  await wallet.refresh();
  assert.match(service.calls.findLast((call) => call.key === "GET /devnet/api/ring/request").url, new RegExp(`/api/ring/request\\?id=${flying.id}$`));
  assert.equal(wallet.inFlight().id, flying.id);
  // The account note it writes is in the tree: it landed, whatever was heard of its send.
  shown = true;
  assert.equal(await wallet.refresh(), true);
  assert.equal(wallet.inFlight(), null);
  assert.deepEqual(wallet.funds(), fixture.expected.funds.funded);
});

test("a request the venue never sent is given up once its deadline is well past", async (t) => {
  const storage = new Storage();
  const service = venue(storage, {
    "POST /devnet/api/ring/request": () => [503, { error: "busy", message: "The venue is busy." }],
    "GET /devnet/api/ring/request": () => [404, { error: "unknown", message: "never sent" }],
    "POST /devnet/api/ring/leaves": (body) => [
      200,
      { leaves: Object.fromEntries(body.hashes.map((hash) => [hash, hash === fixture.grant.hash ? fixture.grant.leaf : null])) },
    ],
  });
  const wallet = await granted(storage, service);
  await assert.rejects(wallet.deposit(), (error) => error.code === "busy");
  // While it could still be sent, it may be on its way: nothing changes.
  await wallet.refresh();
  assert.equal(wallet.inFlight().kind, "open");
  assert.deepEqual(wallet.funds().waiting, "0.000000");

  // Well past its deadline it was never sent and never will be.
  const real = Date.now;
  t.after(() => { Date.now = real; });
  Date.now = () => real() + 400_000;
  assert.equal(await wallet.refresh(), true);
  assert.equal(wallet.inFlight(), null);
  assert.deepEqual(wallet.funds(), fixture.expected.funds.waiting);
  assert.equal(storage.saved().pending, null);
});

test("deadlines are kept by the chain's clock, not this device's", async () => {
  // A chain whose clock is 1,000 seconds ahead of this device's.
  const ahead = 1000;
  const chain = () => Math.floor(Date.now() / 1000) + ahead;
  const storage = new Storage();
  const service = venue(storage, { "GET /devnet/api/health": () => [200, { ok: true, clock: chain() }] });
  const wallet = await granted(storage, service);
  assert.ok(Math.abs(wallet.now() - chain()) <= 1);
  await wallet.deposit();
  await wallet.refresh();
  // A request that names no quote runs out three minutes on, by the chain's clock.
  const [{ body }] = service.sent("open");
  assert.ok(Math.abs(body.request.deadline - (chain() + 180)) <= 2, String(body.request.deadline));
  // A quote that has run out by the chain's clock is not signed, though by this device's
  // it has a quarter of an hour left.
  const stale = structuredClone(fixture.quote);
  stale.ring.deadline = chain() - 100;
  await assert.rejects(wallet.trade(stale), (error) => error.code === "expired" && error.status === undefined);
  assert.deepEqual(wallet.positions(), []);
  // And a venue that gives no clock is not one to keep time by.
  const blank = new Storage();
  const clockless = venue(blank, { "GET /devnet/api/health": () => [200, { ok: true }] });
  await assert.rejects(open(blank, clockless), (error) => error.code === "unavailable");
});

test("a close pays what the rules pay into the account", async () => {
  const storage = new Storage();
  const service = venue(storage);
  const wallet = await holding(storage, service);
  const id = fixture.expected.position;
  await wallet.close(id, fixture.exit);
  const [{ body }] = service.sent("close");
  assert.equal(body.request.body.terms.limit, 101500000);
  assert.match(body.request.signature, /^[0-9a-f]{128}$/);
  await wallet.refresh();
  const [closed] = wallet.positions();
  assert.deepEqual([closed.state, closed.exit, closed.paid, closed.can], ["closed", "101.500000", fixture.expected.value.into_account, []]);
  // 475.70 in the account, and 28.17 from the close
  assert.equal(wallet.funds().balance, "503.870000");
  // A closed position is not closed twice.
  await assert.rejects(wallet.close(id, fixture.exit), (error) => error.code === "position");
});

test("margin moves between the account and the position", async () => {
  const storage = new Storage();
  const service = venue(storage);
  const wallet = await holding(storage, service);
  const id = fixture.expected.position;
  await assert.rejects(wallet.margin(id, "thirty"), (error) => error.code === "proof");
  await assert.rejects(wallet.margin(id, "0"), (error) => error.code === "proof");
  await wallet.margin(id, "30.000000");
  const [{ body }] = service.sent("margin");
  assert.equal(body.request.body.margin_after, 30000000);
  await wallet.refresh();
  assert.equal(wallet.positions()[0].margin, "30.000000");
  assert.equal(wallet.funds().balance, "469.700000");
});

test("test USDC is taken out to an address the member names", async () => {
  const storage = new Storage();
  const service = venue(storage);
  const wallet = await holding(storage, service);
  const to = "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";
  // 475.70 is free. The position keeps its 24.
  await assert.rejects(wallet.withdraw("475.700001", to), (error) => error.code === "funds");
  await assert.rejects(wallet.withdraw("ten", to), (error) => error.code === "proof");
  await assert.rejects(wallet.withdraw("0", to), (error) => error.code === "proof");
  await assert.rejects(wallet.withdraw("1.000000", "nowhere"), (error) => error.code === "proof");
  assert.equal(wallet.inFlight(), null);
  assert.deepEqual(service.sent("withdraw"), []);

  await wallet.withdraw("100.000000", to);
  const [{ body }] = service.sent("withdraw");
  assert.deepEqual([body.request.body.amount, body.request.body.to], [100000000, to]);
  assert.match(body.request.signature, /^[0-9a-f]{128}$/);
  assert.ok(!JSON.stringify(body.request).includes(fixture.seed));
  await wallet.refresh();
  assert.equal(wallet.funds().balance, "375.700000");
  assert.equal(wallet.positions()[0].state, "open");
});

test("what a keeper left is told to the wallet and claimed", async () => {
  const storage = new Storage();
  let ended = false;
  const service = venue(storage, {
    "POST /devnet/api/ring/positions": (body) => [
      200,
      { positions: Object.fromEntries(body.positions.map((each) => [each.id, ended ? fixture.ended : null])) },
    ],
  });
  const wallet = await holding(storage, service);
  const id = fixture.expected.position;
  // The wallet asks after its open position with the key that opens it, and nothing more.
  assert.deepEqual(service.calls.findLast((call) => call.key === "POST /devnet/api/ring/positions").body, {
    address: fixture.address,
    positions: [{ id, close_key: fixture.expected.close_key }],
  });
  assert.equal(wallet.positions()[0].state, "open");

  ended = true;
  assert.equal(await wallet.refresh(), true);
  assert.deepEqual(wallet.positions(), [fixture.expected.after_keeper]);
  // A position a keeper ended is not closed by the member. It is claimed.
  await assert.rejects(wallet.close(id, fixture.exit), (error) => error.code === "position");
  await wallet.claim(id);
  const [{ body }] = service.sent("claim");
  assert.equal(body.request.body.settlement.amount, 5000000);
  await wallet.refresh();
  const [claimed] = wallet.positions();
  assert.deepEqual([claimed.state, claimed.left, claimed.can], ["claimed", "5.000000", []]);
  assert.equal(wallet.funds().balance, "480.700000");
});

test("what the wallet refuses carries a code the page can act on", async () => {
  const storage = new Storage();
  const wallet = await open(storage, venue(storage), { seed: hexBytes(fixture.seed) });
  // no account yet, and nothing waiting to make one from
  await assert.rejects(wallet.trade(fixture.quote), (error) => error.code === "account");
  await assert.rejects(wallet.deposit(), (error) => error.code === "funds");
  // a quote the maker would not fill whole has nothing to sign
  const unfilled = { ...fixture.quote };
  delete unfilled.ring;
  await assert.rejects(wallet.trade(unfilled), (error) => error.code === "quote");
  await assert.rejects(wallet.close("no-such-position", fixture.exit), (error) => error.code === "position");
  await assert.rejects(wallet.claim("no-such-position"), (error) => error.code === "position");
  assert.throws(() => wallet.value("no-such-position", fixture.exit), (error) => error.code === "position");

  // more than the account covers: 63 lots post 504 of the 500 it holds
  const full = new Storage();
  const rich = await funded(full, venue(full));
  const large = structuredClone(fixture.quote);
  large.ring.lots = "63.000";
  await assert.rejects(rich.trade(large), (error) => error.code === "funds");
  assert.deepEqual(rich.positions(), []);

  // a venue that cannot be reached, one that names another ring, and one that names no till
  const down = { fetch: async () => { throw new Error("offline"); } };
  await assert.rejects(open(new Storage(), down), (error) => error.code === "unavailable");
  const other = new Storage();
  const elsewhere = venue(other, {
    "GET /devnet/api/ring/info": () => [200, { ...fixture.info, wallet: { ...fixture.info.wallet, ring_program: "11111111111111111111111111111111" } }],
  });
  await assert.rejects(open(other, elsewhere), (error) => error.code === "instance");
  const tillless = venue(other, {
    "GET /devnet/api/ring/info": () => {
      const { till, ...rest } = fixture.info.wallet;
      return [200, { ...fixture.info, wallet: rest }];
    },
  });
  await assert.rejects(open(other, tillless), (error) => error.code === "instance");
});

test("a faucet that already served this wallet gives the same grant again", async () => {
  const storage = new Storage();
  const service = venue(storage, {
    "POST /devnet/api/ring/faucet": () => [429, { error: "faucet_wait", message: "Served less than 24 hours ago.", again_at: 1, answer: fixture.grant.answer }],
  });
  const wallet = await open(storage, service, { seed: hexBytes(fixture.seed) });
  await assert.rejects(wallet.faucet(), (error) => error.code === "faucet_wait");
  // The answer the wallet lost the first time is in its hands now.
  await wallet.refresh();
  assert.deepEqual(wallet.funds(), fixture.expected.funds.waiting);
});

test("a wallet saved by the first ring's wallet is not opened as this one", async () => {
  const storage = new Storage();
  // The first ring's wallet kept itself under another name, so this one starts afresh.
  storage.setItem("whether.devnet.wallet", JSON.stringify({ version: 1, seed: fixture.seed }));
  const wallet = await open(storage, venue(storage));
  assert.notEqual(wallet.seed(), fixture.seed);
  // And what is saved under this wallet's name must be this wallet's.
  storage.setItem(KEY, JSON.stringify({ version: 1 }));
  await assert.rejects(open(storage, venue(storage)), (error) => error.code === "wallet");
});
