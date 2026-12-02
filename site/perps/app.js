// The devnet test screen. It reads the chain through the test's relayer, keeps the visitor's
// key in this browser, and signs only a transaction it has checked (wallet.js). What it
// computes is in model.js, and both are tested with `node --test site/test`.
//
// The screen shows one market at a time, in one of two modes. Simple, which it opens in,
// shows a place, what is measured there, a period, a picture of the price and a ticket sized
// in test USDC. Full adds the list of markets beside it, the house's prices on each period,
// the price for a size, the market's terms and every figure of the ticket. A trade is
// reviewed before it is sent, because the key signs with no wallet window in between.
//
// A position close to liquidation is said in a strip under the header that stays until it is
// no longer so, and so is a position that got smaller without an order from this page. On a
// narrow screen the ticket is a sheet, opened by the Sell and Buy bar at the foot.

import {
  awayText, axisTicks, buttonState, catalogueOf, closingOrder, describe, digitsFor, firstMarket,
  fundingAtRoll, groupMarkets, instrumentName, kindsOf, ladderSizes, limitFor, linked,
  crossedNote, liquidationWatch, lots, lotsForAmount, lotsFromText, lotValue, marketFacts, money, moneyFromText, moveMoney, orderSentence,
  outlook, placesOf, price, pricedIndex, shortAddress, shrunk, shrunkSentence, sideText,
  signedMoney, skewAtRoll, summaryRows, tenorWords, unitLabel, unusual, watched, watchSentence, LOT_ONE, USDC,
} from "./model.js";
import { openWallet, signPrepared } from "./wallet.js";

const REFRESH_MS = 5000;        // how often the markets and the positions are read again
const QUOTE_DELAY_MS = 250;     // after the last keystroke, before a quote is asked for
const LADDER_GAP_MS = 220;      // between the questions of the price-for-a-size table
const LANDING_MS = 60000;       // how long a sent transaction is waited for
const MODEL_MS = 600000;        // how often the price file is read again
const HIDDEN_EVERY = 6;         // a tab in the background reads its positions every sixth time
const OWN_ORDER_MS = 180000;    // how long after this page's own order a change is taken to be its
const ALERTS_MOST = 3;          // how many warnings the strip under the header shows at once
const PHONE = "(max-width: 860px)";   // where the ticket is a sheet (perps.css has the same)
const SKIP_KEY = "whether-perps-skip-review";
const MODE_KEY = "whether-perps-mode";
const UNIT_KEY = "whether-perps-unit";
const MARKET_KEY = "whether-perps-market";
const SVG = "http://www.w3.org/2000/svg";

const $ = (id) => document.getElementById(id);
const state = {
  info: null, wallet: null, rows: [], account: null, running: false,
  market: null, tenor: null, side: "buy", quote: null, quoteError: "", busy: false, margin: null,
  mode: "simple",          // "simple" or "full"
  unit: "money",           // what the size is typed in: "money" or "lots"
  ladder: null,            // { key, sizes, buy: [...], sell: [...] } for the instrument on screen
  find: { text: "", kind: "" },
  catalogue: new Map(),    // the site's own names for places
  priced: new Map(),       // the price file's rows, for the model's range and the normal
  issue: "",               // the price file's date
  review: null,            // the order under review: { request, quote, row, held, why }
  skipReview: false,
  seen: null,              // the positions as last read, to tell when one got smaller
  touched: new Map(),      // when this page last sent an order in an instrument
  notices: [],             // what stays said until dismissed: { id, text }
  alerts: "",              // what the strip under the header shows now, to redraw it only on a change
  sheetFrom: null,         // what had the focus before the ticket opened as a sheet
  ring: null,              // live Privacy Ring browser WASM wallet when /ring/api/health is up
  ringFunds: null,         // latest ring.funds() snapshot
  ringPositions: [],       // latest ring.positions() snapshot
};

// ─── Privacy Ring helpers ────────────────────────────────────────────────────

const ringActive = () => Boolean(state.ring);
const ringMicros = (text) => {
  const value = Number(text);
  return Number.isFinite(value) ? Math.round(value * USDC) : 0;
};
const ringLots = (text) => {
  const value = Number(text);
  return Number.isFinite(value) ? Math.round(value * LOT_ONE) : 0;
};
const toRingLots = (units) => (units / LOT_ONE).toFixed(3);
const toRingUsdc = (units) => (units / USDC).toFixed(6);

async function initRing() {
  try {
    const response = await fetch(new URL("/ring/api/health", location.origin), { cache: "no-store" });
    if (!response.ok) return;
    const mod = await import("/ring/wallet/ring-wallet.js");
    const ring = mod.RingWallet
      ? await mod.RingWallet.open({ base: "/ring" })
      : await mod.openRingWallet("/ring");
    try { await ring.refresh(); } catch { /* initial tree sync */ }
    state.ring = ring;
    state.ringFunds = ring.funds();
    state.ringPositions = ring.positions();
  } catch {
    state.ring = null;
  }
}

function ringPositionToView(held) {
  const row = rowOf(held.market, held.tenor);
  const absLots = ringLots(held.lots);
  const signedLots = held.side === "sell" ? -absLots : absLots;
  const entry = ringMicros(held.entry);
  const margin = ringMicros(held.margin);
  const mark = row?.mark ?? entry;
  const pv = row?.point_value ?? 0;
  const pnl = pv > 0 ? (moveMoney(signedLots, mark - entry, pv) ?? 0) : 0;
  const initial = row ? Math.round((absLots / LOT_ONE) * row.initial_per_lot) : margin;
  const maintenance = row ? Math.round((absLots / LOT_ONE) * row.maintenance_per_lot) : Math.round(margin / 4);
  const equity = margin + pnl;
  let liquidation = null;
  if (pv > 0 && absLots > 0) {
    const cushion = margin - maintenance;
    const move = Math.round((cushion / ((absLots / LOT_ONE) * pv)) * USDC);
    const raw = signedLots > 0 ? entry - move : entry + move;
    const inside = !row || (raw >= row.floor && raw <= row.cap);
    liquidation = inside ? raw : null;
  }
  return {
    market: held.market,
    tenor: held.tenor,
    lots: signedLots,
    entry,
    mark,
    margin,
    pnl,
    equity,
    initial,
    maintenance,
    liquidation,
    liquidatable: equity < maintenance,
    ringId: held.id,
    ringCan: held.can ?? {},
    ringState: held.state,
    isPrivate: true,
  };
}

function downloadPositionProof(position) {
  if (!state.ring || !position.ringId) return;
  try {
    const bytes = crypto.getRandomValues(new Uint8Array(32));
    const challenge = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
    const proof = state.ring.showPosition(position.ringId, challenge);
    const blob = new Blob([JSON.stringify({ challenge, statement: proof }, null, 2)], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `zkpi-position-proof-${position.market.toLowerCase()}.json`;
    link.click();
    URL.revokeObjectURL(url);
    toast(`Selective auditor proof downloaded for ${position.market}.`);
  } catch (err) {
    toast(err?.message || "Could not generate position proof.");
  }
}

// ─── the relayer ─────────────────────────────────────────────────────────────

class Refused extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

async function ask(path, { query, body } = {}) {
  const url = new URL(`api/${path}`, document.baseURI);
  for (const [name, value] of Object.entries(query ?? {})) url.searchParams.set(name, value);
  let response;
  try {
    response = await fetch(url, body === undefined ? { cache: "no-store" } : {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
    });
  } catch {
    throw new Refused("offline", "The test's relayer could not be reached.");
  }
  let answer = null;
  try { answer = await response.json(); } catch { /* not JSON: said below */ }
  if (!response.ok || answer === null) {
    throw new Refused(answer?.error ?? "offline", answer?.message ?? "The test's relayer did not answer.");
  }
  return answer;
}

// ─── the visitor's key, kept by the browser ──────────────────────────────────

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

// What the visitor has chosen, kept in this browser: the mode, the unit of a size, the
// market they were on, and whether to send without the review. A browser that keeps nothing
// starts each time in simple mode and reviews every order.
const kept = {
  read(key) {
    try { return localStorage.getItem(key); } catch { return null; }
  },
  write(key, value) {
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, value);
    } catch { /* not kept */ }
  },
};

