// The zKPI Maker Desk (/makers/): incoming confidential eRFQ requests, preserved draft prices,
// inventory tracking with 1-click hedge links, auto-quote settings, and full observer sealing.

import {
  MAKER_VISIBILITY,
  applyQuoteFill,
  deskStats,
  liveRequestsFromDevnet,
  mergeRequests,
  sampleRequestsFromMarkets,
  suggestedPrice,
} from "./model.js";
import { VIEW_OBSERVER, VIEW_OWNER, createValueNode, mountShell } from "../shell.js";

const $ = (id) => document.getElementById(id);

const state = {
  markets: [],
  requests: [],
  inventory: {},
  recent: [],
  dismissedIds: new Set(),
  liveStream: false,
  seq: 904,
  autoQuote: false,
  maxAutoLots: 5,
  markups: { perpBps: 35, binaryCents: 3, optionBps: 50 },
  shell: null,
};

function el(tag, attrs = {}, ...children) {
  const node = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v === null || v === undefined || v === false) continue;
    if (k === "class") node.className = v;
    else if (k === "text") node.textContent = v;
    else if (k.startsWith("on")) node.addEventListener(k.slice(2), v);
    else node.setAttribute(k, v === true ? "" : String(v));
  }
  for (const child of children) if (child) node.append(child);
  return node;
}

function toast(msg) {
  const node = $("toast");
  node.textContent = msg;
  node.classList.add("show");
  setTimeout(() => node.classList.remove("show"), 5000);
}

function isObserver() {
  return state.shell ? state.shell.getView() === VIEW_OBSERVER : false;
}

function submitQuote(req) {
  const price = Number(req.draftPrice);
  if (!Number.isFinite(price) || price <= 0) {
    toast("Enter a positive quote price.");
    return;
  }
  const { inventory, spreadEarned } = applyQuoteFill(state.inventory, {
    market: req.market,
    takerSide: req.side,
    lots: req.lots,
    fillPrice: price,
    mid: req.mid,
  });
  state.inventory = inventory;
  state.dismissedIds.add(req.id);
  state.requests = state.requests.filter((r) => r.id !== req.id);
  state.recent = [
    {
      id: req.id,
      market: req.market,
      side: req.side,
      lots: req.lots,
      outcome: "won",
      spreadEarned,
    },
    ...state.recent,
  ].slice(0, 12);
  toast(req.simulated
    ? `Quoted ${req.market} at ${price.toFixed(2)} (sample devnet fill).`
    : `Quoted ${req.market} at ${price.toFixed(2)} on devnet stream.`);
  drawAll();
}

function passRequest(req) {
  state.dismissedIds.add(req.id);
  state.requests = state.requests.filter((r) => r.id !== req.id);
  state.recent = [
    {
      id: req.id,
      market: req.market,
      side: req.side,
      lots: req.lots,
      outcome: "passed",
      spreadEarned: 0,
    },
    ...state.recent,
  ].slice(0, 12);
  drawAll();
}

function drawRequests() {
  const host = $("request-list");
  if (isObserver()) {
    host.replaceChildren(
      el(
        "div",
        { class: "panel sealed-desk-box" },
        el("p", { class: "small", text: "In the observer view, incoming maker requests, quotes, and inventory are sealed." }),
        el("span", { class: "seal-bar is-lg", role: "img", "aria-label": "Sealed figure" }),
      ),
    );
    return;
  }
  if (state.requests.length === 0) {
    host.replaceChildren(el("p", { class: "small panel", text: "No open quote requests. Click New sample request to simulate one." }));
    return;
  }
  host.replaceChildren(
    ...state.requests.map((req) => {
      const input = el("input", {
        class: "desk-input mono",
        type: "text",
        value: req.draftPrice,
        "aria-label": `Quote price for ${req.id}`,
        oninput: (e) => {
          req.draftPrice = e.target.value;
        },
      });
      return el(
        "article",
        { class: "panel request-card" },
        el(
          "div",
          { class: "req-head" },
          el("strong", { class: "mono", text: `${req.id} · ${req.market}` }),
          el("span", { class: "mono small req-badge", text: req.simulated ? "SIMULATED SAMPLE" : "LIVE eRFQ" }),
        ),
        el(
          "dl",
          { class: "facts" },
          el("dt", { text: "Taker identity" }),
          el("dd", {}, el("span", { class: "seal-bar is-md", role: "img", "aria-label": "Sealed figure" })),
          el("dt", { text: "Request" }),
          el("dd", { class: "mono", text: `Taker ${req.side}s ${req.lots} lots` }),
          el("dt", { text: "Index mid" }),
          el("dd", { class: "mono", text: `${Number(req.mid).toFixed(2)} ${req.unit}` }),
          el("dt", { text: "Response window" }),
          el("dd", { class: "mono", text: `${req.ttlSeconds}s` }),
        ),
        el(
          "div",
          { class: "req-actions" },
          input,
          el("button", { type: "button", class: "cta", text: "Quote", onclick: () => submitQuote(req) }),
          el("button", { type: "button", class: "ghost-button", text: "Pass", onclick: () => passRequest(req) }),
        ),
      );
    }),
  );
}

