// The zKPI options page: chains of capped calls and floored puts on two of the indices, on
// Solana devnet with test tokens that are worth nothing. A card of options that is not
// approved is shown as proposed, with its strikes and its measured figures and no price and
// no button.
//
// What it shows comes from three places and nowhere else: `data/options.json`, which
// `python -m zkpi publish` writes from the cards, the published indices and the file for the
// chain services; the quote service (`kpi-rfq`), which reads the options from the chain; and
// the perps relayer, for the visitor's test tokens. Where one of them does not answer, the
// page says so and shows no figure in its place.
//
// Everything here is public: there is no sealed figure on this page, and it says so where a
// visitor confirms. The visitor's key is the one the perps page made: it is kept by this
// browser and cannot be read out. The page reads every transaction before the key signs it,
// and draws what an option pays with the settlement rule itself (`model.js`).

import {
  base64, fromBase58, fromBase64, inFull, openWallet, shown, stakeLine, utc,
} from "../model.js";
import {
  GLOSSARY, MOST_LEGS, capWords, chainRows, chainStatus, checkLegs, expiryLine, legOf, legPays,
  levelText, measuredLine, payoffChart, pickable, quoteSummary, stakeWords, ticket, withLeg,
} from "./model.js";

const $ = (id) => document.getElementById(id);
const SVG = "http://www.w3.org/2000/svg";
// how often the chain's state is asked for while the page is in view, in milliseconds
const EVERY = 30_000;

const state = {
  data: null,       // data/options.json
  live: null,       // the quote service's answer to `options`, or null while it is down
  balance: null,    // the visitor's test USDC, in its smallest unit, or null if not known
  stakes: [],
  wallet: null,
  ringWallet: null,
  ringAuthority: null,
  ringFunds: null,
  ringContracts: [],
  card: 0,          // which card of options is shown, and which of its expiries
  expiry: 0,
  expiryPicked: false,
  legs: [],         // the ticket: two legs at most
  drawn: { chain: "", legs: "" },  // what was last drawn, to draw again only on a change
  // a quote's life: idle, requesting, quoted or sending
  quote: { stage: "idle", pending: null, ends: 0, timer: null },
};

// ─── small things ────────────────────────────────────────────────────────────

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

// A word the page explains: its label, which says what it means when it is pressed.
function term(key, label) {
  return el("button", {
    class: "term", type: "button", text: label, "aria-label": `${label}: what it means`,
    onclick: () => toast(GLOSSARY[key], 14),
  });
}

class Refused extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

// The services and the data are the site's own, one folder up from this page.
async function ask(path, { query, body } = {}) {
  const url = new URL(`../${path}`, document.baseURI);
  for (const [name, value] of Object.entries(query ?? {})) url.searchParams.set(name, value);
  let response;
  try {
    response = await fetch(url, body === undefined ? { cache: "no-store" } : {
      method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body),
    });
  } catch {
    throw new Refused("offline", "The test's service could not be reached.");
  }
  let answer = null;
  try { answer = await response.json(); } catch { /* not JSON: said below */ }
  if (!response.ok || answer === null) {
    throw new Refused(answer?.error ?? "offline", answer?.message ?? "The test's service did not answer.");
  }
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

// ─── what is chosen ──────────────────────────────────────────────────────────

function entry() {
  return state.data?.cards?.[state.card] ?? null;
}

function chain() {
  return entry()?.chains?.[state.expiry] ?? null;
}

// The unit a strike is written in: the index's own, since a strike is shown as a mean.
function unit() {
  return entry()?.sums?.unit ?? "";
}

function tab(label, on, pick) {
  return el("button", {
    class: `tab${on ? " on" : ""}`, type: "button", text: label, "aria-pressed": on ? "true" : "false",
    onclick: pick,
  });
}

function bestOpenExpiry(cardEntry) {
  const chains = cardEntry?.chains ?? [];
  if (!state.live) return 0;
  const idx = chains.findIndex((c) => chainRows(c, state.live).some(
    (r) => (r.call && pickable(cardEntry, r.call, "buy")) || (r.put && pickable(cardEntry, r.put, "buy")),
  ));
  return idx >= 0 ? idx : 0;
}