// ─── small things ────────────────────────────────────────────────────────────

function el(tag, attributes = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (name === "class") node.className = value;
    else if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
    else if (value !== false && value !== null && value !== undefined) node.setAttribute(name, value === true ? "" : value);
  }
  node.append(...children.filter((child) => child !== null && child !== undefined));
  return node;
}

let toastTimer = 0;
function toast(text) {
  const node = $("toast");
  node.textContent = text;
  node.classList.add("show");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => node.classList.remove("show"), 8000);
}

function note(id, text, warn = false) {
  const node = $(id);
  node.textContent = text;
  node.classList.toggle("warn", warn);
}

const rowOf = (market, tenor) => state.rows.find((row) => row.market === market && row.tenor === tenor) ?? null;
const selected = () => rowOf(state.market, state.tenor);
const ofMarket = () => state.rows.filter((row) => row.market === state.market).sort((a, b) => a.days - b.days);
const digits = () => digitsFor(ofMarket());
const heldIn = (market, tenor) => (state.account?.positions ?? [])
  .find((position) => position.market === market && position.tenor === tenor) ?? null;
const inMoney = () => state.mode === "simple" || state.unit === "money";
const named = (market) => describe(market, state.catalogue);
const modelOf = (market, tenor) => state.priced.get(`${market}|${tenor}`) ?? null;
// the market's typical daily move, in the index's unit, where the price file gives one
const dailyMoveOf = (found) => modelOf(found.market, found.tenor)?.daily_move ?? null;
const instrument = (market, tenor) => {
  const here = named(market);
  return [here.place, here.measure, tenorWords(tenor)].filter(Boolean).join(" · ");
};
const phone = matchMedia(PHONE);
const title = document.title;

// The size typed, in thousandths of a lot, or null. A sum of test USDC is the lots it covers.
function sizeTyped() {
  const most = state.info?.max_lots ?? 0;
  if (!inMoney()) return lotsFromText($("size").value, most);
  const amount = moneyFromText($("size").value);
  return amount === null ? null : lotsForAmount(amount, selected(), most);
}

function svg(tag, attributes = {}, ...children) {
  const node = document.createElementNS(SVG, tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (name.startsWith("on")) node.addEventListener(name.slice(2), value);
    else if (value !== null && value !== undefined) node.setAttribute(name, value);
  }
  node.append(...children.filter((child) => child !== null && child !== undefined));
  return node;
}
const withUnit = (value, row, places) => `${price(value, places)} ${unitLabel(row?.unit)}`.trim();

// Put these children in a node, leaving out what is not there. (`replaceChildren` itself
// writes the word "null" for a null.)
function fill(node, ...children) {
  node.replaceChildren(...children.filter((child) => child !== null && child !== undefined));
}

function facts(rows) {
  return rows.map((row) => el(
    "div", { class: `fact ${row.tone ?? ""}`.trim() },
    el("dt", {}, row.label), el("dd", { class: "mono" }, row.text),
  ));
}

// ─── drawing ─────────────────────────────────────────────────────────────────

function drawStatus(running, why = "") {
  state.running = running;
  const badge = $("network");
  badge.textContent = running
    ? (ringActive() ? `${state.info.network.toUpperCase()} · RING` : state.info.network.toUpperCase())
    : "NOT RUNNING";
  badge.className = `venue mono ${running ? "on" : "off"}`;
  const down = $("down");
  down.hidden = running;
  down.textContent = running ? "" : `Not running: the prices below are not live. ${why}`.trim();
  document.body.classList.toggle("not-live", !running);
}

function drawMode() {
  document.body.classList.toggle("mode-simple", state.mode === "simple");
  document.body.classList.toggle("mode-full", state.mode === "full");
  for (const mode of ["simple", "full"]) {
    $(`mode-${mode}`).classList.toggle("on", state.mode === mode);
    $(`mode-${mode}`).setAttribute("aria-pressed", String(state.mode === mode));
  }
}

// What is folded in simple mode and open in full. Set when the mode is, and left as the
// visitor puts it after that.
function foldForMode() {
  $("more").open = state.mode === "full";
  $("about").open = state.mode === "full";
}

// The strip under the header: the positions close to liquidation, the nearest first, and
// what has been noticed and not yet dismissed. It is rebuilt only when what it says changes,
// so that a screen reader is told once.
function drawAlerts() {
  const items = watched(state.account?.positions, dailyMoveOf).map(({ position, watch }) => {
    const places = digitsFor(state.rows.filter((row) => row.market === position.market));
    const unit = state.rows.find((row) => row.market === position.market)?.unit;
    return { kind: watch.level, position, text: watchSentence(instrument(position.market, position.tenor), watch, unit, places) };
  }).concat(state.notices.map((notice) => ({ kind: "notice", notice, text: notice.text })));
  const warned = items.some((item) => item.kind !== "notice");
  document.title = warned ? `Close to liquidation · ${title}` : title;
  const key = items.map((item) => `${item.kind}|${item.text}`).join("\n");
  if (key === state.alerts) return;
  state.alerts = key;
  const host = $("alerts");
  host.hidden = items.length === 0;
  const shown = items.slice(0, ALERTS_MOST);
  fill(
    host,
    ...shown.map((item) => el(
      "div", { class: `alert is-${item.kind}` },
      el("p", { class: "alert-text" }, item.text),
      el("div", { class: "alert-actions" }, ...(item.notice
        ? [el("button", { class: "mini", type: "button", onclick: () => dismiss(item.notice) }, "Dismiss")]
        : [
          el("button", { class: "mini", type: "button", onclick: () => openMargin(item.position) }, "Add margin"),
          el("button", { class: "mini", type: "button", onclick: () => pick(item.position.market, item.position.tenor) }, "Show it"),
        ])),
    )),
    items.length > shown.length
      ? el("p", { class: "alert-more small" }, `${items.length - shown.length} more: see your positions.`)
      : null,
  );
}

function drawAbout() {
  const row = selected();
  const rows = row ? marketFacts(row.market, row.tenor, state.catalogue, modelOf(row.market, row.tenor)) : [];
  $("about").hidden = rows.length === 0;
  $("about-facts").replaceChildren(...rows.map((fact) => el(
    "div", { class: "about-fact" }, el("dt", {}, fact.label), el("dd", {}, fact.text),
  )));
}

