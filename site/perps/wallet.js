// The visitor's key and what it signs, kept apart from the screen so it can be tested on its
// own (node --test site/test). The key is an Ed25519 pair made by the browser's own
// cryptography and marked as one that cannot be exported: this page can ask the browser to
// sign with it and can never read it. Nothing here reaches the network.

const ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

// An address as Solana writes one.
export function base58(bytes) {
  let zeros = 0;
  while (zeros < bytes.length && bytes[zeros] === 0) zeros += 1;
  let value = 0n;
  for (const byte of bytes) value = value * 256n + BigInt(byte);
  let text = "";
  while (value > 0n) {
    text = ALPHABET[Number(value % 58n)] + text;
    value /= 58n;
  }
  return "1".repeat(zeros) + text;
}

export function fromBase58(text) {
  let value = 0n;
  for (const letter of text) {
    const digit = ALPHABET.indexOf(letter);
    if (digit < 0) throw new Error("not base58");
    value = value * 58n + BigInt(digit);
  }
  const bytes = [];
  while (value > 0n) {
    bytes.unshift(Number(value % 256n));
    value /= 256n;
  }
  let zeros = 0;
  while (zeros < text.length && text[zeros] === "1") zeros += 1;
  return Uint8Array.from([...new Array(zeros).fill(0), ...bytes]);
}

export function base64(bytes) {
  let text = "";
  for (const byte of bytes) text += String.fromCharCode(byte);
  return btoa(text);
}

export function fromBase64(text) {
  return Uint8Array.from(atob(text), (letter) => letter.charCodeAt(0));
}

function same(a, b) {
  return a.length === b.length && a.every((byte, at) => byte === b[at]);
}

// A whole number as the program reads one: eight bytes, low byte first.
function i64(value) {
  const out = new Uint8Array(8);
  new DataView(out.buffer).setBigInt64(0, BigInt(value), true);
  return out;
}

// The data of the program's `trade` instruction: what the visitor asked for and nothing else.
// `lots` is in thousandths of a lot and `limit` in millionths, or null for none.
export function tradeData({ side, lots, limit }) {
  if (side !== "buy" && side !== "sell") throw new Error("the side is buy or sell");
  const none = limit === null || limit === undefined;
  return Uint8Array.from([
    11, side === "sell" ? 1 : 0, ...i64(lots),
    none ? 0 : 1, ...i64(none ? 0 : limit),
    0, ...i64(0),                       // no update is named
  ]);
}

// The data of `add_margin` and `remove_margin`. `amount` is raw test USDC.
export function marginData(kind, amount) {
  const tag = { add_margin: 12, remove_margin: 13 }[kind];
  if (!tag) throw new Error("not a margin instruction");
  return Uint8Array.from([tag, ...i64(amount)]);
}

// The data the program would be given for a request, as the page sends it to be prepared.
export function expectedData(request) {
  return request.kind === "trade" ? tradeData(request) : marginData(request.kind, request.amount);
}

// A length as Solana writes one: seven bits a byte, low bits first.
function shortLength(bytes, at) {
  let value = 0;
  for (let shift = 0; shift < 21; shift += 7) {
    if (at >= bytes.length) throw new Error("the message ends early");
    const byte = bytes[at];
    at += 1;
    value |= (byte & 0x7f) << shift;
    if ((byte & 0x80) === 0) return [value, at];
  }
  throw new Error("a length is too long");
}