function drawChoice() {
  const cards = state.data?.cards ?? [];
  $("cards").replaceChildren(...cards.map((card, at) => tab(card.sums.title, at === state.card, () => {
    state.card = at;
    state.expiry = bestOpenExpiry(cards[at]);
    state.expiryPicked = false;
    state.legs = [];
    draw();
  })));
  $("expiries").replaceChildren(...(entry()?.chains ?? []).map((made, at) => tab(
    `${made.name.charAt(0).toUpperCase()}${made.name.slice(1)} · ${utc(made.settles_on).slice(0, 10)}`,
    at === state.expiry, () => {
      state.expiry = at;
      state.expiryPicked = true;
      state.legs = [];
      draw();
    })));
  $("chain-none").hidden = cards.length > 0;
  $("chain-panel").hidden = cards.length === 0;
}

// ─── the chain ───────────────────────────────────────────────────────────────

// One side of one option, in the chain's table. A button where the chain holds the contract
// open, the card is approved and the house offers the side. Otherwise the price alone, or
// nothing where there is no price to show.
function priceCell(cell, take) {
  const card = entry();
  if (!cell) return el("td", { class: "none", text: "not made" });
  if (!pickable(card, cell, take)) {
    const price = card.status === "listed" ? cell[take] : null;
    return el("td", { class: "mono none", text: price ?? "–" });
  }
  const on = state.legs.some((leg) => leg.contract === cell.contract && leg.take === take);
  const words = `${take === "buy" ? "Buy" : "Write"} the ${capWords(cell.option, cell.levels, chain().epochs)}, struck at ${levelText(cell.strike, chain().epochs)}, at ${cell[take]} a unit`;
  return el("td", {}, el("button", {
    class: `price mono${on ? " on" : ""}`, type: "button", text: cell[take], "aria-label": words,
    "aria-pressed": on ? "true" : "false",
    onclick: () => {
      const held = state.legs.find((leg) => leg.contract === cell.contract && leg.take === take);
      state.legs = held
        ? state.legs.filter((leg) => leg !== held)
        : withLeg(state.legs, legOf(cell, take, held?.units ?? 10));
      $("ticket-note").textContent = "";
      draw();
    },
  }));
}

function drawChain() {
  const [card, made] = [entry(), chain()];
  if (!card || !made) return;
  const proposed = card.status === "proposed";
  const status = chainStatus(card, made, state.live);
  // drawn again only when what it is drawn from has changed: a reading that says the same
  // moves nothing on the page
  const from = JSON.stringify([state.card, state.expiry, card.status, status, chainRows(made, state.live),
    state.legs.map((leg) => [leg.contract, leg.take])]);
  if (from === state.drawn.chain) return;
  state.drawn.chain = from;
  $("chain-label").textContent = `${card.card.id} · epochs ${made.first_epoch} to ${made.last_epoch}`;
  $("chain-state").textContent = status;
  $("chain-state").classList.toggle("is-open", status === "open");
  $("chain-panel").classList.toggle("is-proposed", proposed);
  const rows = chainRows(made, state.live);
  const line = made.strikes
    ? `Settles on ${card.sums.title} summed over epochs ${made.first_epoch} to ${made.last_epoch}, the last expected before ${utc(made.settles_on)}. Its strikes were set at epoch ${made.strike_epoch}, a step of ${levelText(made.step, made.epochs)} ${unit()} apart.`
    : `Its strikes are set once epoch ${made.strike_epoch} is observed.`;
  $("chain-line").textContent = line;
  // A proposed card has no price column at all: its strikes and what each option is.
  const priced = !proposed;
  $("chain-caption").textContent = priced ? "Price of one unit, in test USDC" : "The strikes, and what each option is";
  $("chain-head").replaceChildren(priced
    ? el("tr", {},
      el("th", { scope: "col", text: "Buy call" }), el("th", { scope: "col", text: "Write call" }),
      el("th", { scope: "col", class: "strike", text: `Strike · ${unit()}` }),
      el("th", { scope: "col", text: "Buy put" }), el("th", { scope: "col", text: "Write put" }))
    : el("tr", {},
      el("th", { scope: "col", text: "Call" }),
      el("th", { scope: "col", class: "strike", text: `Strike · ${unit()}` }),
      el("th", { scope: "col", text: "Put" })));
  const words = (cell) => (cell ? capWords(cell.option, cell.levels, made.epochs) : "not made");
  $("chain-rows").replaceChildren(...rows.map((row) => {
    const strike = el("th", { scope: "row", class: "strike mono", text: levelText(row.strike, made.epochs) });
    if (!priced) {
      return el("tr", {}, el("td", { class: "none", text: words(row.call) }), strike,
        el("td", { class: "none", text: words(row.put) }));
    }
    return el("tr", {}, priceCell(row.call, "buy"), priceCell(row.call, "write"), strike,
      priceCell(row.put, "buy"), priceCell(row.put, "write"));
  }));
  $("chain-table").hidden = rows.length === 0;
  const note = $("chain-note");
  note.replaceChildren();
  if (proposed) {
    note.append("This card is ", term("proposed", "proposed"),
      ". No chain of it is listed, and the house quotes no price for it. Each ",
      term("call", "call"), " is ", term("cap", "capped"), " and each ", term("put", "put"),
      " floored ", `${card.terms.cap_steps} steps from its strike.`);
  } else if (made.strikes) {
    note.append("A price is what one ", term("unit", "unit"), " costs. To ", term("write", "write"),
      " an option is to take its other side. Entries stop at ", utc(made.closes_at), ".");
  }
  $("chain-measured").textContent = measuredLine(card.measured) ?? "";
  $("chain-expiry-measured").textContent = expiryLine(card.measured, made.weeks) ?? "";
}