function drawWallet() {
  const { wallet, account, info, ring, ringFunds } = state;
  if (ring) {
    const addr = ring.address();
    const free = ringMicros(ringFunds?.balance ?? "0");
    const waiting = Number(ringFunds?.waiting ?? 0);
    const arriving = Number(ringFunds?.arriving ?? 0);
    $("address").textContent = shortAddress(addr);
    $("address").title = `${addr} (Privacy Ring shielded identity)`;
    $("address-copy").disabled = false;
    $("balance").textContent = money(free);
    $("key-state").textContent = "Privacy Ring (shielded)";
    const button = $("faucet");
    button.disabled = state.busy || !state.running || arriving > 0;
    if (arriving > 0) {
      button.textContent = "Shielding in pool…";
      note("faucet-note", `${arriving.toFixed(2)} shielded test USDC arriving in the devnet pool tree…`);
    } else if (waiting > 0) {
      button.textContent = `Shield ${waiting.toFixed(0)} into account`;
      note("faucet-note", `${waiting.toFixed(2)} shielded test USDC waiting in pool tree. Click to move into your private trading account.`);
    } else {
      button.textContent = "Get 500 shielded test USDC";
      note("faucet-note", ringFunds?.has_account
        ? "Private trading active through the Privacy Ring (BN254 Groth16 proofs on devnet)."
        : "Click Get 500 shielded test USDC to open your private trading account on devnet.");
    }
    return;
  }
  $("address").textContent = wallet ? shortAddress(wallet.address) : "no address";
  $("address").title = wallet ? wallet.address : "";
  $("address-copy").disabled = !wallet;
  $("balance").textContent = account ? money(account.balance ?? 0) : "–";
  $("key-state").textContent = wallet ? "in this browser" : "not made";
  const button = $("faucet");
  button.disabled = !wallet || !info || state.busy || !state.running;
  if (info) button.textContent = `Get ${money(info.faucet_tokens, 0)} test USDC`;
}

// A row of buttons of which one is on.
function chips(id, items, isOn, onPick, more = () => null) {
  $(id).replaceChildren(...items.map((item) => el(
    "button",
    {
      class: `chip ${isOn(item) ? "on" : ""} ${item.dim ? "dim" : ""}`.trim(), type: "button",
      "aria-pressed": String(isOn(item)), "aria-label": item.say ?? null, title: item.title ?? null,
      onclick: () => onPick(item),
    },
    el("span", { class: "chip-word" }, item.label), more(item),
  )));
}

function drawInstrument() {
  const here = state.market ? named(state.market) : null;
  $("place-name").textContent = here ? here.place : "No market yet";
  $("place-region").textContent = here?.region ?? "";
  const groups = groupMarkets(state.rows);
  const place = here
    ? placesOf(groups, state.catalogue).find((found) => found.place === here.place && found.region === here.region)
    : null;
  // When each market has its own place (zKPI indices), show every live contract as a 1-click
  // switcher chip right at the top so traders never have to open a dialog to switch markets.
  const switcherItems = (place?.markets?.length ?? 0) > 1
    ? place.markets.map((market) => ({
      label: market.measure, market: market.market, tenors: market.tenors,
      held: market.tenors.some((row) => heldIn(row.market, row.tenor)),
    }))
    : groups.map((group) => {
      const desc = named(group.market);
      return {
        label: group.market,
        title: desc.place || group.market,
        say: `${group.market}${desc.place ? `: ${desc.place}` : ""}`,
        market: group.market,
        tenors: group.tenors,
        held: group.tenors.some((row) => heldIn(row.market, row.tenor)),
      };
    });
  chips(
    "measures",
    switcherItems,
    (item) => item.market === state.market,
    (item) => pick(item.market, (item.tenors.find((row) => row.tenor === state.tenor) ?? item.tenors[0]).tenor),
    (item) => (item.held ? el("span", { class: "chip-held", title: "You hold a position here" }, "●") : null),
  );
  const places = digits();
  chips(
    "periods",
    ofMarket().map((row) => ({
      label: tenorWords(row.tenor), row, dim: row.paused,
      say: `${tenorWords(row.tenor)}: sell at ${price(row.sell, places)}, buy at ${price(row.buy, places)}${heldIn(row.market, row.tenor) ? ", you hold a position" : ""}`,
    })),
    (item) => item.row.tenor === state.tenor,
    (item) => pick(item.row.market, item.row.tenor),
    (item) => el(
      "span", { class: "chip-extra" },
      heldIn(item.row.market, item.row.tenor) ? el("span", { class: "chip-held", "aria-hidden": "true" }, "●") : null,
      el("span", { class: "chip-prices mono only-full", "aria-hidden": "true" },
        el("span", { class: "chip-sell" }, price(item.row.sell, places)),
        el("span", { class: "chip-gap" }, " / "),
        el("span", { class: "chip-buy" }, price(item.row.buy, places))),
    ),
  );
}

// The places and their measures, as the list beside the page (full mode) and the sheet the
// place's name opens both show them. A measure is a button: one press chooses the market.
function drawPlaces(listId, kindsId) {
  const groups = groupMarkets(state.rows);
  const kind = (value, label) => el(
    "button",
    {
      class: `kind ${state.find.kind === value ? "on" : ""}`.trim(), type: "button",
      "aria-pressed": String(state.find.kind === value),
      onclick: () => { state.find.kind = value; drawFinders(); },
    },
    label,
  );
  $(kindsId).replaceChildren(kind("", "All"), ...kindsOf(groups).map((found) => kind(found.kind, found.measure)));
  const places = placesOf(groups, state.catalogue, state.find.text, state.find.kind);
  $(listId).replaceChildren(...(places.length ? places.map((place) => el(
    "li", { class: "place-row" },
    el("div", { class: "place-row-name" }, place.place, place.region ? el("span", { class: "place-row-region" }, place.region) : null),
    el("div", { class: "place-row-measures" }, ...place.markets.map((market) => el(
      "button",
      {
        class: `measure-pick ${market.market === state.market ? "on" : ""}`.trim(), type: "button",
        "aria-label": `${place.place}, ${market.measure}`,
        onclick: () => choose(market),
      },
      market.measure,
      market.tenors.some((row) => heldIn(row.market, row.tenor)) ? el("span", { class: "chip-held", title: "You hold a position here" }, " ●") : null,
    ))),
  )) : [el("li", { class: "place-none small" }, "No market matches that.")]));
}

function drawFinders() {
  if (state.mode === "full") drawPlaces("side-list", "side-kinds");
  if ($("places").open) drawPlaces("places-list", "places-kinds");
}

