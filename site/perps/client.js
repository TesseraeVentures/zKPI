// A small client for the test's relayer, for a desk, a partner's own system, or a page that
// embeds trading. It runs wherever JavaScript does: a browser, or Node 20 and later. It has
// no dependencies and is tested with `node --test site/test`.
//
// The rule it is built on is the screen's own: **only the client can sign.** The relayer
// prepares a transaction and pays its fee. This library checks the prepared message is the
// order that was asked for and nothing else (wallet.js), and only then asks the signer for a
// signature. An API key says who is asking. It signs nothing.
//
// A signer is `{ address, publicKey, sign(bytes) }`: the address as text, its 32 bytes, and a
// function that returns a promise of the 64-byte Ed25519 signature. `signerOf` makes one from
// a key pair the platform's own cryptography holds. How a desk keeps its key is the desk's
// business: this library never reads one.
//
// Above a single order it has two schedules, which run here because here is where the key
// is: `twap`, a size worked in equal slices over a time, and `iceberg`, a size worked one
// clip at a time while the price is inside a limit.

import { base58, base64, checkMessage, expectedData, fromBase58, fromBase64 } from "./wallet.js";

export const LOT_ONE = 1000;        // one lot, in the thousandths a size is counted in

// Why a request was not done: a code to act on, a sentence to show, and the HTTP status.
export class Refused extends Error {
  constructor(code, message, status = 0) {
    super(message);
    this.name = "Refused";
    this.code = code;
    this.status = status;
  }
}

// A signer from a key pair the platform's cryptography holds (WebCrypto's Ed25519).
export async function signerOf(pair, subtle = globalThis.crypto.subtle) {
  const publicKey = new Uint8Array(await subtle.exportKey("raw", pair.publicKey));
  return {
    publicKey,
    address: base58(publicKey),
    sign: async (bytes) => new Uint8Array(await subtle.sign({ name: "Ed25519" }, pair.privateKey, bytes)),
  };
}

export class Client {
  // `base` is where the relayer's addresses begin: the address of its /perps/ folder. `key` is
  // an API key, for a partner or a desk. `fetch` and `WebSocket` are the platform's unless given.
  constructor({ base, key = null, fetch = globalThis.fetch, WebSocket = globalThis.WebSocket } = {}) {
    if (!base) throw new Error("the client needs the relayer's address");
    this.base = new URL(String(base).endsWith("/") ? base : `${base}/`);
    this.key = key;
    this.fetch = fetch;
    this.WebSocket = WebSocket;
    this.known = null;
  }

  async ask(path, { query, body } = {}) {
    const url = new URL(`api/${path}`, this.base);
    for (const [name, value] of Object.entries(query ?? {})) url.searchParams.set(name, value);
    const headers = {};
    // the key goes in a header and never in the address, which servers write in their logs
    if (this.key) headers.authorization = `Bearer ${this.key}`;
    if (body !== undefined) headers["content-type"] = "application/json";
    let response;
    try {
      response = await this.fetch.call(globalThis, url, body === undefined
        ? { headers, cache: "no-store" }
        : { method: "POST", headers, body: JSON.stringify(body) });
    } catch {
      throw new Refused("offline", "The relayer could not be reached.");
    }
    let answer = null;
    try { answer = await response.json(); } catch { /* not JSON: said below */ }
    if (!response.ok || answer === null) {
      throw new Refused(answer?.error ?? "offline", answer?.message ?? "The relayer did not answer.", response.status);
    }
    return answer;
  }

  // ── what anyone may ask
  async info() {
    this.known ??= await this.ask("info");
    return this.known;
  }
  markets() { return this.ask("markets"); }
  account(trader) { return this.ask("account", { query: { trader } }); }
  quote({ trader, market, tenor, side, lots }) {
    return this.ask("quote", { query: { trader, market, tenor, side, lots } });
  }
  landed(signature) { return this.ask("landed", { query: { signature } }); }
  prepare(request) { return this.ask("prepare", { body: request }); }
  submit(id, signature) { return this.ask("submit", { body: { id, signature } }); }

  // ── what needs a key
  me() { return this.ask("partner/me"); }
  accounts() { return this.ask("partner/accounts"); }
  statement() { return this.ask("partner/statement"); }
  // `body` is `{ orders: [{ account, kind, market, tenor, ... }] }` for a list of different
  // orders, or `{ order: { kind, market, tenor, ... }, accounts: [...] | "all" }` for one
  // order for many accounts.
  bulkPrepare(body) { return this.ask("partner/bulk/prepare", { body }); }
  bulkSubmit(batch, signatures) { return this.ask("partner/bulk/submit", { body: { batch, signatures } }); }
  bulk(batch) { return this.ask("partner/bulk", { query: { batch } }); }

