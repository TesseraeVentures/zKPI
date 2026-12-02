// The zKPI Portfolio page: what the address this browser keeps the key of holds across the
// test on Solana devnet, on one page. It only reads. Each thing held links to the page it
// can be acted on from.
//
// What it shows comes from the test's three services and nowhere else: the perps relayer, for
// the address's test tokens and its perp positions; the quote service (`kpi-rfq`), for its
// stakes in contracts and options; and the vaults' service (`vaults-api`), for its holdings in
// the vaults. `data/zkpi.json` gives each index's unit. Where a service does not answer, the
// page says so and shows no figure in its place.
//
// Every position here is public, and the page says so: it shows nothing that anyone who knows
// the address could not read from devnet.

import {
  holdingRow, holdsNothing, openWallet, positionRow, shown, stakeRow, utc,
} from "./model.js";

const $ = (id) => document.getElementById(id);
// how often the services are asked while the page is in view, in milliseconds
const EVERY = 30_000;

const state = {
  wallet: null,
  data: null,       // data/zkpi.json, or null
  account: null,    // the perps relayer's answer for the address, or null while it is down
  stakes: null,     // the quote service's stakes of the address, or null while it is down
  listed: [],       // the contracts and the options the quote service lists
  vaults: null,     // the vaults' service's answer to `vaults`, or null while it is down
  holdings: [],     // what the address holds in the vaults
  ring: null,       // live Privacy Ring browser WASM wallet (read-only)
  ringFunds: null,  // latest ring.funds() snapshot
  ringPositions: [], // latest ring.positions() snapshot
  network: null,    // the cluster's name, from whichever service said it
  slot: null,
};

function el(tag, attributes = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (value === null || value === undefined || value === false) continue;
    if (name === "class") node.className = value;
    else if (name === "text") node.textContent = value;
    else if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
    else node.setAttribute(name, value === true ? "" : value);
  }
  for (const child of children) if (child) node.append(child);
  return node;
}

let toastTimer;
function toast(text, seconds = 8) {
  const node = $("toast");
  node.textContent = text;
  node.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.classList.remove("show"), seconds * 1000);
}

function short(address) {
  return `${address.slice(0, 4)}…${address.slice(-4)}`;
}

// The services and the data are the site's own, one folder up from this page.
async function ask(path, query = {}) {
  const url = new URL(`../${path}`, document.baseURI);
  for (const [name, value] of Object.entries(query)) url.searchParams.set(name, value);
  const response = await fetch(url, { cache: "no-store" });
  const answer = await response.json();
  if (!response.ok) throw new Error(answer?.message ?? "The test's service did not answer.");
  return answer;
}