// The picture of the market: its periods across, the index up. The house's mark is the line,
// its two prices the marks either side, and behind them the model's range and the normal
// where the price file has them. A period is chosen by pressing its column.
function drawChart() {
  const host = $("chart");
  const rows = ofMarket();
  const view = outlook(rows, state.priced);
  if (!view) {
    host.replaceChildren();
    host.removeAttribute("aria-label");
    $("legend").replaceChildren();
    return;
  }
  const [width, height, left, right, top, bottom] = [720, 250, 46, 14, 12, 26];
  const step = (width - left - right) / view.points.length;
  const x = (index) => left + step * (index + 0.5);
  const y = (value) => top + (height - top - bottom) * (1 - (value - view.low) / (view.high - view.low));
  const line = (values) => values
    .map((value, index) => (value === null ? null : `${x(index).toFixed(1)},${y(value).toFixed(1)}`));
  const path = (values) => {
    let text = "";
    let pen = false;
    for (const point of line(values)) {
      if (point === null) { pen = false; continue; }
      text += `${pen ? "L" : "M"}${point} `;
      pen = true;
    }
    return text.trim();
  };
  // a band between two lines, over each run of periods that has both
  const band = (lows, highs) => {
    const shapes = [];
    let run = [];
    const close = () => {
      if (run.length > 1) {
        const up = run.map((index) => `${x(index).toFixed(1)},${y(highs[index]).toFixed(1)}`);
        const down = run.slice().reverse().map((index) => `${x(index).toFixed(1)},${y(lows[index]).toFixed(1)}`);
        shapes.push(`M${up.join(" L")} L${down.join(" L")} Z`);
      } else if (run.length === 1) {
        const [index] = run;
        shapes.push(`M${(x(index) - 6).toFixed(1)},${y(highs[index]).toFixed(1)} h12 V${y(lows[index]).toFixed(1)} h-12 Z`);
      }
      run = [];
    };
    lows.forEach((low, index) => {
      if (low !== null && highs[index] !== null) run.push(index);
      else close();
    });
    close();
    return shapes.join(" ");
  };
  const col = (name) => view.points.map((point) => point[name]);
  const places = digits();
  const chosen = view.points.findIndex((point) => point.tenor === state.tenor);
  const ticks = axisTicks(view.low, view.high, 4);
  const tickDigits = ticks.some((tick) => !Number.isInteger(tick)) ? Math.max(1, Math.min(places, 2)) : 0;
  const parts = [
    ...ticks.flatMap((tick) => [
      svg("line", { class: "grid", x1: left, x2: width - right, y1: y(tick), y2: y(tick) }),
      svg("text", { class: "tick", x: left - 8, y: y(tick) + 3, "text-anchor": "end" }, tick.toLocaleString("en-US", { minimumFractionDigits: tickDigits, maximumFractionDigits: tickDigits })),
    ]),
    chosen >= 0 ? svg("rect", { class: "chosen", x: left + step * chosen, y: top, width: step, height: height - top - bottom }) : null,
    view.ranged ? svg("path", { class: "band-wide", d: band(col("low"), col("high")) }) : null,
    view.ranged ? svg("path", { class: "band", d: band(col("lower"), col("upper")) }) : null,
    view.normal ? svg("path", { class: "normal", d: path(col("normal")) }) : null,
    svg("path", { class: "fair-line", d: path(col("mark")) }),
    ...view.points.flatMap((point, index) => [
      point.sell === null ? null : svg("line", { class: "touch sell", x1: x(index) - 7, x2: x(index) + 7, y1: y(point.sell), y2: y(point.sell) }),
      point.buy === null ? null : svg("line", { class: "touch buy", x1: x(index) - 7, x2: x(index) + 7, y1: y(point.buy), y2: y(point.buy) }),
      point.mark === null ? null : svg("circle", { class: `dot ${index === chosen ? "on" : ""}`.trim(), cx: x(index), cy: y(point.mark), r: 3.2 }),
      svg("text", { class: `xtick ${index === chosen ? "on" : ""}`.trim(), x: x(index), y: height - 8, "text-anchor": "middle" }, point.tenor),
    ]),
    // on top of everything: a column a period wide, to press
    ...view.points.map((point, index) => svg(
      "rect",
      { class: "press", x: left + step * index, y: top, width: step, height: height - top, onclick: () => pick(state.market, point.tenor) },
      svg("title", {}, tenorWords(point.tenor)),
    )),
  ];
  host.replaceChildren(svg("svg", { viewBox: `0 0 ${width} ${height}`, preserveAspectRatio: "xMidYMid meet" }, ...parts));
  const here = named(state.market);
  host.setAttribute("aria-label", `The house's price of ${here.measure.toLowerCase()} in ${here.place} over each period, from ${tenorWords(view.points[0].tenor)} to ${tenorWords(view.points.at(-1).tenor)}.`);
  const key = (kind, text) => el("span", { class: `key ${kind}` }, text);
  fill(
    $("legend"),
    key("fair-key", "HOUSE'S MARK"),
    key("touch-key", "SELL AND BUY"),
    view.normal ? key("normal-key", "NORMAL FOR THE PERIOD") : null,
    view.ranged ? key("band-key", "MODEL, MIDDLE HALF") : null,
    view.ranged ? key("wide-key", "MODEL, 5% TO 95%") : null,
    state.issue && (view.ranged || view.normal) ? el("span", { class: "legend-date" }, `MODEL OF ${state.issue}`) : null,
  );
}

function drawQuote() {
  const row = selected();
  const places = digits();
  const unit = unitLabel(row?.unit);
  const here = row ? named(row.market) : null;
  $("quote-name").textContent = here ? [here.measure, tenorWords(row.tenor)].filter(Boolean).join(" · ") : "–";
  $("quote-unit").textContent = unit ? `IN ${unit}` : "";
  $("touch-sell").textContent = row ? price(row.sell, places) : "–";
  $("touch-buy").textContent = row ? price(row.buy, places) : "–";
  $("touch-mark").textContent = row ? price(row.mark, places) : "–";
  let text = "";
  const several = Array.isArray(row?.makers) && row.makers.length > 1;
  if (row?.paused) {
    text = several
      ? "Every maker has paused this market. A position can still be reduced."
      : "The house has paused this market. A position can still be reduced.";
  } else if (row && (!Number.isFinite(row.buy) || !Number.isFinite(row.sell))) {
    text = several ? "No maker is quoting both sides of this now." : "The house is not quoting this now.";
  }
  const warn = Boolean(text);
  // makers so far apart that the buy price is below the sell price: said, so it does not look wrong
  if (!text && row) text = crossedNote(row) ?? "";
  if (!text && several) {
    text = `${row.makers.length} makers quote this market. An order goes to the best price for its size, and a close to the maker of the position.`;
  }
  note("quote-note", text, warn);
  drawChart();

  const model = row ? state.priced.get(`${row.market}|${row.tenor}`) : null;
  const range = model?.quantiles;
  const figure = (value) => `${price(Math.round(value * 1_000_000), places)}${unit ? ` ${unit}` : ""}`;
  const said = [];
  if (Number.isFinite(model?.normal)) said.push(`normal for the period ${figure(model.normal)}`);
  if (Number.isFinite(range?.["0.05"]) && Number.isFinite(range?.["0.95"])) {
    said.push(`the model puts it between ${figure(range["0.05"])} and ${figure(range["0.95"])} nine times in ten`);
  }
  $("outlook-line").textContent = said.length
    ? `${tenorWords(row.tenor).replace(/^1 /, "The coming ").replace(/^(\d+) /, "The coming $1 ")}: ${said.join(", ")}.`
    : "";
  $("bar-sell-price").textContent = row ? price(row.sell, places) : "–";
  $("bar-buy-price").textContent = row ? price(row.buy, places) : "–";
  drawAbout();
  if (state.mode === "full") drawDepth();
}

function drawDepth() {
  const row = selected();
  const places = digits();
  const ladder = state.ladder?.key === ladderKey() ? state.ladder : null;
  const sizes = ladderSizes(state.info?.max_lots ?? 0);
  const cell = (quote, kind) => {
    if (!quote) return el("td", { class: "mono muted" }, "…");
    if (quote.error) return el("td", { class: "mono muted" }, "not now");
    return el(
      "td", { class: `mono ${kind}` },
      price(quote.price, places),
      quote.refused > 0 ? el("span", { class: "muted" }, ` for ${lots(quote.filled)}`) : null,
    );
  };
  $("ladder").tBodies[0].replaceChildren(...sizes.map((size, index) => el(
    "tr", {},
    el("th", { scope: "row", class: "mono" }, lots(size)),
    cell(ladder?.sell[index], "sell"),
    cell(ladder?.buy[index], "buy"),
  )));
  const terms = [];
  if (row) {
    const value = lotValue(row);
    const unit = unitLabel(row.unit) || "unit";
    if (value !== null) terms.push({ label: `One lot, for each 1 ${unit}`, text: `${money(value)} test USDC` });
    terms.push({ label: "Margin a lot, to open", text: `${money(row.initial_per_lot)} test USDC` });
    terms.push({ label: "Margin a lot, to stay open", text: `${money(row.maintenance_per_lot)} test USDC` });
    terms.push({ label: "Fee a lot", text: `${money(row.fee_per_lot)} test USDC` });
    const roll = fundingAtRoll(LOT_ONE, row);
    if (roll !== null) {
      terms.push({
        label: "Funding a lot at the next roll",
        text: roll === 0 ? "none" : `${roll > 0 ? "buyer pays" : "seller pays"} ${money(Math.abs(roll))} test USDC`,
      });
    }
    const skew = skewAtRoll(LOT_ONE, row);
    if (skew !== null) {
      terms.push({
        label: "Of that, for the side the book leans to",
        text: `${skew > 0 ? "buyers pay" : "sellers pay"} ${money(Math.abs(skew))} test USDC at the open interest now`,
      });
    }
  }
  $("terms").replaceChildren(...facts(terms));
}