function drawInventory() {
  const body = $("inventory-rows");
  if (isObserver()) {
    body.replaceChildren(
      el("tr", {}, el("td", { colspan: "5" }, el("span", { class: "seal-bar is-lg", role: "img", "aria-label": "Sealed figure" }))),
    );
    return;
  }
  const rows = Object.values(state.inventory);
  if (rows.length === 0) {
    body.replaceChildren(el("tr", {}, el("td", { colspan: "5", class: "small", text: "No filled quote inventory yet." })));
    return;
  }
  body.replaceChildren(
    ...rows.map((row) =>
      el(
        "tr",
        {},
        el("td", { class: "mono", text: row.market }),
        el("td", {}, createValueNode({ value: `${row.netLots > 0 ? "+" : ""}${row.netLots} lots`, privacy: "sealed", width: "sm", view: VIEW_OWNER })),
        el("td", { class: "mono", text: row.avgPrice.toFixed(2) }),
        el("td", { class: "mono", text: String(row.fills) }),
        el("td", {}, el("a", { class: "mini", href: `../private/?market=${encodeURIComponent(row.market)}`, text: "Hedge" })),
      )),
  );
}

function drawRecent() {
  const body = $("recent-rows");
  if (isObserver()) {
    body.replaceChildren(
      el("tr", {}, el("td", { colspan: "5" }, el("span", { class: "seal-bar is-lg", role: "img", "aria-label": "Sealed figure" }))),
    );
    return;
  }
  if (state.recent.length === 0) {
    body.replaceChildren(el("tr", {}, el("td", { colspan: "5", class: "small", text: "No completed requests yet." })));
    return;
  }
  body.replaceChildren(
    ...state.recent.map((row) =>
      el(
        "tr",
        {},
        el("td", { class: "mono", text: row.id }),
        el("td", { class: "mono", text: row.market }),
        el("td", { class: "mono", text: `${row.side} ${row.lots}` }),
        el("td", { class: "mono", text: row.outcome }),
        el("td", { class: "mono", text: `${Number(row.spreadEarned || 0).toFixed(2)} test USDC` }),
      )),
  );
}

function drawStats() {
  const stats = deskStats(state.recent);
  const view = isObserver() ? VIEW_OBSERVER : VIEW_OWNER;
  const rows = [
    ["Requests seen", String(stats.seen)],
    ["Quoted", String(stats.quoted)],
    ["Filled", String(stats.filled)],
    ["Fill rate", stats.fillRate],
    ["Spread earned", stats.spreadEarned],
  ];
  $("desk-stats").replaceChildren(
    ...rows.flatMap(([k, v]) => [
      el("dt", { text: k }),
      el("dd", {}, createValueNode({ value: v, privacy: "sealed", width: "sm", view })),
    ]),
  );
}

function drawVisibility() {
  $("visibility-body").replaceChildren(
    el("p", { class: "lbl", text: "What this desk sees" }),
    el("ul", { class: "vis-list" }, ...MAKER_VISIBILITY.sees.map((t) => el("li", { class: "small", text: t }))),
    el("p", { class: "lbl", text: "Never shown to makers" }),
    el("ul", { class: "vis-list" }, ...MAKER_VISIBILITY.neverSees.map((t) => el("li", { class: "small", text: t }))),
    el("p", { class: "small", text: MAKER_VISIBILITY.operatorNote }),
  );
}

