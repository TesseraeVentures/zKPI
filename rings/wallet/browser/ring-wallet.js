// The member's wallet for the weather perps ring, as a page loads it.
//
// It wraps the WebAssembly module built from rings/wallet, keeps the saved wallet in the
// browser, and makes the venue's ring calls. The seed and the signing key never leave this
// script: every request is signed here, and the venue is sent the signed request.
//
// This is a test on Solana devnet with test tokens. Nothing here is worth anything.
//
//   const wallet = await RingWallet.open();            // makes a wallet, or opens the saved one
//   await wallet.faucet();                             // test USDC, as a note that waits
//   await wallet.refresh();                            // ... until the pool's tree shows it
//   await wallet.deposit();                            // into the account, which trades
//   const quote = await wallet.quote({market, tenor, side: "buy", lots: "3.000"});
//   // show wallet.notice("limit", quote.ring.limit) and wait for the member's yes
//   await wallet.trade(quote);
//   const exit = await wallet.quote({market, tenor, side: "sell", lots: "3.000", close: true});
//   await wallet.close(positionId, exit);
//
// One request is in flight at a time: each spends the member's account note and writes it
// again. A request has landed when the note it writes is in the pool's tree, whatever was or
// was not heard of its send, and `refresh` finds that out.
//
// Every deadline is on the chain's clock, which need not agree with this device's. The wallet
// asks the venue for the chain's clock and keeps time by it: `now()` is the chain's time in
// seconds, and a page counts a quote down against that.
//
// Every call that fails throws an Error with a `code` the page can act on and a `message` it
// can show. Codes: funds, account, busy, expired, moved (quote again), quote, position, margin,
// pool, proof, chain, faucet_wait, wallet, instance, unavailable.
//
// `withdraw` takes test USDC out of the account and out of the pool, to an address the member
// names. That is public: the chain shows the amount and who is paid.
//
// `showPosition` is for an auditor the member chooses: it shows that one position on the chain
// is the member's. It calls no one.
//
// `showAccount` shows the same auditor every position the account holds, and not its balance.
// It asks the venue for a proof. What it returns also gives the auditor the account note's
// nullifier, with which they can tell when the member next uses the account.

import init, { RingWallet as Core } from "./ring_wallet.js";

const STORAGE_KEY = "whether.devnet.account-wallet";
// How long a request that names no quote has to land: a deposit, a change of margin, a claim.
const REQUEST_SECONDS = 180;
// The most note hashes the venue's `leaves` call takes at once.
const MAX_LEAVES = 64;
// How long the chain's clock, as last read, is kept by before it is read again.
const CLOCK_MS = 60_000;

function failure(code, message, extra) {
  const error = new Error(message);
  error.code = code;
  if (extra) Object.assign(error, extra);
  return error;
}

export class RingWallet {
  /**
   * Opens the wallet saved in this browser, or makes a new one.
   *
   * @param {object} [options]
   * @param {string} [options.base] where the venue's calls are, "/devnet" by default
   * @param {Storage} [options.storage] where the wallet is kept, localStorage by default
   * @param {Function} [options.fetch] the fetch to call the venue with
   * @param {BufferSource} [options.wasm] the module's bytes, where they cannot be fetched
   * @param {Uint8Array} [options.seed] 32 bytes to make the wallet on, in place of new ones
   */
  static async open(options = {}) {
    const base = (options.base ?? "/devnet").replace(/\/$/, "");
    const storage = options.storage ?? globalThis.localStorage;
    const fetcher = options.fetch ?? globalThis.fetch.bind(globalThis);
    await init(options.wasm ? { module_or_path: options.wasm } : undefined);
    const wallet = new RingWallet(base, storage, fetcher);
    wallet.info = await wallet.#call("GET", "/api/ring/info");
    await wallet.#readClock();
    const saved = options.seed ? null : storage.getItem(STORAGE_KEY);
    const seed = options.seed ?? globalThis.crypto.getRandomValues(new Uint8Array(32));
    wallet.#core = Core.open(JSON.stringify(wallet.info.wallet), saved ?? undefined, seed);
    wallet.#save();
    return wallet;
  }

  #core;
  #base;
  #storage;
  #fetch;
  // The chain's clock less this device's, in seconds, and when it was read by this device's.
  #ahead = 0;
  #clockRead = -Infinity;

  constructor(base, storage, fetcher) {
    this.#base = base;
    this.#storage = storage;
    this.#fetch = fetcher;
    this.info = null;
  }