function drawTicket() {
  const row = selected();
  $("ticket-market").textContent = row ? tenorWords(row.tenor).toUpperCase() : "";
  for (const side of ["buy", "sell"]) {
    $(side).classList.toggle("on", state.side === side);
    $(side).setAttribute("aria-pressed", String(state.side === side));
  }
  const money_ = inMoney();
  $("size-label").textContent = money_ ? "TEST USDC TO PUT IN" : "LOTS";
  for (const [id, on] of [["unit-money", money_], ["unit-lots", !money_]]) {
    $(id).classList.toggle("on", on);
    $(id).setAttribute("aria-pressed", String(on));
  }
  const balance = state.account?.balance;
  const quick = money_
    ? [100, 250, 500].map((sum) => ({ label: String(sum), value: String(sum) }))
      .concat(Number.isFinite(balance) && balance >= USDC ? [{ label: "All", value: (Math.floor(balance / 10_000) / 100).toFixed(2) }] : [])
    : [1, 5, 10].map((count) => ({ label: String(count), value: String(count) }));
  chips("size-chips", quick, (item) => $("size").value.trim() === item.value, (item) => {
    $("size").value = item.value;
    askQuote();
  });

  const value = lotValue(row);
  const size = sizeTyped();
  const unit = unitLabel(row?.unit) || "unit";
  let about = "";
  if (row && value !== null) {
    about = size !== null
      ? `${lots(size)} ${size === LOT_ONE ? "lot" : "lots"}: ${money(Math.round((size / LOT_ONE) * value))} test USDC for each 1 ${unit} the price moves.`
      : `${money(row.initial_per_lot)} test USDC of margin a lot. One lot is ${money(value)} test USDC for each 1 ${unit}.`;
  }
  $("size-note").textContent = about;

  const held = row ? heldIn(row.market, row.tenor) : null;
  const rows = state.quote ? summaryRows(state.quote, row, state.side, held, digits(), dailyMoveOf(row)) : [];
  $("facts").replaceChildren(...facts(rows.filter((fact) => fact.key)));
  $("facts-more").replaceChildren(...facts(rows.filter((fact) => !fact.key)));
  $("more").hidden = !rows.some((fact) => !fact.key);

  const why = state.quote ? unusual(state.quote, row, state.side, balance) : [];
  const typed = $("size").value;
  const button = buttonState({
    running: state.running, wallet: state.wallet, row, sizeText: typed, size,
    quote: state.quote, quoteError: state.quoteError, balance,
    busy: state.busy, side: state.side, skipReview: state.mode === "full" && state.skipReview, forced: why.length > 0,
  });
  const trade = $("trade");
  // a size typed as a sum of test USDC is spoken of as a sum
  const asSum = { "Type a size": "Type a sum", "That is not a size": moneyFromText(typed) === null ? "That is not a sum" : "That sum is too small" };
  trade.textContent = money_ ? (asSum[button.label] ?? button.label) : button.label;
  trade.disabled = !button.enabled;
  $("skip-review").checked = state.skipReview;
}

// How much of the room a position starts with is left, as a bar.
function roomBar(watch) {
  if (watch.share === null) return null;
  const [width, height] = [64, 5];
  const left = Math.round(watch.share * 100);
  return svg(
    "svg", { class: `room-bar is-${watch.level}`, viewBox: `0 0 ${width} ${height}`, width, height, role: "img", "aria-label": `${left}% of its starting room left` },
    svg("title", {}, `${left}% of the room a position starts with is left before liquidation.`),
    svg("rect", { class: "room-track", width, height }),
    svg("rect", { class: "room-left", width: Math.max(watch.share > 0 ? 2 : 0, width * watch.share), height }),
  );
}

function drawPositions() {
  const positions = state.account?.positions ?? [];
  const body = $("positions").tBodies[0];
  // what is being typed into the margin form outlives the redraw
  const typing = $("margin-amount");
  const typed = typing ? { text: typing.value, focus: document.activeElement === typing } : null;
  const rows = [];
  for (const position of positions) {
    const places = digitsFor(state.rows.filter((row) => row.market === position.market));
    const open = position.ringId
      ? state.margin?.ringId === position.ringId
      : (state.margin?.market === position.market && state.margin?.tenor === position.tenor);
    const watch = liquidationWatch(position, dailyMoveOf(position));
    const away = awayText(watch, state.rows.find((row) => row.market === position.market)?.unit, places);
    rows.push(el(
      "tr", {},
      el("th", { scope: "row" }, el(
        "button", { class: "link", type: "button", onclick: () => pick(position.market, position.tenor) },
        instrument(position.market, position.tenor),
      ), position.isPrivate ? el("span", { class: "tag" }, " PRIVATE") : null),
      el("td", { class: "mono" }, sideText(position.lots)),
      el("td", { class: "mono col-full" }, price(position.entry, places)),
      el("td", { class: "mono col-full" }, price(position.mark, places)),
      el("td", { class: `mono ${position.pnl < 0 ? "loss" : "gain"}` }, signedMoney(position.pnl)),
      el("td", { class: "mono col-full" }, money(position.margin)),
      el("td", { class: `mono liq is-${watch.level}` },
        el("span", { class: "liq-price" }, Number.isFinite(position.liquidation) ? price(position.liquidation, places) : "no price"),
        position.liquidatable ? el("span", { class: "tag" }, " may be liquidated now") : null,
        el("span", { class: "liq-room" }, roomBar(watch), away ? el("span", { class: "liq-away" }, away) : null)),
      el("td", {}, el(
        "div", { class: "actions" },
        position.isPrivate ? el("button", { class: "mini col-full", type: "button", disabled: state.busy, onclick: () => downloadPositionProof(position) }, "Proof") : null,
        position.ringCan?.claim ? el("button", { class: "mini", type: "button", disabled: state.busy || !state.running, onclick: () => send({ kind: "ring_claim", market: position.market, tenor: position.tenor, ringId: position.ringId }) }, "Claim") : null,
        el("button", { class: "mini col-full", type: "button", disabled: state.busy, onclick: () => toggleMargin(position) }, "Margin"),
        el("button", { class: "mini", type: "button", disabled: state.busy || !state.running, onclick: () => close(position) }, "Close"),
      )),
    ));
    if (open) rows.push(marginRow(position));
  }
  body.replaceChildren(...rows);
  $("positions-note").hidden = positions.length > 0;
  const input = $("margin-amount");
  if (input && typed) {
    input.value = typed.text;
    if (typed.focus) input.focus();
  }
}

