// The zKPI test page: three indices of Solana's own figures and the contracts on them, on
// Solana devnet with test tokens that are worth nothing. A contract is an over and under,
// with YES and NO, or a range of three, with LOW, MID and HIGH. A card that is not approved
// is shown as proposed, with its question and no price and no button.
//
// What it shows comes from three places and nowhere else: `data/zkpi.json`, which
// `python -m zkpi publish` writes from the published indices and the cards; the quote
// service (`kpi-rfq`), which reads the contracts from the chain; and the perps relayer, for a
// perp's mark and the visitor's test tokens. Where one of them does not answer, the page says
// so and shows no figure in its place.
//
// Everything here is public: there is no sealed figure on this page, and it says so where a
// visitor confirms. The visitor's key is the one the perps page made: it is kept by this
// browser and cannot be read out. The page reads every transaction before the key signs it
// (`model.js`).

import { base64, fromBase58, fromBase64, openWallet } from "../perps/wallet.js";
import {
  GLOSSARY, askOf, bySettlement, checkEntry, contractLine, enterable, historyLine, inCollar,
  kindOf, markOf, measuredLine, millionths, paidWhen, placesFor, question, quoteLines, settleLine,
  shown, shownContracts, sideLabel, sidesOf, sourceWords, stakeLine, ticketRows, utc, wordsFor,
} from "./model.js";

const $ = (id) => document.getElementById(id);
const SVG = "http://www.w3.org/2000/svg";
// how often the chain's state is asked for while the page is in view, in milliseconds
const EVERY = 30_000;

const state = {
  data: null,       // data/zkpi.json
  live: null,       // the quote service's answer to `contracts`, or null while it is down
  marks: null,      // the perps relayer's rows, or null
  balance: null,    // the visitor's test USDC, in its smallest unit, or null if not known
  stakes: [],
  wallet: null,
  chosen: {},       // by contract address: the side picked and the units typed
  drawn: "",        // what the contracts were last drawn from, to redraw only on a change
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
    onclick: () => toast(GLOSSARY[key], 12),
  });
}

class Refused extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