  #save() {
    this.#storage.setItem(STORAGE_KEY, this.#core.save());
  }

  async #call(method, path, body) {
    let response;
    try {
      response = await this.#fetch(this.#base + path, {
        method,
        headers: body === undefined ? {} : { "Content-Type": "application/json" },
        body: body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body),
      });
    } catch (error) {
      throw failure("unavailable", "The venue could not be reached.", { cause: error });
    }
    let answer;
    try {
      answer = await response.json();
    } catch {
      throw failure("unavailable", "The venue's answer could not be read.", { status: response.status });
    }
    if (!response.ok) {
      throw failure(answer.error ?? "unavailable", answer.message ?? "The venue refused the request.", {
        status: response.status,
        answer,
      });
    }
    return answer;
  }

  async #readClock() {
    const health = await this.#call("GET", "/api/health");
    const clock = Number(health.clock);
    if (!Number.isFinite(clock)) throw failure("unavailable", "The venue did not give the chain's clock.");
    this.#ahead = Math.floor(clock - Date.now() / 1000);
    this.#clockRead = Date.now();
  }

  // Reads the chain's clock again once what is held is a minute old, or was read before this
  // device's own clock was set back.
  async #keepTime() {
    const age = Date.now() - this.#clockRead;
    if (age < 0 || age >= CLOCK_MS) await this.#readClock();
  }

  /** The chain's time, in seconds since 1970: what every deadline here is measured against. */
  now() {
    return Math.floor(Date.now() / 1000) + this.#ahead;
  }

  /** The member's address in the pool. */
  address() {
    return this.#core.address();
  }

  /**
   * The wallet's money, in test USDC as decimal strings: `balance` is the account's, which a
   * position's margin and fee are paid from, `waiting` is in notes the tree has shown and
   * `deposit` puts into the account, and `arriving` is on its way. `has_account` and
   * `account_ready` say whether there is an account and whether it can be spent from now.
   */
  funds() {
    return JSON.parse(this.#core.funds());
  }

  /**
   * The member's positions: id, market, tenor, side, lots, entry, margin, state, and `can`,
   * what the member may do with each now (`close`, `margin`, `claim`). A closed one has `exit`
   * and `paid`, and one a keeper ended has `left`, what there is to claim.
   */
  positions() {
    return JSON.parse(this.#core.positions());
  }

  /**
   * The member's shielded KPI contracts (binaries, 3-bucket ranges, and collared options):
   * id, contract, maker, card, label, kind, side, side_name, units, cost, fee, price, state, can.
   */
  contracts() {
    return typeof this.#core.contracts === "function" ? JSON.parse(this.#core.contracts()) : [];
  }

  /** Live bidirectional link info between the Privacy Ring and program/kpi. */
  async kpiInfo() {
    return this.#call("GET", "/api/kpi/info");
  }

  /** The request that has not been answered, or null: its id, kind and deadline. */
  inFlight() {
    return JSON.parse(this.#core.in_flight());
  }

  /** What closing a position on an exit quote would move into the account, and the profit. */
  value(id, quote) {
    return JSON.parse(this.#core.value(id, JSON.stringify(quote)));
  }

  /**
   * Shows the position `id` to an auditor who chose `challenge`, 32 bytes in hex: the position's
   * close key, the member's address and the member's signature over the auditor's value. It is
   * made here and sent to no one: the member hands it to the auditor, who works out which
   * position on the chain it is and reads its terms there. The close key is not the closing
   * secret, and it says nothing of any other position.
   */
  showPosition(id, challenge) {
    return JSON.parse(this.#core.show_position(id, challenge));
  }

  /**
   * Shows the whole account to an auditor who chose `challenge`, 32 bytes in hex: the member's
   * address, every position on the account's list, and a proof that this is the account note
   * that stands, with the member's signature over the auditor's value. The account's balance
   * is not shown. The venue makes the proof, so it is sent what a proof needs, as for any
   * request. The signature is made here, before the venue is asked.
   *
   * The member hands what this returns to the auditor. It gives them the account note's
   * nullifier, so they can recognise the transaction that next spends the account note: the
   * member's next trade, close, claim, change of margin, deposit or withdrawal. They can follow
   * nothing after it. An auditor checks it soon: it holds only until the member's next request.
   * Call `refresh` first, and ask while no request is in flight.
   */
  async showAccount(challenge) {
    const asked = this.#core.ask_account(challenge);
    const proved = await this.#call("POST", "/api/ring/audit", asked);
    return JSON.parse(this.#core.shown_account(asked, JSON.stringify(proved)));
  }

  /** A notice the member must be shown, with the limit filled in where it names one. */
  notice(name, limit) {
    const text = this.info.notices[name] ?? "";
    return limit === undefined ? text : text.replace("{limit}", limit);
  }

  /** The seed, for the member to write down. Whoever holds it can spend. */
  seed() {
    return this.#core.seed();
  }

  /**
   * Brings the wallet up to date: where its notes sit in the pool's tree, what became of the
   * request in flight, and what a keeper did to its positions. A request the venue has no
   * record of is given up once its deadline is well past. Returns true if anything changed.
   * Call it on load, after each request, and every few seconds while money is arriving, a
   * request is in flight or a position is open.
   */
  async refresh() {
    await this.#keepTime();
    let changed = false;
    const hashes = JSON.parse(this.#core.missing());
    for (let at = 0; at < hashes.length; at += MAX_LEAVES) {
      const answer = await this.#call("POST", "/api/ring/leaves", { hashes: hashes.slice(at, at + MAX_LEAVES) });
      changed = this.#core.located(JSON.stringify(answer.leaves)) || changed;
    }
    const flying = this.inFlight();
    if (flying) {
      try {
        const answer = await this.#call("GET", `/api/ring/request?id=${flying.id}`);
        this.#core.settle(JSON.stringify(answer.answer));
        changed = true;
      } catch (error) {
        if (error.code === "unknown") {
          // The venue records a request before it sends it, so this one was never sent. Once
          // its deadline is well past it never will be, and what it spoke for is free again.
          changed = this.#core.forget(flying.id, this.now()) || changed;
        } else if (error.code !== "pending") {
          if (changed) this.#save();
          throw error;
        }
      }
    }
    const watch = this.#core.watch();
    if (JSON.parse(watch).positions.length > 0) {
      const told = await this.#call("POST", "/api/ring/positions", watch);
      changed = this.#core.told(JSON.stringify(told)) || changed;
    }
    if (changed) this.#save();
    return changed;
  }

  /** Asks the faucet for test USDC. A wallet already served is given the same grant again. */
  async faucet() {
    let answer;
    try {
      answer = await this.#call("POST", "/api/ring/faucet", { address: this.address() });
    } catch (error) {
      if (error.code === "faucet_wait" && error.answer?.answer) {
        this.#core.settle(JSON.stringify(error.answer.answer));
        this.#save();
      }
      throw error;
    }
    this.#core.settle(JSON.stringify(answer.answer));
    this.#save();
    return answer;
  }

  /**
   * The maker's price for a size, and under `ring` the terms a member signs. `close: true` asks
   * for the quote that closes a position: the other side, for its whole size.
   */
  async quote({ market, tenor, side, lots, close = false }) {
    const query = new URLSearchParams({ market, tenor, side, lots });
    if (close) query.set("close", "1");
    return this.#call("GET", `/api/quote?${query}`);
  }

  // Signs one request and sends it. `sign` is given the chain's time and returns the request.
  async #send(sign) {
    await this.#keepTime();
    const request = sign(this.now());
    // Saved before it is sent: a request the wallet does not remember cannot be undone.
    this.#save();
    try {
      const answer = await this.#call("POST", "/api/ring/request", request);
      this.#core.settle(JSON.stringify(answer.answer));
      this.#save();
      return answer;
    } catch (error) {
      // A refusal that says the request was not sent frees what it spoke for. One that says
      // nothing of it leaves the request in flight, and `refresh` finds out what became of it.
      if (error.answer?.answer) {
        this.#core.settle(JSON.stringify(error.answer.answer));
        this.#save();
      }
      throw error;
    }
  }

  /**
   * Puts the largest note that waits into the account, and makes the account if there is none.
   */
  async deposit() {
    return this.#send((now) => this.#core.deposit(now + REQUEST_SECONDS));
  }

  /** Opens a position on a quote. The member has been shown the limit notice and said yes. */
  async trade(quote) {
    return this.#send((now) => this.#core.trade(JSON.stringify(quote), now));
  }

  /** Closes a position on an exit quote. */
  async close(id, quote) {
    return this.#send((now) => this.#core.close(id, JSON.stringify(quote), now));
  }

  /**
   * Moves a position's margin to `marginAfter`, a decimal string of test USDC: more is taken
   * from the account, less goes back into it. The ring refuses a margin below what the rules ask.
   */
  async margin(id, marginAfter) {
    return this.#send((now) => this.#core.margin(id, marginAfter, now + REQUEST_SECONDS));
  }

  /**
   * Takes `amount`, a decimal string of test USDC, out of the account and out of the pool, to
   * the token account of the address `to`. Only the account's free balance can be taken.
   */
  async withdraw(amount, to) {
    return this.#send((now) => this.#core.withdraw(amount, to, now + REQUEST_SECONDS));
  }

  /** Takes what a keeper's ending of a position left into the account. */
  async claim(id) {
    return this.#send((now) => this.#core.claim(id, now + REQUEST_SECONDS));
  }

  /**
   * Enters a program/kpi contract (binary, 3-bucket range, or collared option) privately from
   * the member's shielded account note using a signed kpi-rfq quote leg object.
   */
  async enterContract(quote) {
    return this.#send((now) => this.#core.enter_contract(JSON.stringify(quote), now + REQUEST_SECONDS));
  }

  /**
   * Claims a settled payout (or refunds a timed-out contract) privately back into the member's
   * shielded account note. `payout` is a decimal string of test USDC ("0.000000" for a loss).
   */
  async claimContract(id, payout = "0.000000", refund = false) {
    return this.#send((now) => this.#core.claim_contract(id, String(payout), Boolean(refund), now + REQUEST_SECONDS));
  }
}