function marginRow(position) {
  const input = el("input", { class: "lots mono", inputmode: "decimal", autocomplete: "off", placeholder: "0", id: "margin-amount" });
  const change = (kind) => () => {
    const amount = moneyFromText(input.value);
    if (amount === null) return toast("The amount is a number of test USDC, more than zero.");
    return send({
      kind, market: position.market, tenor: position.tenor, amount,
      ringId: position.ringId ?? null, currentMargin: position.margin,
    });
  };
  return el(
    "tr", { class: "margin-row" },
    el("td", { colspan: "8" }, el(
      "div", { class: "margin-form" },
      el("label", { class: "mono", for: "margin-amount" }, "TEST USDC"), input,
      el("button", { class: "mini", type: "button", disabled: state.busy, onclick: change("add_margin") }, "Add to margin"),
      el("button", { class: "mini", type: "button", disabled: state.busy, onclick: change("remove_margin") }, "Take from margin"),
      el("button", { class: "mini", type: "button", onclick: () => { state.margin = null; drawPositions(); } }, "Done"),
      el("span", { class: "small" }, `Held ${money(position.margin)}. It must keep ${money(position.initial)} to take any out, and ${money(position.maintenance)} to stay open.`),
    )),
  );
}

function drawReview() {
  const review = state.review;
  if (!review) return;
  const { request, quote, row } = review;
  const places = digitsFor(state.rows.filter((found) => found.market === request.market));
  const name = instrument(request.market, request.tenor);
  $("review-sentence").textContent = orderSentence(request.side, quote, request.market, request.tenor, row?.unit, places)
    .replace(instrumentName(request.market, request.tenor), name);
  $("review-why").replaceChildren(...review.why.map((reason) => el("li", {}, reason)));
  $("review-why").hidden = review.why.length === 0;
  $("review-facts").replaceChildren(...facts(summaryRows(quote, row, request.side, review.held, places, dailyMoveOf(request))));
  $("review-limit").textContent = ringActive()
    ? `Private via Privacy Ring (BN254 Groth16): fills at ${withUnit(request.limit, row, places)} or better. Your identity, balance, and cross-position links stay hidden on Solana devnet.`
    : `If the price moves first, it fills only at ${withUnit(request.limit, row, places)} or better. Past that it is refused and nothing is taken.`;
  const count = `${lots(quote.filled)} ${quote.filled === LOT_ONE ? "lot" : "lots"}`;
  $("review-confirm").textContent = `${request.side === "buy" ? "Buy" : "Sell"} ${count}`;
}

function draw() {
  drawMode();
  drawAlerts();
  drawWallet();
  drawInstrument();
  drawQuote();
  drawTicket();
  drawPositions();
  drawFinders();
}

// ─── reading ─────────────────────────────────────────────────────────────────

async function readMarkets() {
  const answer = await ask("markets");
  state.rows = answer.rows;
  if (!selected() && state.rows.length) {
    // a link from the main page names its market, and wins over the one last looked at
    const link = state.market ? null : linked(location.hash, location.search);
    const first = firstMarket(groupMarkets(state.rows),
      link ? `${link.market}|${link.tenor}` : state.market ? `${state.market}|${state.tenor}` : kept.read(MARKET_KEY));
    state.market = first.market;
    state.tenor = first.tenor;
    if (link?.side && first.market === link.market) state.side = link.side;
  }
}

let noticed = 0;
async function readAccount() {
  if (ringActive()) {
    try { await state.ring.refresh(); } catch { /* keep cached ring state on transient rpc hiccup */ }
    state.ringFunds = state.ring.funds();
    state.ringPositions = state.ring.positions();
    const active = state.ringPositions
      .filter((held) => held.state === "open" || held.can?.claim)
      .map(ringPositionToView);
    state.seen = active;
    state.account = {
      balance: ringMicros(state.ringFunds?.balance ?? "0"),
      positions: active,
      private: true,
    };
    return;
  }
  if (!state.wallet) return;
  const account = await ask("account", { query: { trader: state.wallet.address } });
  const before = state.seen;
  state.seen = account.positions ?? [];
  for (const change of before ? shrunk(before, state.seen) : []) {
    // not this page's own order, which is said when it lands
    if (Date.now() - (state.touched.get(`${change.market}|${change.tenor}`) ?? 0) < OWN_ORDER_MS) continue;
    noticed += 1;
    state.notices = [...state.notices, { id: noticed, text: shrunkSentence(instrument(change.market, change.tenor), change) }].slice(-ALERTS_MOST);
  }
  state.account = account;
}

// The site's own list of places and its price file, which the page is served beside. A place
// that has neither (a test on this machine) names markets from their keys and draws the
// chain's prices alone.
async function readPublished() {
  const read = async (name) => {
    try {
      const response = await fetch(new URL(`/data/${name}`, location.origin), { cache: "no-cache" });
      return response.ok ? await response.json() : null;
    } catch {
      return null;
    }
  };
  const [markets, file] = await Promise.all([read("markets.json"), read("fair_values.json")]);
  if (markets) state.catalogue = catalogueOf(markets);
  if (file) {
    state.priced = pricedIndex(file);
    state.issue = typeof file.issue === "string" ? file.issue : "";
  }
  if (markets || file) draw();
}

function quoteFor(row, side, size) {
  return ask("quote", { query: {
    trader: state.wallet.address, market: row.market, tenor: row.tenor, side, lots: size,
  } });
}

let quoteTimer = 0;
let quoteAsked = 0;
function askQuote() {
  clearTimeout(quoteTimer);
  drawTicket();
  quoteTimer = setTimeout(readQuote, QUOTE_DELAY_MS);
}

async function readQuote() {
  const asked = (quoteAsked += 1);
  const row = selected();
  const size = sizeTyped();
  if (!row || !state.wallet || !state.info) return undefined;
  if (size === null) {
    state.quote = null;
    state.quoteError = "";
    const typed = $("size").value.trim() !== "";
    const wrong = inMoney()
      ? `A sum is a number of test USDC that covers at least a thousandth of a lot: ${money(Math.ceil((row.initial_per_lot + row.fee_per_lot) / LOT_ONE), 2)} or more.`
      : `A size is a number of lots, down to a thousandth, up to ${lots(state.info.max_lots)}.`;
    note("ticket-note", typed ? wrong : "", typed);
    return drawTicket();
  }
  try {
    const quote = await quoteFor(row, state.side, size);
    if (asked !== quoteAsked) return undefined;     // a later one has been asked for
    state.quote = { ...quote, lots: size, key: ladderKey() };
    state.quoteError = "";
    note("ticket-note", "");
  } catch (refused) {
    if (asked !== quoteAsked) return undefined;
    state.quote = null;
    state.quoteError = refused.message;
    note("ticket-note", refused.message, true);
  }
  return drawTicket();
}

// The instrument on screen and the update its prices are from: what was priced from them is
// priced again when either changes.
function ladderKey() {
  const row = selected();
  return row ? `${row.market}|${row.tenor}|${row.sequence}|${row.buy}|${row.sell}` : "";
}

// The price for each size, asked one question at a time so that a visitor who moves quickly
// through the periods stays within what the site lets one address ask.
let ladderAsked = 0;
async function readLadder() {
  const row = selected();
  const key = ladderKey();
  if (state.mode !== "full" || !row || !state.wallet || !state.info || !state.running || state.ladder?.key === key) return;
  const asked = (ladderAsked += 1);
  const sizes = ladderSizes(state.info.max_lots);
  const ladder = { key, sizes, buy: sizes.map(() => null), sell: sizes.map(() => null) };
  state.ladder = ladder;
  for (let index = 0; index < sizes.length; index += 1) {
    for (const side of ["buy", "sell"]) {
      if (asked !== ladderAsked || ladderKey() !== key) return;
      ladder[side][index] = await quoteFor(row, side, sizes[index]).catch(() => ({ error: true }));
      if (state.ladder === ladder && state.mode === "full") drawDepth();
      await new Promise((resolve) => setTimeout(resolve, LADDER_GAP_MS));
    }
  }
}