// ─── the ticket ──────────────────────────────────────────────────────────────

function drawChart() {
  const made = chain();
  const chart = state.legs.length > 0 && made ? payoffChart(state.legs, made.epochs, 320, 120) : null;
  $("chart-wrap").hidden = !chart;
  if (!chart) return;
  const svg = $("chart");
  const shape = (name, attributes) => {
    const node = document.createElementNS(SVG, name);
    for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
    return node;
  };
  svg.replaceChildren(
    ...chart.turns.map((turn) => shape("line", { class: "turn", x1: turn.x, x2: turn.x, y1: 0, y2: 120 })),
    shape("line", { class: "pays", x1: 0, x2: 320, y1: chart.paysY, y2: chart.paysY }),
    shape("path", { class: "pay", d: chart.path }),
  );
  // the chart in words: its span, where it turns and what it pays at most and at least
  svg.setAttribute("aria-label",
    `What the legs pay together as the mean over the window goes from ${chart.from} to ${chart.to} ${unit()}: between ${chart.least} and ${chart.most} test USDC, turning at ${chart.turns.map((turn) => turn.mean).join(", ")}. You pay ${chart.pays}.`);
  $("chart-from").textContent = chart.from;
  $("chart-to").textContent = chart.to;
  $("chart-axis").textContent = `mean an epoch · ${unit()}`;
  $("chart-key").textContent = `The line is what you receive, from 0 up to ${chart.top} test USDC, drawn with the rule the chain settles by. The dashed line is what you pay, ${chart.pays}. It turns at ${chart.turns.map((turn) => turn.mean).join(", ")}.`;
}

function drawTicket() {
  const made = chain();
  const most = state.live?.most_units ?? 0;
  $("ticket-none").hidden = state.legs.length > 0;
  // the legs are drawn again only when they are other legs or the most units changed, so a
  // size being typed is kept through a new reading of the chain
  const from = JSON.stringify([most, state.legs.map((leg) => [leg.contract, leg.take, leg.price])]);
  if (from === state.drawn.legs) {
    drawFigures();
    return;
  }
  state.drawn.legs = from;
  $("legs").replaceChildren(...state.legs.map((leg, at) => {
    const units = el("input", {
      type: "number", inputmode: "numeric", min: "1", max: String(most), step: "1", value: String(leg.units),
      id: `units-${at}`, "aria-label": "Units",
      oninput: (event) => {
        leg.units = Number(event.target.value);
        // the figures follow the size without the leg being drawn again, so the size being
        // typed and the keyboard's place are kept
        drawFigures();
      },
    });
    return el("li", { class: "leg" },
      el("div", { class: "leg-head" },
        el("span", { class: `leg-take mono leg-${leg.take}`, text: leg.take === "buy" ? "BUY" : "WRITE" }),
        el("span", { class: "leg-what", text: `${capWords(leg.option, leg.levels, made.epochs)}, struck at ${levelText(leg.strike, made.epochs)} ${unit()}` }),
        el("button", {
          class: "mini", type: "button", text: "Remove", "aria-label": `Remove leg ${at + 1}`,
          onclick: () => {
            state.legs = state.legs.filter((held) => held !== leg);
            draw();
          },
        })),
      el("p", { class: "small", text: legPays(leg, made.epochs, unit()) }),
      el("label", { class: "leg-units", for: units.id }, `Units · ${leg.price} test USDC each`, units));
  }));
  drawFigures();
}