// The key the perps page keeps, in the same place under the same name.
const keys = {
  open() {
    return new Promise((resolve, reject) => {
      const request = indexedDB.open("whether-perps-devnet", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("keys");
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
    });
  },
  async run(mode, action) {
    const db = await this.open();
    try {
      return await new Promise((resolve, reject) => {
        const request = action(db.transaction("keys", mode).objectStore("keys"));
        request.onsuccess = () => resolve(request.result ?? null);
        request.onerror = () => reject(request.error);
      });
    } finally {
      db.close();
    }
  },
  get() { return this.run("readonly", (store) => store.get("wallet")); },
  set(pair) { return this.run("readwrite", (store) => store.put(pair, "wallet")); },
};

// ─── drawing ─────────────────────────────────────────────────────────────────

function unitOf(market) {
  return (state.data?.markets ?? []).find((found) => found.card.id === market)?.card.unit ?? "";
}

function titles() {
  return Object.fromEntries((state.data?.markets ?? []).map((market) => [market.card.id, market.card.title]));
}

// One of the three lists: its table when it has rows, and otherwise the line that says why
// it has none.
function fill(name, rows, none) {
  $(`${name}-rows`).replaceChildren(...rows);
  $(`${name}-table`).hidden = rows.length === 0;
  $(`${name}-none`).hidden = rows.length > 0;
  $(`${name}-none`).textContent = none;
}

function drawPerps() {
  const rows = (state.account?.positions ?? []).map((position) => {
    const row = positionRow(position, unitOf(position.market));
    return el("tr", {},
      el("th", { scope: "row", class: "ticker mono", text: row.market }),
      el("td", { class: row.side === "long" ? "is-long" : "is-short", text: row.holds }),
      el("td", { text: row.entry }), el("td", { text: row.mark }), el("td", { text: row.margin }),
      el("td", { text: row.made }),
      el("td", { text: row.below ? `${row.liquidation}, and it is below it now` : row.liquidation }));
  });
  fill("perps", rows, state.account
    ? "This address holds no perp position."
    : "The perps relayer is not running. Nothing is shown in its place.");
  const balance = state.account?.balance;
  $("balance").textContent = !state.account ? "–"
    : balance === null ? shown(0n, 2)
      : Number.isSafeInteger(balance) ? shown(BigInt(balance), 2) : "–";
}

function drawStakes() {
  const rows = (state.stakes ?? []).map((stake) => {
    const row = stakeRow(stake, state.listed);
    return el("tr", {},
      el("th", { scope: "row", class: "words", text: row.where }),
      el("td", { class: "words", text: row.holds }),
      el("td", { class: "words", text: row.receives }));
  });
  fill("stakes", rows, state.stakes
    ? "This address holds no stake in a contract or an option."
    : "The quote service is not running. Nothing is shown in its place.");
}

function drawVaults() {
  const held = state.holdings.filter((holding) => holding.shares > 0 || holding.waiting > 0 || holding.asked > 0);
  const rows = held.map((holding) => {
    const vault = (state.vaults?.vaults ?? []).find((found) => found.number === holding.number) ?? null;
    const row = holdingRow(holding, vault, titles());
    return el("tr", {},
      el("th", { scope: "row", text: row.name }),
      el("td", { text: row.shares }), el("td", { text: row.worth }), el("td", { text: row.waiting }),
      el("td", { text: row.asked }), el("td", { class: "words", text: row.standing }));
  });
  fill("vaults", rows, state.vaults
    ? "This address holds nothing in a vault."
    : "The vaults' service is not running. Nothing is shown in its place.");
}

function drawRing() {
  if (!state.ring) {
    $("ring-address").textContent = "not connected";
    $("ring-balance").textContent = "0.00";
    fill("ring", [], "The Privacy Ring service is not running or this browser has no shielded account note yet.");
    return;
  }
  const f = state.ringFunds ?? { balance: "0", waiting: "0", arriving: "0" };
  const free = Number(f.balance) || 0;
  const waiting = Number(f.waiting) || 0;
  const arriving = Number(f.arriving) || 0;
  $("ring-address").textContent = short(state.ring.address());
  $("ring-address").title = state.ring.address();
  $("ring-balance").textContent = free.toFixed(2);
  const open = (state.ringPositions ?? []).filter((pos) => pos.state === "open" || pos.can?.claim);
  const rows = open.map((pos) => {
    const unit = unitOf(pos.market);
    const side = pos.side === "sell" ? "short" : "long";
    return el("tr", {},
      el("th", { scope: "row", class: "ticker mono", text: pos.market }),
      el("td", { class: side === "long" ? "is-long" : "is-short", text: `${side} ${pos.lots} lots` }),
      el("td", { text: unit ? `${Number(pos.entry).toFixed(3)} ${unit}` : Number(pos.entry).toFixed(3) }),
      el("td", { text: Number(pos.margin).toFixed(2) }),
      el("td", { class: "words", text: pos.can?.claim ? "ready to claim" : "open (shielded)" }));
  });
  const noteText = arriving > 0
    ? `${arriving.toFixed(2)} shielded test USDC arriving in the devnet pool tree. No open shielded perp position yet.`
    : waiting > 0
      ? `${waiting.toFixed(2)} shielded test USDC waiting in the pool tree. Open the Private page to move it into your account.`
      : "No open shielded perp position in this browser's Privacy Ring account.";
  fill("ring", rows, noteText);
}

function draw() {
  drawRing();
  drawPerps();
  drawStakes();
  drawVaults();
  const network = $("network");
  network.textContent = state.network ? String(state.network).toUpperCase() : "NOT RUNNING";
  network.classList.toggle("off", !state.network);
  network.classList.toggle("on", Boolean(state.network));
  const down = [
    [state.account, "the perps relayer"], [state.stakes, "the quote service"], [state.vaults, "the vaults' service"],
  ].filter(([answered]) => !answered).map(([, name]) => name);
  $("down").hidden = down.length === 0;
  $("down").textContent = down.length === 0 ? ""
    : `Not answering: ${down.join(", ")}. What ${down.length === 1 ? "it holds" : "they hold"} of this address is not shown.`;
  $("nothing").hidden = !(down.length === 0 && holdsNothing(state));
  $("read-line").textContent = state.slot ? `Read from devnet at slot ${state.slot}, at ${utc(Math.floor(Date.now() / 1000))} by this browser's clock.` : "";
}

// ─── reading ─────────────────────────────────────────────────────────────────

async function readData() {
  try {
    const response = await fetch(new URL("../data/zkpi.json", document.baseURI), { cache: "no-cache" });
    if (!response.ok) throw new Error(String(response.status));
    state.data = await response.json();
  } catch {
    // without it an index has no unit beside it
    state.data = null;
  }
  $("credits").textContent = (state.data?.credits ?? []).length === 0 ? ""
    : `History before the reader began is from Trillium: ${state.data.credits.map((credit) => `${credit.name} (${credit.licence})`).join(", ")}.`;
}

async function readRing() {
  try {
    if (!state.ring) {
      const health = await fetch(new URL("../ring/api/health", document.baseURI), { cache: "no-store" });
      if (!health.ok) return;
      const mod = await import("/ring/wallet/ring-wallet.js");
      state.ring = mod.RingWallet
        ? await mod.RingWallet.open({ base: "/ring" })
        : await mod.openRingWallet("/ring");
    }
    try { await state.ring.refresh(); } catch { /* keep cached state on transient error */ }
    state.ringFunds = state.ring.funds();
    state.ringPositions = state.ring.positions();
  } catch {
    state.ring = null;
  }
}

// Each service is asked apart, so that one that is down hides its own part and no other.
async function readAll() {
  const who = state.wallet?.address;
  if (!who) return;
  const [account, stakes, contracts, options, vaults, holdings] = await Promise.allSettled([
    ask("perps/api/account", { trader: who }),
    ask("api/stakes", { taker: who }),
    ask("api/contracts"),
    ask("api/options"),
    ask("vaults/api/vaults"),
    ask("vaults/api/holdings", { owner: who }),
  ]);
  await readRing();
  const of = (settled) => (settled.status === "fulfilled" ? settled.value : null);
  state.account = of(account);
  // only a test instance is ever shown
  const [rows, chains, strategies] = [of(contracts), of(options), of(vaults)].map((answer) => (answer?.test_tokens === true ? answer : null));
  state.stakes = rows || chains ? of(stakes)?.stakes ?? null : null;
  state.listed = [...(rows?.contracts ?? []), ...(chains?.options ?? [])];
  state.vaults = strategies;
  state.holdings = strategies ? of(holdings)?.holdings ?? [] : [];
  state.network = rows?.network ?? strategies?.network ?? null;
  state.slot = state.account?.slot ?? rows?.slot ?? strategies?.slot ?? null;
  draw();
}

async function start() {
  $("address-copy").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(state.wallet.address);
      toast(`Copied ${short(state.wallet.address)}.`);
    } catch {
      toast(state.wallet.address);
    }
  });
  await readData();
  try {
    state.wallet = await openWallet(keys, crypto.subtle);
    $("address").textContent = short(state.wallet.address);
    $("address").title = `${state.wallet.address}. Your address is public.`;
    $("address-copy").disabled = false;
  } catch {
    $("address").textContent = "this browser keeps no key";
    draw();
    return;
  }
  await readAll();
  setInterval(() => {
    if (document.visibilityState === "visible") readAll();
  }, EVERY);
}

start();