async function refresh() {
  const before = ladderKey();
  try {
    if (!state.info) state.info = await ask("info");
    await readMarkets();
    await readAccount();
    drawStatus(true);
  } catch (refused) {
    drawStatus(false, refused.message);
  }
  draw();
  readLadder();
  // the price behind the summary has changed: the summary is priced again
  if (state.quote && ladderKey() !== before && !state.busy && !$("review").open) readQuote();
}

// ─── doing ───────────────────────────────────────────────────────────────────

function pick(market, tenor) {
  state.market = market;
  state.tenor = tenor;
  state.quote = null;
  state.quoteError = "";
  kept.write(MARKET_KEY, `${market}|${tenor}`);
  // keep the URL in sync with the active market and clear any stale ?market= query
  if ((location.hash || location.search) && !sameAsLink(market, tenor)) {
    history.replaceState(null, "", `${location.pathname}#${market}/${tenor}`);
  }
  draw();
  readLadder();
  readQuote();
}

function choose(market) {
  if ($("places").open) $("places").close();
  pick(market.market, (market.tenors.find((row) => row.tenor === state.tenor) ?? market.tenors[0]).tenor);
}

function openPlaces() {
  state.find = { text: "", kind: "" };
  $("places-search").value = "";
  $("places").showModal();
  drawPlaces("places-list", "places-kinds");
  $("places-search").focus();
}

function setMode(mode) {
  state.mode = mode;
  kept.write(MODE_KEY, mode);
  foldForMode();
  $("size").value = "";
  state.quote = null;
  state.quoteError = "";
  note("ticket-note", "");
  draw();
  readLadder();
}

function setUnit(unit) {
  if (state.unit === unit) return;
  state.unit = unit;
  kept.write(UNIT_KEY, unit);
  $("size").value = "";
  state.quote = null;
  state.quoteError = "";
  note("ticket-note", "");
  drawTicket();
}

function sameAsLink(market, tenor) {
  const link = linked(location.hash, location.search);
  return link !== null && link.market === market && link.tenor === tenor;
}

// A link followed while the screen is open: its market, if the test lists it, and its side.
function followLink() {
  const link = linked(location.hash, location.search);
  if (!link) return;
  const row = state.rows.find((item) => item.market === link.market && item.tenor === link.tenor)
    ?? state.rows.find((item) => item.market === link.market);
  if (!row) return;
  if (state.market !== row.market || state.tenor !== row.tenor) pick(row.market, row.tenor);
  if (link.side && state.side !== link.side) setSide(link.side);
}

function setSide(side) {
  state.side = side;
  state.quote = null;
  state.quoteError = "";
  drawTicket();
  readQuote();
}

function toggleMargin(position) {
  const same = position.ringId
    ? state.margin?.ringId === position.ringId
    : (state.margin?.market === position.market && state.margin?.tenor === position.tenor);
  state.margin = same ? null : { market: position.market, tenor: position.tenor, ringId: position.ringId ?? null };
  drawPositions();
}

// From a warning: the position's margin form, in either mode, brought into view.
function openMargin(position) {
  state.margin = { market: position.market, tenor: position.tenor, ringId: position.ringId ?? null };
  drawPositions();
  const input = $("margin-amount");
  if (!input) return;
  input.scrollIntoView({ block: "center" });
  input.focus({ preventScroll: true });
}

function dismiss(notice) {
  state.notices = state.notices.filter((found) => found.id !== notice.id);
  drawAlerts();
}

// On a narrow screen the ticket is a sheet over the page, opened by the bar at the foot.
// What is behind it cannot be reached until it is closed.
function openTicket(side) {
  if (!phone.matches) return;
  if (state.side !== side) setSide(side);
  state.sheetFrom = document.activeElement;
  document.body.classList.add("ticket-open");
  for (const behind of document.querySelectorAll("[data-behind]")) behind.inert = true;
  $("ticket").focus();
}

function closeTicket() {
  if (!document.body.classList.contains("ticket-open")) return;
  document.body.classList.remove("ticket-open");
  for (const behind of document.querySelectorAll("[data-behind]")) behind.inert = false;
  state.sheetFrom?.focus?.();
  state.sheetFrom = null;
}

async function landed(signature) {
  const until = Date.now() + LANDING_MS;
  while (Date.now() < until) {
    const answer = await ask("landed", { query: { signature } });
    if (answer.landed) return answer;
    await new Promise((resolve) => setTimeout(resolve, 700));
  }
  throw new Refused("slow", "The chain has not answered yet. Look at your positions in a minute before you send it again.");
}

async function busy(work) {
  if (state.busy) return;
  state.busy = true;
  draw();
  try {
    await work();
  } catch (refused) {
    toast(refused.message || "That did not work.");
  } finally {
    state.busy = false;
    await refresh();
    readQuote();
  }
}

// Prepare what was asked, check the message is that and nothing else, sign it, and send it.
function send(request) {
  const touch = () => state.touched.set(`${request.market}|${request.tenor}`, Date.now());
  touch();
  if (ringActive()) {
    return busy(async () => {
      await state.ring.refresh();
      state.ringFunds = state.ring.funds();
      if (request.kind === "ring_claim") {
        await state.ring.claim(request.ringId);
        await state.ring.refresh();
        toast("Claimed settled private position into your shielded account.");
        return;
      }
      if (request.kind === "add_margin" || request.kind === "remove_margin") {
        const after = request.kind === "add_margin"
          ? request.currentMargin + request.amount
          : request.currentMargin - request.amount;
        if (after <= 0) throw new Refused("margin", "Margin after change must remain positive.");
        toast("Generating Groth16 proof to adjust private margin…");
        await state.ring.margin(request.ringId, toRingUsdc(after));
        await state.ring.refresh();
        state.margin = null;
        toast("Private margin updated via Privacy Ring.");
        return;
      }
      if (request.ringCloseId) {
        toast("Generating Groth16 proof to close private position…");
        const ringQuote = await state.ring.quote({
          market: request.market, tenor: request.tenor, side: request.side,
          lots: toRingLots(request.lots), close: true,
        });
        await state.ring.close(request.ringCloseId, ringQuote);
        await state.ring.refresh();
        const here = named(request.market);
        toast(`Closed private ${lots(request.lots)} lots of ${here.place} ${here.measure.toLowerCase()}, ${tenorWords(request.tenor)} via Privacy Ring.`);
        state.margin = null;
        return;
      }
      if (!state.ringFunds?.has_account) {
        if (Number(state.ringFunds?.waiting ?? 0) > 0) {
          toast("Opening shielded account note with waiting test USDC…");
          await state.ring.deposit();
          await state.ring.refresh();
        } else {
          throw new Refused("account", "Click Get 500 shielded test USDC first to open your private account.");
        }
      }
      toast("Generating Groth16 proof for private trade…");
      const ringQuote = await state.ring.quote({
        market: request.market, tenor: request.tenor, side: request.side,
        lots: toRingLots(request.lots),
      });
      await state.ring.trade(ringQuote);
      await state.ring.refresh();
      const here = named(request.market);
      toast(`Private ${request.side === "buy" ? "Buy" : "Sell"} ${lots(request.lots)} lots of ${here.place} ${here.measure.toLowerCase()}, ${tenorWords(request.tenor)} settled via Privacy Ring.`);
      if (request.market === state.market && request.tenor === state.tenor) $("size").value = "";
      closeTicket();
      state.margin = null;
    });
  }
  return busy(async () => {
    const asked = { ...request, trader: state.wallet.address };
    const prepared = await ask("prepare", { body: asked });
    let signature;
    try {
      signature = await signPrepared(state.wallet, prepared, asked, state.info);
    } catch (wrong) {
      throw new Refused("unsigned", `Not signed: ${wrong.message}.`);
    }
    const sent = await ask("submit", { body: { id: prepared.id, signature } });
    let result;
    try {
      result = await landed(sent.signature);
    } finally {
      touch();      // it may still land after the wait for it is over
    }
    if (!result.ok) throw new Refused("refused", result.reason ?? "The chain refused the transaction. Nothing was taken.");
    if (result.fill) {
      const places = digitsFor(state.rows.filter((row) => row.market === request.market));
      const here = named(request.market);
      toast(`${result.fill.sold ? "Sold" : "Bought"} ${lots(result.fill.lots)} of ${here.place} ${here.measure.toLowerCase()}, ${tenorWords(request.tenor)}, at ${price(result.fill.price, places)}.`);
      if (request.kind === "trade" && request.market === state.market && request.tenor === state.tenor) $("size").value = "";
      closeTicket();
    } else {
      toast("Done.");
    }
    state.margin = null;
  });
}