// The ticket's figures, its chart and its button, from the legs as they stand.
function drawFigures() {
  const feeBps = state.live?.fee_bps ?? null;
  const figures = ticket(state.legs, feeBps);
  $("ticket-rows").hidden = state.legs.length === 0;
  const put = (id, value) => { $(id).textContent = value === null || value === undefined ? "–" : `${inFull(value)} test USDC`; };
  put("row-pays", figures?.pays);
  put("row-fee", figures?.fee);
  put("row-locked", figures?.locked);
  put("row-most", figures?.most);
  put("row-least", figures?.least);
  if (figures) drawChart();
  else $("chart-wrap").hidden = true;
  const go = $("request");
  go.disabled = state.quote.stage !== "idle" || (!state.wallet && !ringActive()) || !figures;
  if (state.quote.stage === "requesting") go.textContent = "Requesting quote…";
  else if (!state.wallet && !ringActive()) go.textContent = "This browser keeps no key";
  else if (state.legs.length === 0) go.textContent = "Pick a price";
  else if (ringActive()) go.textContent = state.legs.length === MOST_LEGS ? "Request private quote for both legs" : "Request private quote";
  else go.textContent = state.legs.length === MOST_LEGS ? "Request quote for both legs" : "Request quote";
}

function ringActive() {
  return Boolean(state.ringWallet && state.ringAuthority);
}

function ringBalanceMicros() {
  const raw = Number(state.ringFunds?.balance ?? 0);
  return Number.isFinite(raw) ? BigInt(Math.round(raw * 1_000_000)) : 0n;
}

async function initRing() {
  try {
    const [hResp, kResp] = await Promise.all([
      fetch(new URL("/ring/api/health", location.origin), { cache: "no-store" }),
      fetch(new URL("/ring/api/kpi/info", location.origin), { cache: "no-store" }),
    ]);
    if (!hResp.ok || !kResp.ok) return;
    const kpiInfo = await kResp.json();
    if (!kpiInfo?.linked || !kpiInfo?.ring_authority_pda) return;
    const mod = await import("/ring/wallet/ring-wallet.js");
    const ring = mod.RingWallet
      ? await mod.RingWallet.open({ base: "/ring" })
      : await mod.openRingWallet("/ring");
    try { await ring.refresh(); } catch { /* initial tree sync */ }
    state.ringWallet = ring;
    state.ringAuthority = kpiInfo.ring_authority_pda;
    state.ringFunds = ring.funds();
    state.ringContracts = typeof ring.contracts === "function" ? ring.contracts() : [];
  } catch {
    state.ringWallet = null;
    state.ringAuthority = null;
  }
}

async function claimPrivateOption(held, live) {
  if (!state.ringWallet) return;
  try {
    const isRefund = live?.state === "timed_out";
    let payout = "0.000000";
    if (isRefund) {
      payout = held.cost;
    } else if (live?.outcome !== null && live?.outcome !== undefined && Array.isArray(live.levels) && live.levels.length === 2) {
      const low = BigInt(Math.round(Number(live.levels[0]) * 1_000_000));
      const high = BigInt(Math.round(Number(live.levels[1]) * 1_000_000));
      const val = BigInt(Math.round(Number(live.outcome) * 1_000_000));
      const span = high - low;
      const units = BigInt(held.units);
      let raw = 0n;
      if (span > 0n) {
        const hi = val <= low ? 0n : val >= high ? units * 1_000_000n : (units * 1_000_000n * (val - low)) / span;
        raw = held.side === 1 ? hi : (units * 1_000_000n - hi);
      }
      payout = (Number(raw) / 1_000_000).toFixed(6);
    }
    toast("Proving private claim through the Privacy Ring…");
    await state.ringWallet.refresh();
    await state.ringWallet.claimContract(held.id, payout, isRefund);
    await state.ringWallet.refresh();
    state.ringFunds = state.ringWallet.funds();
    state.ringContracts = state.ringWallet.contracts();
    toast(`Claimed ${payout} test USDC privately into your shielded account note.`);
    await Promise.all([readChain(), readBalance()]);
  } catch (err) {
    toast(err?.message || "Private claim did not complete.", 10);
  }
}