// A transaction's message, read from its bytes: who signs, every account it names, and each
// instruction's program, accounts and data.
export function decodeMessage(bytes) {
  if (bytes.length < 3 || bytes[0] & 0x80) throw new Error("not a message this page reads");
  const header = { signers: bytes[0], readonlySigned: bytes[1], readonlyUnsigned: bytes[2] };
  let at = 3;
  let count;
  [count, at] = shortLength(bytes, at);
  const take = (length) => {
    if (at + length > bytes.length) throw new Error("the message ends early");
    const part = bytes.slice(at, at + length);
    at += length;
    return part;
  };
  const keys = [];
  for (let n = 0; n < count; n += 1) keys.push(take(32));
  const blockhash = take(32);
  [count, at] = shortLength(bytes, at);
  const instructions = [];
  for (let n = 0; n < count; n += 1) {
    const program = take(1)[0];
    let length;
    [length, at] = shortLength(bytes, at);
    const accounts = [...take(length)];
    [length, at] = shortLength(bytes, at);
    const data = take(length);
    if (program >= keys.length || accounts.some((index) => index >= keys.length)) {
      throw new Error("the message names an account it does not carry");
    }
    instructions.push({ program, accounts, data });
  }
  if (at !== bytes.length) throw new Error("the message has bytes after its end");
  if (header.signers > keys.length) throw new Error("the message has more signers than accounts");
  return { header, keys, blockhash, instructions };
}

const SYSTEM_PROGRAM = new Uint8Array(32);

// Is this message what the visitor asked for, and nothing more? The relayer makes the
// message, so the page checks it before the key signs:
//   - only the relayer and the visitor sign, and the relayer pays;
//   - one instruction is the perps program's, with the visitor as its first account and
//     exactly the data the page would have written for the request;
//   - any other instruction is the relayer sending the visitor lamports, and nothing else.
// So the signature can do the one thing asked and no other. Throws with the reason if not.
export function checkMessage(bytes, { me, relayer, program, data }) {
  const message = decodeMessage(bytes);
  const index = (address) => message.keys.findIndex((key) => same(key, address));
  const [mine, theirs] = [index(me), index(relayer)];
  if (theirs !== 0) throw new Error("the relayer is not the one paying");
  if (message.header.signers !== 2 || mine < 1 || mine >= 2) {
    throw new Error("someone other than you and the relayer would sign");
  }
  let asked = 0;
  for (const instruction of message.instructions) {
    const target = message.keys[instruction.program];
    if (same(target, program)) {
      asked += 1;
      if (instruction.accounts[0] !== mine) throw new Error("the instruction is not yours");
      if (!same(instruction.data, data)) throw new Error("the instruction is not the one you asked for");
    } else if (same(target, SYSTEM_PROGRAM)) {
      const transfer = instruction.data.length === 12 && instruction.data[0] === 2
        && instruction.data.slice(1, 4).every((byte) => byte === 0);
      const [from, to] = instruction.accounts;
      if (!transfer || instruction.accounts.length !== 2 || from !== theirs || to !== mine) {
        throw new Error("it does something with lamports that is not the relayer paying you");
      }
    } else {
      throw new Error("it calls a program you did not ask for");
    }
  }
  if (asked !== 1) throw new Error("it does not hold exactly the one instruction you asked for");
  return message;
}

// The visitor's wallet: the key in `store` if there is one, or a new one put there. `store`
// has `get()` and `set(pair)`, each returning a promise, and keeps the browser's own key
// objects. `subtle` is the browser's `crypto.subtle`.
export async function openWallet(store, subtle) {
  let pair = await store.get();
  let made = false;
  if (!pair) {
    // false: the private key can be used and can never be read out, by this page or any other
    pair = await subtle.generateKey({ name: "Ed25519" }, false, ["sign", "verify"]);
    await store.set(pair);
    made = true;
  }
  const publicKey = new Uint8Array(await subtle.exportKey("raw", pair.publicKey));
  return {
    made,
    publicKey,
    address: base58(publicKey),
    sign: async (bytes) => new Uint8Array(await subtle.sign({ name: "Ed25519" }, pair.privateKey, bytes)),
  };
}

// Check a prepared message against the request it was prepared for, and sign it. Returns the
// signature as the relayer takes it.
export async function signPrepared(wallet, prepared, request, info) {
  const bytes = fromBase64(prepared.message);
  checkMessage(bytes, {
    me: wallet.publicKey,
    relayer: fromBase58(info.relayer),
    program: fromBase58(info.program),
    data: expectedData(request),
  });
  return base64(await wallet.sign(bytes));
}