function drawAll() {
  drawRequests();
  drawInventory();
  drawRecent();
  drawStats();
}

function addSampleRequest() {
  const pool = state.markets.length
    ? state.markets
    : [{ id: "JITO-TIP", unit: "SOL / epoch", latest: { index: "1478.55" } }];
  const picked = pool[state.seq % pool.length];
  const side = state.seq % 2 === 0 ? "buy" : "sell";
  const lots = (state.seq % 4) + 1;
  const mid = Number(picked.latest?.index ?? 100);
  const incoming = [
    ...state.requests,
    {
      id: `REQ-${state.seq++}`,
      market: picked.id,
      product: "perp",
      side,
      lots,
      mid,
      unit: picked.unit,
      ttlSeconds: 30,
      state: "open",
      simulated: true,
    },
  ];
  state.requests = mergeRequests(state.requests, incoming, state.markups);
  if (state.autoQuote) {
    const newest = state.requests.at(-1);
    if (newest && newest.lots <= state.maxAutoLots) {
      submitQuote(newest);
      return;
    }
  }
  drawAll();
}

async function syncLiveStream() {
  const [contractsRes, perpsRes] = await Promise.allSettled([
    fetch(new URL("../api/contracts", document.baseURI), { cache: "no-store" }).then((r) => (r.ok ? r.json() : null)),
    fetch(new URL("../perps/api/markets", document.baseURI), { cache: "no-store" }).then((r) => (r.ok ? r.json() : null)),
  ]);
  const contractsPayload = contractsRes.status === "fulfilled" ? contractsRes.value : null;
  const perpsPayload = perpsRes.status === "fulfilled" ? perpsRes.value : null;
  const resolved = liveRequestsFromDevnet({
    contractsPayload,
    perpsPayload,
    markets: state.markets,
  });
  state.liveStream = resolved.live;
  const badge = $("network");
  badge.textContent = resolved.sourceLabel;
  badge.className = `venue mono ${resolved.live ? "on" : "off"}`;
  $("stream-note").textContent = resolved.note;

  const incoming = resolved.live
    ? resolved.requests.filter((r) => !state.dismissedIds.has(r.id))
    : (state.requests.length > 0 ? state.requests : resolved.requests.filter((r) => !state.dismissedIds.has(r.id)));
  state.requests = mergeRequests(state.requests, incoming, state.markups);
  drawAll();
}

async function boot() {
  state.shell = mountShell({
    rootPrefix: "../",
    activeNav: "makers",
    showSummaryTiles: true,
    getSummary: () => {
      const s = deskStats(state.recent);
      return {
        freeShielded: "0.00 test USDC",
        lockedMargin: "0.00 test USDC",
        unrealisedPnl: s.spreadEarned,
        publicOi: `${state.markets.length || 9} collared markets`,
      };
    },
    onStateChange: () => drawAll(),
  });
  drawVisibility();
  try {
    const resp = await fetch("/data/day1_markets.json", { cache: "no-store" });
    if (resp.ok) {
      const doc = await resp.json();
      state.markets = doc.markets ?? [];
    }
  } catch { /* fallback sample prices */ }
  await syncLiveStream();
  setInterval(() => {
    if (document.visibilityState === "visible") syncLiveStream();
  }, 15_000);

  $("refresh-requests").addEventListener("click", addSampleRequest);
  $("auto-quote").addEventListener("change", (e) => {
    state.autoQuote = e.target.checked;
  });
  $("markup-perp").addEventListener("input", (e) => {
    state.markups.perpBps = Number(e.target.value) || 35;
  });
  $("markup-binary").addEventListener("input", (e) => {
    state.markups.binaryCents = Number(e.target.value) || 3;
  });
  $("markup-option").addEventListener("input", (e) => {
    state.markups.optionBps = Number(e.target.value) || 50;
  });
  $("max-auto-lots").addEventListener("input", (e) => {
    state.maxAutoLots = Number(e.target.value) || 5;
  });
  // Refresh draft suggestion for untouched requests only when markup changes via helper
  void suggestedPrice;
  void sampleRequestsFromMarkets;
  drawAll();
}

boot();