function drawStakes() {
  const held = state.stakes.filter((stake) => stake.kind === "slope");
  const rows = new Map((state.live?.options ?? []).map((row) => [row.contract, row]));
  const items = [];
  for (const contract of state.ringContracts.filter((c) => c.state !== "claimed" && c.kind === "slope")) {
    const row = rows.get(contract.contract);
    const label = contract.label || contract.card || short(contract.contract);
    const settled = row && (row.state === "settled" || row.state === "timed_out");
    items.push(el("li", {},
      el("span", { text: `[Privacy Ring · ${contract.state}] ${label}: ${contract.units} ${contract.side_name} @ ${contract.price} (cost ${contract.cost} test USDC)` }),
      settled && contract.can?.includes("claim")
        ? el("button", {
          type: "button",
          class: "mini",
          text: row.state === "timed_out" ? "Refund privately" : "Claim privately",
          onclick: () => claimPrivateOption(contract, row),
        })
        : null));
  }
  for (const stake of held) {
    const row = rows.get(stake.contract);
    const where = row ? `${row.card ? `${row.card}, epochs` : "Epochs"} ${row.first_epoch} to ${row.last_epoch}: ` : "";
    const of = state.data?.cards?.find((card) => card.card.id === row?.card)?.sums.unit;
    let said;
    try {
      said = row && of !== undefined ? stakeWords(stake, row.epochs, of) : stakeLine(stake);
    } catch {
      said = stakeLine(stake);
    }
    items.push(el("li", { text: `${where}${said}` }));
  }
  $("stakes-heading").textContent = ringActive() ? "What you hold · Privacy Ring & public" : "What you hold · public";
  $("stakes-wrap").hidden = items.length === 0;
  $("stakes").replaceChildren(...items);
}

function drawCards() {
  const data = state.data;
  if (!data) return;
  const open = new Set([...document.querySelectorAll("#card-list details[open]")].map((node) => node.id));
  $("card-list").replaceChildren(...data.cards.map(({ card, status }) => {
    const rows = [
      ["What it is", card.summary],
      ["Formula", card.formula],
      ["Window", card.window],
      ["Strikes", card.strike],
      ["On chain", status === "listed"
        ? "Approved: its chains are listed and the house quotes them."
        : "Proposed: no chain of it is listed and the house quotes no price for it."],
      ["Reads", card.reads?.length ? `${card.read_from}. ${card.reads.join(". ")}.` : null],
      ["Rounding", card.rounding],
      ["A missing input", card.missing],
      ["To check it", card.replay],
      ["Card", `Version ${card.version}, hash ${card.sha256}`],
    ].filter(([, text]) => text).flatMap(([name, text]) => [el("dt", { text: name }), el("dd", { text })]);
    return el("details", { id: `card-${card.id}`, open: open.has(`card-${card.id}`) },
      el("summary", {}, card.title, el("span", { class: "mono", text: `${card.id} · version ${card.version}` })),
      el("dl", {}, ...rows));
  }));
  $("written-line").textContent = data.written_at ? `Read from ${data.read_from}. The chains were made at ${utc(data.written_at)}.` : `Read from ${data.read_from}.`;
  $("credits").textContent = (data.credits ?? []).length === 0 ? ""
    : `History before the reader began is from Trillium: ${data.credits.map((credit) => `${credit.name} (${credit.licence})`).join(", ")}.`;
}

function draw() {
  // a leg is kept only while its price is the one the chain shows: a price that moved, or a
  // contract that closed, takes the leg off the ticket
  const rows = chain() ? chainRows(chain(), state.live) : [];
  const cells = rows.flatMap((row) => [row.call, row.put]).filter(Boolean);
  state.legs = state.legs.filter((leg) => {
    const cell = cells.find((found) => found.contract === leg.contract);
    return cell && entry() && pickable(entry(), cell, leg.take) && cell[leg.take] === leg.price;
  });
  drawChoice();
  drawChain();
  drawTicket();
  drawStakes();
  const network = $("network");
  network.textContent = state.live
    ? (ringActive() ? `${String(state.live.network).toUpperCase()} · RING` : String(state.live.network).toUpperCase())
    : "NOT RUNNING";
  network.classList.toggle("off", !state.live);
  network.classList.toggle("on", Boolean(state.live));
}

// ─── a quote's life: requested, quoted, then confirmed, declined or run out ──