  // The stream. `markets` is "all" or a list of `{ market, tenor }`, and with a key the
  // stream also tells that key's own fills, margin changes, liquidations and orders.
  // `onMessage` is given each message as an object. It does not connect again by itself:
  // `onClose` says when it has ended, and what happened meanwhile is read with `accounts()`
  // or `account()` after connecting again.
  stream({ markets = null, onMessage = () => {}, onOpen = () => {}, onClose = () => {}, pingMs = 20000 } = {}) {
    if (!this.WebSocket) throw new Error("this platform has no WebSocket: give the client one");
    const url = new URL("api/stream", this.base);
    url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
    const socket = new this.WebSocket(url);
    const say = (message) => { if (socket.readyState === 1) socket.send(JSON.stringify(message)); };
    let pings = null;
    socket.addEventListener("open", () => {
      if (this.key) say({ op: "auth", key: this.key });
      if (markets) say({ op: "subscribe", markets });
      // the relayer drops a connection that says nothing for a minute and a half
      pings = setInterval(() => say({ op: "ping" }), pingMs);
      pings.unref?.();
      onOpen();
    });
    socket.addEventListener("message", (event) => {
      let message;
      try { message = JSON.parse(event.data); } catch { return; }
      if (message.type !== "pong") onMessage(message);
    });
    socket.addEventListener("close", () => {
      clearInterval(pings);
      onClose();
    });
    return {
      subscribe: (wanted) => say({ op: "subscribe", markets: wanted }),
      unsubscribe: (wanted) => say({ op: "unsubscribe", markets: wanted }),
      close: () => socket.close(),
    };
  }
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// Check a prepared message is the order asked for and nothing more, and sign it. Throws
// `Refused("unsigned")` with the reason if it is not, and nothing is signed.
export async function signChecked(signer, prepared, request, info) {
  const bytes = fromBase64(prepared.message);
  try {
    checkMessage(bytes, {
      me: signer.publicKey,
      relayer: fromBase58(info.relayer),
      program: fromBase58(info.program),
      data: expectedData(request),
    });
  } catch (wrong) {
    throw new Refused("unsigned", `Not signed: ${wrong.message}.`);
  }
  return base64(await signer.sign(bytes));
}

// Ask whether a transaction has landed until it has, or until `waitMs` has passed. A
// transaction the chain has not shown by then is `{ landed: false }`: it may still land.
export async function waitLanded(client, signature, { waitMs = 60000, everyMs = 700, sleep = pause, now = Date.now } = {}) {
  const until = now() + waitMs;
  for (;;) {
    const answer = await client.landed(signature);
    if (answer.landed || now() >= until) return answer;
    await sleep(everyMs);
  }
}

// One order, from asking to landing. `request` is `{ kind: "trade", market, tenor, side, lots,
// limit }`, or `{ kind: "add_margin" | "remove_margin", market, tenor, amount }`. The trader is
// the signer. It returns what became of it:
//   { status: "landed", signature, fill, preview }      the chain ran it
//   { status: "failed", signature, reason, preview }    the chain ran it and refused it: nothing changed
//   { status: "unconfirmed", signature, preview }       sent, and the chain has not shown it:
//                                                       look before sending it again
// and throws `Refused` if it was not sent at all.
export async function placeOrder(client, signer, request, options = {}) {
  const info = await client.info();
  const asked = { ...request, trader: signer.address };
  const prepared = await client.prepare(asked);
  const signature = await signChecked(signer, prepared, asked, info);
  const sent = await client.submit(prepared.id, signature);
  const result = await waitLanded(client, sent.signature, options);
  const common = { signature: sent.signature, preview: prepared.preview };
  if (!result.landed) return { status: "unconfirmed", ...common };
  if (!result.ok) return { status: "failed", reason: result.reason, error: result.error, ...common };
  return { status: "landed", fill: result.fill, slot: result.slot, ...common };
}

// A partner's hedge for many sub-accounts in one request. `body` is what `bulkPrepare` takes.
// `signers` gives each sub-account's signer: a Map from address, or a function of an address.
// Each sub-account signs its own transaction, after the same check as a single order, and
// one request sends all the signatures. It returns the relayer's last word on each order:
// `landed`, `failed`, `refused`, `expired` or `unconfirmed`, and `unsigned` for one whose
// signer was missing or whose message was not the order asked for. Nothing is sent twice,
// here or at the relayer: what did not land is the caller's to place again.
export async function placeBulk(client, signers, body, { waitMs = 150000, everyMs = 2000, sleep = pause, now = Date.now } = {}) {
  const info = await client.info();
  const signerFor = typeof signers === "function" ? signers : (address) => signers.get(address);
  const prepared = await client.bulkPrepare(body);
  const orderOf = (index, account) => (body.orders ? body.orders[index] : { ...body.order, account });
  const signatures = [];
  const unsigned = new Map();
  for (const [index, item] of prepared.items.entries()) {
    if (!item.ok) continue;
    const signer = await signerFor(item.account);
    if (!signer) {
      unsigned.set(item.id, "no signer was given for this account");
      continue;
    }
    const { account: _, ...order } = orderOf(index, item.account);
    try {
      const signature = await signChecked(signer, item, { ...order, trader: item.account }, info);
      signatures.push({ id: item.id, signature });
    } catch (wrong) {
      unsigned.set(item.id, wrong.message);
    }
  }
  let state = await client.bulkSubmit(prepared.batch, signatures);
  const refused = state.refused ?? [];
  const until = now() + waitMs;
  // an order that was never signed stays "waiting" at the relayer until its time runs out:
  // there is nothing to wait for
  const settled = (item) => !["queued", "sent"].includes(item.status);
  while (!state.items.every(settled) && now() < until) {
    await sleep(everyMs);
    state = await client.bulk(prepared.batch);
  }
  return {
    batch: prepared.batch,
    items: state.items.map((item, index) => {
      const why = unsigned.get(prepared.items[index].id);
      const preview = prepared.items[index].preview ?? null;
      return why === undefined ? { ...item, preview } : { ...item, status: "unsigned", message: why, preview };
    }),
    refused,
  };
}

// ─── schedules ───────────────────────────────────────────────────────────────

// A size split into `count` slices that add up to it exactly, in thousandths of a lot. The
// slices differ by at most one thousandth, the larger ones first.
export function slicesOf(totalLots, count) {
  if (!Number.isInteger(totalLots) || totalLots <= 0) throw new Error("the size is a whole number of thousandths, more than zero");
  if (!Number.isInteger(count) || count <= 0) throw new Error("the number of slices is a whole number, more than zero");
  if (count > totalLots) throw new Error("there are more slices than thousandths of a lot to put in them");
  const [each, over] = [Math.floor(totalLots / count), totalLots % count];
  return Array.from({ length: count }, (_, index) => each + (index < over ? 1 : 0));
}

// A size split into clips of `clipLots`, the last one what is left.
export function clipsOf(totalLots, clipLots) {
  if (!Number.isInteger(totalLots) || totalLots <= 0) throw new Error("the size is a whole number of thousandths, more than zero");
  if (!Number.isInteger(clipLots) || clipLots <= 0) throw new Error("a clip is a whole number of thousandths, more than zero");
  const clips = [];
  for (let left = totalLots; left > 0; left -= clipLots) clips.push(Math.min(clipLots, left));
  return clips;
}

// The worst price a child order may fill at: the price quoted for it, moved against the
// trader by `give`, and never past the schedule's own `limit` if it has one.
export function childLimit(side, quoted, give, limit = null) {
  const own = side === "buy" ? quoted + give : quoted - give;
  if (limit === null || limit === undefined) return own;
  return side === "buy" ? Math.min(own, limit) : Math.max(own, limit);
}

const past = (side, price, limit) => limit !== null && limit !== undefined
  && (side === "buy" ? price > limit : price < limit);

function report(side, total, children) {
  const filled = children.reduce((sum, child) => sum + (child.filled ?? 0), 0);
  const cost = children.reduce((sum, child) => sum + (child.filled ?? 0) * (child.price ?? 0), 0);
  return {
    side, total, filled, remaining: total - filled,
    // the average price of what filled, in millionths, or null if nothing did
    average: filled > 0 ? Math.round(cost / filled) : null,
    children,
  };
}

// Send one child order of a schedule and say what became of it. A child that could not be
// sent or that the chain refused changed nothing, so its size is still to do. A child that is
// unconfirmed may have filled, so the schedule cannot go on.
async function child(client, signer, order, size, limit, give, options) {
  let quote;
  try {
    quote = await client.quote({ trader: signer.address, market: order.market, tenor: order.tenor, side: order.side, lots: size });
  } catch (refused) {
    return { asked: size, status: "skipped", why: refused.code, message: refused.message };
  }
  // the house may take only part of a size: that part is what is asked for
  const lots = Math.min(size, quote.filled);
  if (lots <= 0) return { asked: size, status: "skipped", why: "refused", message: "The house would fill none of it now." };
  if (past(order.side, quote.price, limit)) {
    return { asked: size, status: "skipped", why: "limit", quoted: quote.price, message: "The price is past the limit." };
  }
  const request = {
    kind: "trade", market: order.market, tenor: order.tenor, side: order.side, lots,
    limit: childLimit(order.side, quote.price, give, limit),
  };
  let placed;
  try {
    placed = await placeOrder(client, signer, request, options);
  } catch (refused) {
    // not sent: the relayer refused it before anything was signed or handed to the chain
    if (refused.code === "unsigned") throw refused;
    return { asked: size, status: "skipped", why: refused.code, message: refused.message, quoted: quote.price };
  }
  if (placed.status === "landed") {
    return {
      asked: size, status: "landed", signature: placed.signature,
      filled: placed.fill?.lots ?? 0, price: placed.fill?.price ?? null, quoted: quote.price,
    };
  }
  return { asked: size, status: placed.status, signature: placed.signature, reason: placed.reason, quoted: quote.price };
}

// TWAP: a size worked in equal slices, one every `everyMs`.
//
//   order     { market, tenor, side, lots }, the size in thousandths of a lot
//   slices    how many child orders
//   everyMs   the time from one child to the next
//   limit     the worst price any child may fill at, in millionths (optional)
//   give      how far past its own quote a child may fill, in millionths (default 0: a child
//             fills at the price it was quoted or better)
//   carry     whether the size of a child that did not fill is added to the next (default
//             true). What is still unfilled after the last child is reported, not sent.
//   signal    an AbortSignal that stops the schedule before its next child
//   onChild   called with each child as it is done
//
// It returns `{ side, total, filled, remaining, average, children, stopped }`. `stopped` is
// null when every child had its turn, "aborted" when the signal stopped it, and
// "unconfirmed" when a child was sent and the chain did not show it: the position is then
// not known, and the schedule sends nothing more.
export async function twap(client, signer, order, {
  slices, everyMs, limit = null, give = 0, carry = true, signal = null, onChild = () => {},
  sleep = pause, now = Date.now, ...landing
} = {}) {
  const sizes = slicesOf(order.lots, slices);
  if (!(everyMs >= 0)) throw new Error("the time between slices is not a time");
  const children = [];
  const start = now();
  let owed = 0;
  let stopped = null;
  for (const [index, slice] of sizes.entries()) {
    const due = start + index * everyMs;
    if (now() < due) await sleep(due - now());
    if (signal?.aborted) {
      stopped = "aborted";
      break;
    }
    const size = slice + (carry ? owed : 0);
    const done = await child(client, signer, order, size, limit, give, { sleep, now, ...landing });
    children.push({ slice: index + 1, at: now(), ...done });
    onChild(children[children.length - 1]);
    if (done.status === "unconfirmed") {
      stopped = "unconfirmed";
      break;
    }
    owed = size - (done.filled ?? 0);
  }
  return { ...report(order.side, order.lots, children), stopped };
}

// Iceberg: a size worked one clip at a time, so that the house is never shown more than a
// clip. There is no order book for the rest to rest in: it waits here, with the client.
//
//   order      { market, tenor, side, lots }
//   clipLots   the most one child order asks for, in thousandths of a lot
//   limit      the worst price a clip may fill at, in millionths (needed: it is what the
//              rest of the size waits for)
//   pauseMs    the wait after a clip that filled, before the next (default 0)
//   pollMs     the wait before asking again when the price is past the limit, or when a clip
//              did not fill (default 5000)
//   expiresMs  how long the schedule runs at most (default an hour)
//   signal, onChild, give as for `twap`
//
// A clip the chain refused changed nothing, and the next clip is a new order at a new quote,
// still inside the limit. A clip that is unconfirmed stops the schedule, as in `twap`. It
// returns the same report, with `stopped` null when the whole size filled, and "expired"
// when the time ran out first.
export async function iceberg(client, signer, order, {
  clipLots, limit, give = 0, pauseMs = 0, pollMs = 5000, expiresMs = 3600000, signal = null,
  onChild = () => {}, sleep = pause, now = Date.now, ...landing
} = {}) {
  clipsOf(order.lots, clipLots);
  if (!Number.isFinite(limit)) throw new Error("an iceberg needs a limit: the price the rest of the size waits for");
  const children = [];
  const until = now() + expiresMs;
  let left = order.lots;
  let stopped = null;
  while (left > 0) {
    if (signal?.aborted) {
      stopped = "aborted";
      break;
    }
    if (now() >= until) {
      stopped = "expired";
      break;
    }
    const done = await child(client, signer, order, Math.min(clipLots, left), limit, give, { sleep, now, ...landing });
    // a wait for the price is not a child: only what was sent, or could not be, is kept
    if (!(done.status === "skipped" && done.why === "limit")) {
      children.push({ clip: children.length + 1, at: now(), ...done });
      onChild(children[children.length - 1]);
    }
    if (done.status === "unconfirmed") {
      stopped = "unconfirmed";
      break;
    }
    left -= done.filled ?? 0;
    if (left > 0) await sleep(done.status === "landed" && done.filled > 0 ? pauseMs : pollMs);
  }
  return { ...report(order.side, order.lots, children), stopped };
}