// An order goes through the review unless the visitor, in full mode, has chosen otherwise
// and nothing about it is out of the ordinary.
function propose({ row, side, quote, held, ringCloseId = null }) {
  const request = {
    kind: "trade", market: row.market, tenor: row.tenor, side,
    lots: quote.lots, limit: limitFor(side, quote.price, row), ringCloseId,
  };
  const why = unusual(quote, row, side, state.account?.balance);
  if (state.mode === "full" && state.skipReview && why.length === 0) return send(request);
  state.review = { request, quote, row, held, why };
  drawReview();
  $("review").showModal();
  $("review-cancel").focus();
  return undefined;
}

function trade() {
  const row = selected();
  if (!row || !state.quote || state.quote.key !== ladderKey()) return readQuote();
  return propose({ row, side: state.side, quote: state.quote, held: heldIn(row.market, row.tenor) });
}

async function close(position) {
  const order = closingOrder(position);
  const row = rowOf(position.market, position.tenor);
  if (!row) return toast("This market is not quoted now, so the position cannot be closed here.");
  try {
    const quote = await quoteFor(row, order.side, order.lots);
    return propose({
      row, side: order.side, quote: { ...quote, lots: order.lots }, held: position,
      ringCloseId: position.isPrivate ? position.ringId : null,
    });
  } catch (refused) {
    return toast(refused.message);
  }
}

function confirmReview() {
  const review = state.review;
  state.review = null;
  $("review").close();
  if (review) send(review.request);
}

function faucet() {
  if (ringActive()) {
    return busy(async () => {
      await state.ring.refresh();
      let funds = state.ring.funds();
      if (!(Number(funds.waiting) > 0)) {
        toast("Requesting 500 shielded test USDC from Privacy Ring faucet…");
        await state.ring.faucet();
        for (let attempt = 0; attempt < 15; attempt += 1) {
          await new Promise((resolve) => setTimeout(resolve, 2500));
          await state.ring.refresh();
          funds = state.ring.funds();
          if (Number(funds.waiting) > 0) break;
        }
      }
      if (Number(funds.waiting) > 0) {
        toast("Proving and shielding test USDC into your private account…");
        await state.ring.deposit();
        await state.ring.refresh();
        toast("500.00 shielded test USDC ready in your private trading account.");
      } else {
        toast("500.00 shielded test USDC requested. Waiting for pool tree confirmation; click Shield once ready.");
      }
    });
  }
  return busy(async () => {
    const gift = await ask("faucet", { body: { trader: state.wallet.address } });
    const result = await landed(gift.signature);
    if (!result.ok) throw new Refused("refused", "The faucet's transaction was refused by the chain.");
    toast(`${money(gift.tokens, 0)} test USDC sent to your address.`);
  });
}

// ─── start ───────────────────────────────────────────────────────────────────

function search(inputId) {
  $(inputId).addEventListener("input", (event) => {
    state.find.text = event.target.value;
    drawFinders();
  });
  $(inputId).addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    // the same press must not reach whatever takes the focus next
    event.preventDefault();
    const places = placesOf(groupMarkets(state.rows), state.catalogue, state.find.text, state.find.kind);
    if (places.length === 1 && places[0].markets.length === 1) choose(places[0].markets[0]);
  });
}

async function start() {
  state.skipReview = kept.read(SKIP_KEY) === "1";
  state.mode = kept.read(MODE_KEY) === "full" ? "full" : "simple";
  state.unit = kept.read(UNIT_KEY) === "lots" ? "lots" : "money";
  $("mode-simple").addEventListener("click", () => setMode("simple"));
  $("mode-full").addEventListener("click", () => setMode("full"));
  $("unit-money").addEventListener("click", () => setUnit("money"));
  $("unit-lots").addEventListener("click", () => setUnit("lots"));
  $("buy").addEventListener("click", () => setSide("buy"));
  $("sell").addEventListener("click", () => setSide("sell"));
  $("size").addEventListener("input", askQuote);
  $("trade").addEventListener("click", trade);
  $("faucet").addEventListener("click", faucet);
  $("bar-sell").addEventListener("click", () => openTicket("sell"));
  $("bar-buy").addEventListener("click", () => openTicket("buy"));
  $("ticket-close").addEventListener("click", closeTicket);
  $("ticket-shade").addEventListener("click", closeTicket);
  // a screen that grows wide again has the ticket beside the page, not over it
  phone.addEventListener("change", (event) => { if (!event.matches) closeTicket(); });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !document.querySelector("dialog[open]")) closeTicket();
  });
  $("place-open").addEventListener("click", openPlaces);
  $("places-close").addEventListener("click", () => $("places").close());
  search("places-search");
  search("side-search");
  $("review-cancel").addEventListener("click", () => { state.review = null; $("review").close(); });
  $("review").addEventListener("close", () => { state.review = null; });
  $("review-confirm").addEventListener("click", confirmReview);
  $("skip-review").addEventListener("change", (event) => {
    state.skipReview = event.target.checked;
    kept.write(SKIP_KEY, state.skipReview ? "1" : null);
    drawTicket();
  });
  $("address-copy").addEventListener("click", async () => {
    const addr = ringActive() ? state.ring.address() : state.wallet?.address;
    if (!addr) return;
    try {
      await navigator.clipboard.writeText(addr);
      toast(`Copied ${shortAddress(addr)}.`);
    } catch {
      toast(addr);
    }
  });
  drawMode();
  foldForMode();
  try {
    state.wallet = await openWallet(keys, crypto.subtle);
  } catch {
    note("faucet-note", "This browser cannot make or keep the key this test needs. Try a current browser, not in a private window.", true);
  }
  await initRing();
  await refresh();
  readQuote();
  readPublished();
  // A tab in the background still reads its open positions, less often, so that the warning
  // in its title is true.
  let ticks = 0;
  setInterval(() => {
    ticks += 1;
    if (state.busy || $("review").open) return;
    if (document.hidden && !(state.account?.positions?.length && ticks % HIDDEN_EVERY === 0)) return;
    refresh();
  }, REFRESH_MS);
  setInterval(() => { if (!document.hidden) readPublished(); }, MODEL_MS);
}

window.addEventListener("hashchange", followLink);
start();