function setStage(stage) {
  state.quote.stage = stage;
  drawFigures();
}

function endQuote() {
  clearInterval(state.quote.timer);
  state.quote.pending = null;
  state.quote.timer = null;
  if ($("review").open) $("review").close();
  setStage("idle");
}

function tick() {
  const left = Math.max(0, Math.ceil((state.quote.ends - Date.now()) / 1000));
  $("review-bar").value = left;
  $("review-left").textContent = `Expires in ${left}s`;
  if (left === 0 && state.quote.stage === "quoted") {
    const life = $("review-bar").max;
    endQuote();
    toast(`The quote ran out after ${life} seconds. Nothing was sent. Request a new one.`);
  }
}

async function request() {
  const note = $("ticket-note");
  const say = (text) => {
    note.textContent = text;
    note.classList.add("is-bad");
  };
  const legs = state.legs.map((leg) => ({ ...leg }));
  const most = state.live.most_units;
  if (legs.some((leg) => !Number.isInteger(leg.units) || leg.units < 1 || leg.units > most)) {
    return say(`Units are a whole number from 1 to ${most}.`);
  }
  const figures = ticket(legs, state.live.fee_bps);
  // the cost at the prices shown, against what the address holds, before anything is asked
  const cost = figures.pays + (figures.fee ?? 0n);
  const useRing = ringActive();
  const avail = useRing ? ringBalanceMicros() : state.balance;
  if (avail !== null && cost > avail) {
    return say(useRing
      ? `This needs about ${shown(cost, 2)} shielded test USDC and your Privacy Ring account holds ${shown(avail, 2)}. Click Get test USDC above to shield 500 test USDC first.`
      : `This needs about ${shown(cost, 2)} test USDC and your address holds ${shown(avail, 2)}. Reduce the size, or get test USDC on the perps page.`);
  }
  note.textContent = "";
  setStage("requesting");
  try {
    const wanted = legs.map((leg) => ({ contract: leg.contract, side: leg.side, units: leg.units }));
    const takerAddress = useRing ? state.ringAuthority : state.wallet.address;
    const answer = await ask("api/quote", { body: legs.length === 1
      ? { taker: takerAddress, ring: useRing, ...wanted[0] }
      : { taker: takerAddress, ring: useRing, legs: wanted } });
    const answers = legs.length === 1 ? [answer] : answer.legs;
    const messages = answers.map((row) => fromBase64(row.message));
    // the page reads what the service made before the key is asked for anything
    const checked = checkLegs(messages, {
      me: useRing ? fromBase58(state.ringAuthority) : state.wallet.publicKey,
      relayer: fromBase58(state.live.relayer),
      program: fromBase58(state.live.program),
      maker: fromBase58(state.live.maker),
      contracts: legs.map((leg) => fromBase58(leg.contract)),
    }, legs);
    const summary = quoteSummary(checked, answers, legs, state.live.fee_bps, chain().epochs, unit());
    const life = Number(state.live.quote_secs) > 0 ? Number(state.live.quote_secs) : 30;
    state.quote.pending = { id: answer.id, messages, legs };
    state.quote.pending.isPrivate = useRing;
    state.quote.pending.privateQuotes = useRing
      ? answers.map((row, idx) => ({
        ...row,
        card: entry()?.card?.id || "",
        label: `${legs[idx].take === "buy" ? "Buy" : "Write"} ${legs[idx].option} @ ${levelText(legs[idx].strike, chain().epochs)}`,
      }))
      : [];
    state.quote.ends = Date.now() + life * 1000;
    $("review-lines").replaceChildren(...summary.lines.map((text) => el("li", { text })));
    $("review-most").textContent = useRing
      ? `${summary.most} Private via Privacy Ring (BN254 Groth16): enters from your shielded account note with zero link to your wallet.`
      : (legs.length > 1
        ? `${summary.most} The two legs are two transactions, sent one after the other: if the chain refuses the second, you hold the first alone.`
        : summary.most);
    $("review-worst").textContent = summary.worst;
    $("review-others-see").textContent = useRing
      ? "Private via Privacy Ring (BN254 Groth16): your wallet identity is unlinked from this entry. Only the shared ring authority PDA and contract pool debit appear on-chain; your shielded account note and position commitment stay private."
      : "Everything. Your address, each option, your side, your size and the price are public on devnet. Nothing on this page is sealed.";
    $("review-bar").max = life;
    setStage("quoted");
    tick();
    state.quote.timer = setInterval(tick, 250);
    $("review").showModal();
  } catch (refused) {
    endQuote();
    if (!(refused instanceof Refused)) {
      // a transaction is not the one asked for: nothing is signed
      toast(`Nothing was signed: ${refused.message}. The prices are read again.`);
    } else if (refused.code === "tokens") {
      toast("This address holds no test USDC yet. Get some on the perps page, then request the quote again.");
    } else {
      toast(refused.message);
    }
    await readChain();
  }
  return undefined;
}