async function ask(path, { query, body } = {}) {
  const url = new URL(path, document.baseURI);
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

// ─── the indices ─────────────────────────────────────────────────────────────

function spark(history, figure) {
  const [width, height] = [300, 60];
  const line = historyLine(history, width, height);
  if (!line.path) return el("p", { class: "small", text: "Too few epochs are measured to draw." });
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", "spark");
  svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("role", "img");
  // the chart in words: its span, its range and where it stands now
  svg.setAttribute("aria-label",
    `The index over epochs ${line.from} to ${line.to}: from ${figure(line.low)} to ${figure(line.high)}, now ${figure(history.at(-1).index)}.`);
  const path = document.createElementNS(SVG, "path");
  path.setAttribute("d", line.path);
  svg.append(path);
  return svg;
}

function fact(name, value) {
  return [el("dt", {}, name), el("dd", { class: "mono", text: value })];
}

// Where the index sits in its collar. The place is set on the element itself and not in a
// `style` attribute, which the site's content security policy does not allow.
function collarMark(market) {
  if (market.index === null) return null;
  const mark = el("span", { class: "collar-mark" });
  mark.style.left = `${(inCollar(market.index, market.collar.floor, market.collar.cap) * 100).toFixed(1)}%`;
  return mark;
}

function drawMarket(market) {
  const places = placesFor(market.card.unit);
  const figure = (text) => (text === null || text === undefined ? "none" : shown(millionths(text), places));
  const line = historyLine(market.history, 300, 60);
  const proposed = market.collar.status === "approved" ? "" : `, ${market.collar.status}`;
  const mark = state.marks ? markOf(state.marks, market.card.id, places) : null;
  const inputs = fact("Inputs", market.inputs.length === 0 ? "none" : market.inputs.map((hash) => hash.slice(0, 12)).join(" "));
  inputs[1].title = market.inputs.join("\n");
  const after = market.epoch === null
    ? el("p", { class: "small", text: "No epoch is measured yet." })
    : el("p", { class: "small" }, `The index after epoch ${market.epoch}: an `,
      term("average", `average over ${state.data.index_steps} steps`), " of one observation an epoch.");
  return el("article", { class: "panel market" },
    el("div", { class: "market-head" },
      el("h3", { text: market.card.title }),
      el("span", { class: "ticker mono", text: market.card.id })),
    el("div", {},
      el("span", { class: "market-value mono", text: figure(market.index) }),
      el("span", { class: "market-unit", text: ` ${market.card.unit}` })),
    after,
    spark(market.history, figure),
    line.path ? el("div", { class: "spark-range mono" },
      el("span", { text: `epoch ${line.from}` }),
      el("span", { text: `${figure(line.low)} to ${figure(line.high)}` }),
      el("span", { text: `epoch ${line.to}` })) : null,
    el("div", {
      class: "collar", role: "img",
      "aria-label": `The index sits inside a collar from ${market.collar.floor} to ${market.collar.cap}.`,
    }, collarMark(market)),
    el("div", { class: "collar-ends mono" },
      el("span", { text: `floor ${figure(market.collar.floor)}` }),
      el("span", {}, term("collar", "collar"), proposed),
      el("span", { text: `cap ${figure(market.collar.cap)}` })),
    el("dl", { class: "facts" },
      ...fact(term("observation", "Newest observation"), market.observation === null
        ? "none"
        : `${figure(market.observation)} (epoch ${market.observed_epoch})`),
      ...fact("Average before the collar", figure(market.average)),
      ...fact(term("mark", "Mark on devnet"), mark ?? "not trading"),
      ...fact("Read from", sourceWords(market.source)),
      ...inputs),
    el("div", { class: "market-links" },
      el("a", { class: "ghost-button", href: `#card-${market.card.id}`, text: "How this number is calculated" }),
      el("a", { class: "ghost-button", href: `perps/#${market.card.id}/${state.data.index_steps}E`, text: "Trade this perp" })),
  );
}

function drawMarkets() {
  const data = state.data;
  $("markets").replaceChildren(...(data?.markets ?? []).map(drawMarket));
  $("markets-none").hidden = Boolean(data?.markets?.length);
}

// ─── how each number is calculated ───────────────────────────────────────────

// A whole number with its thousands apart.
function counted(value) {
  return shown(BigInt(value) * 1_000_000n, 0);
}

// A card's rows, in the order a person asks: what it reads, the formula, when, what counts,
// the rounding, who attests and for how long a value can be challenged, and the card itself.
// A row the card or the chain does not give is left out.
function cardRows(card) {
  const live = state.live;
  const rows = [
    ["What it is", card.summary],
    ["Reads", card.reads?.length ? `${card.read_from}. ${card.reads.join(". ")}.` : null],
    ["Formula", card.formula],
    [card.kind === "binary" ? "Window" : "Cadence", card.kind === "binary"
      ? card.window
      : `One observation an epoch, and one step of the index: an average over ${state.data.index_steps} steps.`],
    ["Level", card.level],
    ["On chain", card.kind !== "binary" ? null : card.status === "listed"
      ? "Approved: its contracts are listed and the house quotes them."
      : "Proposed: no contract of it is listed and the house quotes no price for it."],
    ["External price", "None. The index is in its own unit and no price feed enters it."],
    ["Counting rule", [card.includes, card.excludes && `Not counted: ${card.excludes}`].filter(Boolean).join(" ") || null],
    ["Rounding", card.rounding],
    ["A missing input", card.missing],
    ["Attested by", live?.attestors
      ? `${live.attestors.of} attestor${live.attestors.of === 1 ? "" : "s"} on devnet, of which ${live.attestors.needed} must post the same value.`
      : null],
    ["Challenge window", live?.window_slots
      ? `${counted(live.window_slots)} slots after a value is agreed, before it is final and before any payment.`
      : null],
    ["To check it", card.replay],
    ["Card", `Version ${card.version}, hash ${card.sha256}`],
  ];
  return rows.filter(([, text]) => text)
    .flatMap(([name, text]) => [el("dt", { text: name }), el("dd", { text })]);
}

// A link to a card opens it.
function openLinkedCard() {
  const linked = /^#card-[A-Z0-9-]+$/.test(location.hash) ? document.getElementById(location.hash.slice(1)) : null;
  if (linked) linked.open = true;
}

function drawCards() {
  const data = state.data;
  if (!data) return;
  const cards = data.markets.map((market) => market.card);
  for (const entry of data.contracts ?? []) cards.push({ ...entry.card, status: entry.status });
  const open = new Set([...document.querySelectorAll("#card-list details[open]")].map((node) => node.id));
  $("card-list").replaceChildren(...cards.map((card) => el("details", { id: `card-${card.id}`, open: open.has(`card-${card.id}`) },
    el("summary", {}, card.title, el("span", { class: "mono", text: `${card.id} · version ${card.version}` })),
    el("dl", {}, ...cardRows(card)))));
  $("code-hash").textContent = data.code_sha256;
  $("epoch-line").textContent = `Read from ${data.read_from}, to epoch ${data.epoch}.`;
  $("credits").textContent = data.credits.length === 0 ? ""
    : `History before the reader began is from Trillium: ${data.credits.map((credit) => `${credit.name} (${credit.licence})`).join(", ")}.`;
  openLinkedCard();
}

// ─── Earnings Friday ─────────────────────────────────────────────────────────

// The contracts to show, each as `{ row, entry, proposed }` (`shownContracts` in model.js).
function contracts() {
  return shownContracts(state.data, state.live);
}

function chosen(address) {
  state.chosen[address] ??= { side: null, units: "10" };
  return state.chosen[address];
}

// A contract's sides with no price and nothing to press: each side's name and where the sum
// must fall for it to be paid.
function boundsList(contract, words) {
  const sides = sidesOf(contract, words).filter((side) => side.bounds);
  if (sides.length === 0) return null;
  return el("dl", { class: "facts bounds" },
    ...sides.flatMap((side) => [
      el("dt", { class: "mono", text: side.label }), el("dd", { text: side.bounds })]));
}

function drawContract({ row: contract, entry, proposed }) {
  const now = Date.now() / 1000;
  const card = entry?.card ?? null;
  const words = wordsFor(entry);
  const range = kindOf(contract) === "range";
  const label = [card?.id ?? contract.card, range ? "range of three" : "over and under"]
    .filter(Boolean).join(" · ");
  const status = proposed ? "proposed, not listed" : contract.state;
  const pays = range
    ? ["One side of this ", term("range", "range of three"), " is paid 1.00 test USDC a ", term("unit", "unit"), ": the one the sum falls on. "]
    : ["YES is paid 1.00 test USDC a ", term("unit", "unit"), " if the answer is yes, and NO if it is no. "];
  const panel = el("article", { class: `panel contract${proposed ? " is-proposed" : ""}` },
    el("div", { class: "contract-head" },
      el("span", { class: "lbl", text: label }),
      status ? el("span", {
        class: `contract-state mono${contract.state === "open" && !proposed ? " is-open" : ""}`, text: status,
      }) : null),
    el("h3", { class: "question", text: question(contract, words) }),
    el("p", { class: "small" }, ...pays,
      card ? el("a", { href: `#card-${card.id}`, text: "How this number is calculated" }) : null));
  const stops = contract.closes_at && !proposed && (!contract.state || contract.state === "open")
    ? el("p", { class: "small", text: `Entries stop at ${utc(contract.closes_at)}.` }) : null;
  if (proposed) {
    // a card that is not approved: its question, its sides in words and how its price rule
    // did on history. No price, and nothing to press.
    const bounds = boundsList(contract, words);
    if (bounds) panel.append(bounds);
    panel.append(el("p", { class: "small" }, "This card is ", term("proposed", "proposed"),
      ". No contract of it is listed, and the house quotes no price for it."));
    const measured = measuredLine(entry.measured, entry.sides);
    if (measured) panel.append(el("p", { class: "small", text: measured }));
    if (contract.state) panel.append(el("p", { text: contractLine(contract, now, words) }));
    return panel;
  }
  if (!contract.state) {
    const bounds = range ? boundsList(contract, words) : null;
    if (bounds) panel.append(bounds);
    if (stops) panel.append(stops);
    return panel;
  }
  panel.append(el("p", { text: contractLine(contract, now, words) }));
  if (stops) panel.append(stops);
  if (!enterable({ row: contract, proposed })) {
    const bounds = range ? boundsList(contract, words) : null;
    if (bounds) panel.append(bounds);
    return panel;
  }

  const pick = chosen(contract.contract);
  const most = state.live.most_units;
  const offered = sidesOf(contract, words);
  const names = offered.map((side) => side.label);
  const pickWords = `Pick ${names.slice(0, -1).join(", ")} or ${names.at(-1)}`;
  const note = el("p", { class: "entry-note", role: "status" });
  const rows = {
    pays: el("dd", { class: "mono" }), receives: el("dd", { class: "mono" }), profit: el("dd", { class: "mono" }),
  };
  const go = el("button", { class: "cta", type: "button", onclick: () => request(contract, words, note) });
  const sides = {};
  // the ticket's figures and its button follow the side and the size without the card being
  // drawn again, so the size being typed and the keyboard's place are kept
  const refresh = () => {
    for (const [name, button] of Object.entries(sides)) {
      button.classList.toggle("on", pick.side === name);
      button.setAttribute("aria-pressed", pick.side === name ? "true" : "false");
    }
    const price = pick.side ? askOf(contract, pick.side) : null;
    const figures = pick.side ? ticketRows(price, Number(pick.units)) : null;
    for (const [name, node] of Object.entries(rows)) node.textContent = figures ? `${figures[name]} test USDC` : "–";
    go.disabled = state.quote.stage !== "idle" || !state.wallet || !pick.side || price === null;
    if (state.quote.stage === "requesting") go.textContent = "Requesting quote…";
    else if (!state.wallet) go.textContent = "This browser keeps no key";
    else go.textContent = pick.side ? "Request quote" : pickWords;
  };
  for (const side of offered) {
    sides[side.name] = el("button", {
      class: `ask ask-${side.name}`, type: "button", disabled: side.ask === null,
      onclick: () => {
        pick.side = side.name;
        note.textContent = "";
        refresh();
      },
    }, el("span", { class: "ask-side mono", text: side.label }),
    range ? el("span", { class: "ask-bounds", text: side.bounds }) : null,
    el("span", { class: "ask-price mono", text: side.ask ?? "no offer" }));
  }
  const units = el("input", {
    type: "number", inputmode: "numeric", min: "1", max: String(most), step: "1", value: pick.units,
    id: `units-${contract.contract}`,
    oninput: (event) => {
      pick.units = event.target.value;
      refresh();
    },
  });
  const chip = (count) => el("button", {
    class: "mini", type: "button", text: String(count),
    onclick: () => {
      pick.units = String(count);
      units.value = pick.units;
      refresh();
    },
  });
  const sizes = [10, 50, 100, most].filter((count, at, all) => count <= most && all.indexOf(count) === at);
  panel.append(
    el("div", {
      class: `asks${range ? " asks-3" : ""}`, role: "group",
      "aria-label": "Side, with the house's price for one unit in test USDC",
    }, ...offered.map((side) => sides[side.name])),
    el("div", { class: "entry" },
      el("label", { for: units.id }, "Units · each pays 1.00 test USDC if you are right", units),
      el("div", { class: "chips", role: "group", "aria-label": "Quick sizes" }, ...sizes.map(chip))),
    el("dl", { class: "facts ticket-rows" },
      el("dt", { text: "You pay, about" }), rows.pays,
      el("dt", { text: "You receive if right" }), rows.receives,
      el("dt", { text: "Profit if right, before the fee" }), rows.profit),
    go, note,
    el("p", { class: "small", text: offered.every((side) => side.ask === null)
      ? "The house offers no side now. It prices again with the next observation."
      : `A price is what one unit costs, in test USDC. The house quotes up to ${most} units at a time, and a quote is for your address alone.` }),
  );
  refresh();
  return panel;
}

// The notice bar's line: when the next contract's last observation is expected.
function drawSettles() {
  // a proposed card's contract is not listed, so it is not what the bar counts down to
  const next = contracts()
    .filter(({ row, proposed }) => !proposed && row.settles_on && row.state !== "settled" && row.state !== "pays back")
    .map(({ row }) => row)
    .sort((a, b) => a.settles_on - b.settles_on)[0];
  $("settles").textContent = next ? settleLine(next.settles_on, Date.now() / 1000) : "No contract is listed";
}

// How a contract settles, in the program's own settings, once they can be read.
function drawSettling() {
  const live = state.live;
  $("settling").hidden = !live?.attestors || !live.window_slots;
  if ($("settling").hidden) return;
  const { needed, of } = live.attestors;
  $("settling-steps").replaceChildren(...[
    "Each epoch's observation is posted to the chain with the hash of the inputs it was made from.",
    `${needed} of ${of} attestor${of === 1 ? "" : "s"} must post the same value. It can be replaced for ${counted(live.window_slots)} slots, the challenge window.`,
    "After the window the value is final and is counted into the contract. When all its epochs are counted the contract settles, and anyone's transaction pays the side that was right.",
    "A contract whose epochs are not all counted in time pays each side back what it put in.",
  ].map((text) => el("li", { text })));
}

function drawContracts() {
  const rows = contracts();
  // drawn again only when what they are drawn from has changed: a reading that says the same
  // moves nothing on the page
  const from = JSON.stringify([rows, state.live?.most_units ?? null, Boolean(state.wallet), state.quote.stage === "requesting"]);
  if (from !== state.drawn) {
    state.drawn = from;
    // by when they settle, soonest first: one heading a settlement, and its contracts under it
    $("contracts").replaceChildren(...bySettlement(rows).map((group) => el("section", { class: "settle-group" },
      el("h3", { class: "settle-head", text: group.settles_on
        ? `Last observation before ${utc(group.settles_on)}`
        : "No longer in the published file" }),
      el("div", { class: "contracts" }, ...group.items.map(drawContract)))));
  }
  const listed = rows.filter(({ proposed }) => !proposed).length;
  const none = $("contracts-none");
  if (!state.live) {
    none.hidden = false;
    none.textContent = listed
      ? "The quote service is not running, so no price is shown and nothing can be entered."
      : "The quote service is not running.";
  } else {
    none.hidden = listed > 0;
    none.textContent = "No contract is listed yet.";
  }
  const network = $("network");
  network.textContent = state.live ? String(state.live.network).toUpperCase() : "NOT RUNNING";
  network.classList.toggle("off", !state.live);
  network.classList.toggle("on", Boolean(state.live));
  drawSettles();
  drawSettling();
}

function drawStakes() {
  const byAddress = new Map((state.live?.contracts ?? []).map((contract) => [contract.contract, contract]));
  $("stakes-wrap").hidden = state.stakes.length === 0;
  $("stakes").replaceChildren(...state.stakes.map((stake) => {
    const contract = byAddress.get(stake.contract);
    const where = contract
      ? `${contract.card ? `${contract.card}, epochs` : "Epochs"} ${contract.first_epoch} to ${contract.last_epoch}: ` : "";
    return el("li", { text: `${where}${stakeLine(stake)}` });
  }));
}

// ─── a quote's life: requested, quoted, then confirmed, declined or run out ──

function setStage(stage) {
  state.quote.stage = stage;
  drawContracts();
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

async function request(contract, words, note) {
  const pick = chosen(contract.contract);
  const say = (text) => {
    note.textContent = text;
    note.classList.add("is-bad");
  };
  const units = Number(pick.units);
  if (!Number.isInteger(units) || units < 1 || units > state.live.most_units) {
    return say(`Units are a whole number from 1 to ${state.live.most_units}.`);
  }
  const shownPrice = askOf(contract, pick.side);
  // the cost at the price shown, against what the address holds, before anything is asked
  const cost = BigInt(units) * millionths(shownPrice);
  if (state.balance !== null && cost > state.balance) {
    return say(`This needs about ${shown(cost, 2)} test USDC and your address holds ${shown(state.balance, 2)}. Reduce the size, or get test USDC on the perps page.`);
  }
  setStage("requesting");
  try {
    const answer = await ask("api/quote", { body: {
      taker: state.wallet.address, contract: contract.contract, side: pick.side, units,
    } });
    const bytes = fromBase64(answer.message);
    // the page reads what the service made before the key is asked for anything
    const checked = checkEntry(bytes, {
      me: state.wallet.publicKey,
      relayer: fromBase58(state.live.relayer),
      program: fromBase58(state.live.program),
      maker: fromBase58(state.live.maker),
      contract: fromBase58(contract.contract),
      asked: { side: pick.side, units, price: shownPrice },
    });
    const summary = quoteLines(checked, answer, units, pick.side, paidWhen(contract, pick.side, words));
    const life = Number(state.live.quote_secs) > 0 ? Number(state.live.quote_secs) : 30;
    state.quote.pending = { id: answer.id, bytes, units, side: pick.side };
    state.quote.ends = Date.now() + life * 1000;
    $("review-price").textContent = summary.price;
    $("review-lines").replaceChildren(...summary.lines.map((text) => el("li", { text })));
    $("review-worst").textContent = summary.worst;
    $("review-bar").max = life;
    setStage("quoted");
    tick();
    state.quote.timer = setInterval(tick, 250);
    $("review").showModal();
  } catch (refused) {
    endQuote();
    if (!(refused instanceof Refused)) {
      // the transaction is not the one asked for: nothing is signed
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
  $("review-left").textContent = "Sending your entry…";
  try {
    const signature = base64(await state.wallet.sign(pending.bytes));
    const landed = await ask("api/enter", { body: { id: pending.id, signature } });
    toast(`Entered · slot ${landed.slot}. ${pending.units} ${sideLabel(pending.side)}. Transaction ${short(landed.signature)}.`);
  } catch (refused) {
    // an entry is one transaction: it lands whole or not at all
    toast(`${refused.message || "That did not work."} Nothing was entered and no test USDC moved.`, 12);
  } finally {
    $("review-confirm").disabled = false;
    $("review-cancel").disabled = false;
    endQuote();
    await Promise.all([readChain(), readPerps()]);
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
    const response = await fetch(new URL("data/zkpi.json", document.baseURI), { cache: "no-cache" });
    if (!response.ok) throw new Error(String(response.status));
    state.data = await response.json();
  } catch {
    state.data = null;
    $("down").hidden = false;
    $("down").textContent = "The indices could not be read. Nothing is shown in their place.";
  }
  drawMarkets();
  drawCards();
}

async function readChain() {
  const settings = JSON.stringify([state.live?.attestors, state.live?.window_slots]);
  try {
    const live = await ask("api/contracts");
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
  drawContracts();
  drawStakes();
  // the cards say how a value becomes final, from the program's own settings
  if (settings !== JSON.stringify([state.live?.attestors, state.live?.window_slots])) drawCards();
}

async function readPerps() {
  const before = JSON.stringify(state.marks);
  try {
    state.marks = (await ask("perps/api/markets")).rows;
  } catch {
    state.marks = null;
  }
  if (JSON.stringify(state.marks) !== before) drawMarkets();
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
        await readPerps();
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
  window.addEventListener("hashchange", openLinkedCard);
  await readData();
  try {
    state.wallet = await openWallet(keys, crypto.subtle);
    $("address").textContent = short(state.wallet.address);
    $("address").title = `${state.wallet.address}. Your address is public.`;
    $("address-copy").disabled = false;
    $("faucet").disabled = false;
  } catch {
    $("address").textContent = "this browser keeps no key";
  }
  await Promise.all([readChain(), readPerps()]);
  setInterval(() => {
    drawSettles();
    if (document.visibilityState !== "visible" || state.quote.stage !== "idle") return;
    readChain();
    readPerps();
  }, EVERY);
}

start();