async function confirm() {
  const pending = state.quote.pending;
  if (!pending || state.quote.stage !== "quoted") return;
  clearInterval(state.quote.timer);
  state.quote.stage = "sending";
  $("review-confirm").disabled = true;
  $("review-cancel").disabled = true;
  $("review-left").textContent = pending.isPrivate
    ? (pending.legs.length > 1 ? "Proving two private entries via Privacy Ring…" : "Proving private entry via Privacy Ring…")
    : (pending.legs.length > 1 ? "Sending your two entries…" : "Sending your entry…");
  try {
    if (pending.isPrivate && state.ringWallet) {
      let lastSig = null;
      for (let i = 0; i < pending.privateQuotes.length; i += 1) {
        if (i > 0) await state.ringWallet.refresh();
        const res = await state.ringWallet.enterContract(pending.privateQuotes[i]);
        lastSig = res?.signature || res?.answer?.signature || lastSig;
      }
      await state.ringWallet.refresh();
      state.ringFunds = state.ringWallet.funds();
      state.ringContracts = state.ringWallet.contracts();
      toast(pending.privateQuotes.length > 1
        ? `Both option legs entered privately via Privacy Ring (BN254 Groth16).`
        : `Entered privately via Privacy Ring (BN254 Groth16)${lastSig ? ` · ${short(lastSig)}` : ""}.`);
    } else {
      const signatures = [];
      for (const bytes of pending.messages) signatures.push(base64(await state.wallet.sign(bytes)));
      if (pending.legs.length === 1) {
        const landed = await ask("api/enter", { body: { id: pending.id, signature: signatures[0] } });
        toast(`Entered · slot ${landed.slot}. Transaction ${short(landed.signature)}.`);
      } else {
        const landed = await ask("api/enter", { body: { id: pending.id, signatures } });
        toast(landed.refused
          ? `Leg 1 was entered and leg ${landed.refused.leg + 1} was not: ${landed.refused.message} You hold leg 1 alone.`
          : `Both legs entered · slot ${landed.entered.at(-1).slot}.`, 14);
      }
    }
    state.legs = [];
  } catch (refused) {
    toast(`${refused.message || "That did not work."} Nothing was entered and no test USDC moved.`, 12);
  } finally {
    $("review-confirm").disabled = false;
    $("review-cancel").disabled = false;
    endQuote();
    await Promise.all([readChain(), readBalance()]);
  }
}

function decline() {
  if (state.quote.stage !== "quoted") return;
  endQuote();
  toast("Quote declined. Nothing was sent.");
}

// ─── reading ─────────────────────────────────────────────────────────────────

async function readData() {
  try {
    const response = await fetch(new URL("../data/options.json", document.baseURI), { cache: "no-cache" });
    if (!response.ok) throw new Error(String(response.status));
    state.data = await response.json();
  } catch {
    state.data = null;
    $("down").hidden = false;
    $("down").textContent = "The options could not be read. Nothing is shown in their place.";
  }
  drawCards();
}

async function readChain() {
  try {
    const live = await ask("api/options");
    // only a test instance is ever shown as running
    state.live = live.test_tokens === true ? live : null;
  } catch {
    state.live = null;
  }
  if (state.live && state.wallet) {
    try {
      state.stakes = (await ask("api/stakes", { query: { taker: state.wallet.address } })).stakes;
    } catch { /* what was held stays shown until the next reading */ }
  } else if (!state.live) {
    state.stakes = [];
  }
  if (state.live && !state.expiryPicked && entry()) {
    state.expiry = bestOpenExpiry(entry());
  }
  draw();
}

async function readBalance() {
  if (ringActive()) {
    try { await state.ringWallet.refresh(); } catch { /* keep cached ring funds */ }
    state.ringFunds = state.ringWallet.funds();
    state.ringContracts = typeof state.ringWallet.contracts === "function" ? state.ringWallet.contracts() : [];
    const bal = ringBalanceMicros();
    state.balance = bal;
    $("balance").textContent = `${shown(bal, 2)} (shielded)`;
    return;
  }
  if (!state.wallet) return;
  try {
    const account = await ask("perps/api/account", { query: { trader: state.wallet.address } });
    // an address with no token account yet holds none
    if (account.balance === null) state.balance = 0n;
    else state.balance = Number.isSafeInteger(account.balance) ? BigInt(account.balance) : null;
  } catch {
    state.balance = null;
  }
  $("balance").textContent = state.balance === null ? "–" : shown(state.balance, 2);
}

async function claimFaucet() {
  if (ringActive()) {
    const button = $("faucet");
    button.disabled = true;
    button.textContent = "Shielding…";
    try {
      await state.ringWallet.refresh();
      let funds = state.ringWallet.funds();
      if (!(Number(funds.waiting) > 0)) {
        toast("Requesting 500 shielded test USDC from Privacy Ring faucet…");
        await state.ringWallet.faucet();
        for (let tries = 0; tries < 20; tries += 1) {
          await new Promise((r) => setTimeout(r, 1000));
          await state.ringWallet.refresh();
          funds = state.ringWallet.funds();
          if (Number(funds.waiting) > 0) break;
        }
      }
      if (Number(funds.waiting) > 0) {
        toast("Depositing into shielded Privacy Ring account note (Groth16 proof)…");
        await state.ringWallet.deposit();
        await state.ringWallet.refresh();
      }
      toast("500 shielded test USDC ready in your Privacy Ring account.");
      await readBalance();
    } catch (error) {
      toast(error.message || "Privacy Ring faucet did not complete.");
    } finally {
      button.textContent = "Get 500 shielded test USDC";
      button.disabled = false;
    }
    return;
  }
  if (!state.wallet) return;
  const button = $("faucet");
  button.disabled = true;
  button.textContent = "Sending…";
  try {
    const gift = await ask("perps/api/faucet", { body: { trader: state.wallet.address } });
    for (let tries = 0; tries < 25; tries += 1) {
      const status = await ask("perps/api/tx", { query: { signature: gift.signature } });
      if (status.done) {
        if (!status.ok) throw new Refused("refused", "The faucet transaction was refused by the chain.");
        toast(`${shown(BigInt(gift.tokens), 0)} test USDC sent to your address.`);
        await readBalance();
        return;
      }
      await new Promise((resolve) => setTimeout(resolve, 1000));
    }
    toast("The faucet transaction is still confirming. Check your balance in a moment.");
  } catch (error) {
    toast(error.message || "The test's service did not answer.");
  } finally {
    button.textContent = "Get test USDC";
    button.disabled = !state.wallet;
  }
}

async function start() {
  $("request").addEventListener("click", request);
  $("review-cancel").addEventListener("click", decline);
  // Escape lets the quote go as Decline does, and not while an entry is being sent
  $("review").addEventListener("cancel", (event) => {
    event.preventDefault();
    decline();
  });
  $("review-confirm").addEventListener("click", confirm);
  $("address-copy").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(state.wallet.address);
      toast(`Copied ${short(state.wallet.address)}.`);
    } catch {
      toast(state.wallet.address);
    }
  });
  $("faucet").addEventListener("click", claimFaucet);
  await readData();
  draw();
  await initRing();
  if (ringActive()) {
    const addr = state.ringWallet.address();
    $("address").textContent = short(addr);
    $("address").title = `${addr}. Privacy Ring shielded address.`;
    $("address-copy").disabled = false;
    $("faucet").disabled = false;
    $("faucet").textContent = "Get 500 shielded test USDC";
  }
  try {
    state.wallet = await openWallet(keys, crypto.subtle);
    if (!ringActive()) {
      $("address").textContent = short(state.wallet.address);
      $("address").title = `${state.wallet.address}. Your address is public.`;
      $("address-copy").disabled = false;
      $("faucet").disabled = false;
    }
  } catch {
    if (!ringActive()) $("address").textContent = "this browser keeps no key";
  }
  await Promise.all([readChain(), readBalance()]);
  setInterval(() => {
    if (document.visibilityState !== "visible" || state.quote.stage !== "idle") return;
    readChain();
    readBalance();
  }, EVERY);
}

start();
