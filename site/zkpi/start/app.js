// The Start page: one-step devnet onboarding, live venue status, and goal-driven routing.

import {
  CHECKLIST_STEPS, PLAN_GOALS, faucetLabel, goalCards, openWallet, shown, sizeGoalPlan, venueRows,
} from "./model.js";
import { VIEW_OBSERVER, VIEW_OWNER, createValueNode, mountShell } from "../shell.js";
import { historyLine } from "../model.js";

const $ = (id) => document.getElementById(id);
const SVG = "http://www.w3.org/2000/svg";

const state = {
  data: null,
  day1: null,
  perps: null,
  contracts: null,
  vaults: null,
  wallet: null,
  balance: null,
  busy: false,
  hedgeView: VIEW_OWNER,
  goalId: PLAN_GOALS[0].id,
  planInputs: { solStaked: 5000, months: 6, dailyFees: 10000, protocol: "SOL-BURN", depositUsdc: 25000, exposureUsdc: 100000 },
  checklistHidden: false,
  checkedSteps: {},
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

async function ask(path, { query, body } = {}) {
  const url = new URL(`../${path}`, document.baseURI);
  for (const [name, value] of Object.entries(query ?? {})) url.searchParams.set(name, value);
  const response = await fetch(url, body === undefined ? { cache: "no-store" } : {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  let answer = null;
  try { answer = await response.json(); } catch { /* not JSON */ }
  if (!response.ok || answer === null) {
    throw new Error(answer?.message ?? "The test's service did not answer.");
  }
  return answer;
}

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

function svgEl(tag, attrs = {}, ...children) {
  const node = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) {
    if (v !== null && v !== undefined && v !== false) node.setAttribute(k, String(v));
  }
  for (const c of children) if (c) node.append(c);
  return node;
}

function fmtFlagshipVal(raw, unit) {
  const n = Number(raw);
  if (!Number.isFinite(n)) return "-";
  if (String(unit).includes("percent")) return n.toFixed(2);
  return n.toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

function drawFlagship() {
  const host = $("flagship-markets");
  const baseMarkets = state.data?.markets ?? [];
  const byId = new Map(baseMarkets.map((m) => [m.card.id, m]));
  const specs = [
    { id: "JITO-MEV-PERP", ticker: "JITO-TIP", title: "Jito MEV Tips" },
    { id: "SOL-REV-PERP", ticker: "SOL-REV-PERP", title: "Solana Fee Burn" },
    { id: "SOL-APY-PERP", ticker: "SOL-APY-PERP", title: "Solana Staking Return" },
  ];
  const cards = specs.map((spec) => {
    const m = byId.get(spec.id);
    if (!m) return null;
    const unit = m.card.unit;
    const floor = Number(m.collar?.floor ?? 0);
    const cap = Number(m.collar?.cap ?? 1);
    const idx = Number(m.index ?? 0);
    const pct = cap > floor ? Math.max(2, Math.min(98, ((idx - floor) / (cap - floor)) * 100)) : 50;
    const line = historyLine(m.history ?? [], 260, 48);
    const sparkSvg = line.path
      ? svgEl("svg", { class: "flagship-spark", viewBox: "0 0 260 48", role: "img", "aria-label": `${spec.title} 7-epoch history` },
        svgEl("path", { class: "flagship-spark-line", d: line.path }))
      : null;
    const collarSvg = svgEl(
      "svg",
      { class: "flagship-collar-svg", viewBox: "0 0 100 12", role: "img", "aria-label": `Collar floor ${floor} to cap ${cap}` },
      svgEl("line", { class: "flagship-collar-track", x1: 2, y1: 6, x2: 98, y2: 6 }),
      svgEl("circle", { class: "flagship-collar-dot", cx: pct.toFixed(1), cy: 6, r: 4 }),
    );
    const inputHash = (m.inputs?.[0]?.sha256 || "on-chain").slice(0, 12);
    return el(
      "article",
      { class: "panel flagship-card" },
      el("div", { class: "flagship-head" },
        el("h3", { text: spec.title }),
        el("span", { class: "ticker mono", text: spec.ticker })),
      el("div", { class: "flagship-metric" },
        el("span", { class: "flagship-value mono", text: fmtFlagshipVal(m.index, unit) }),
        el("span", { class: "flagship-unit", text: unit })),
      sparkSvg,
      collarSvg,
      el("div", { class: "flagship-collar-ends mono" },
        el("span", { text: `Floor ${fmtFlagshipVal(floor, unit)}` }),
        el("span", { text: `Cap ${fmtFlagshipVal(cap, unit)}` })),
      el("div", { class: "flagship-actions" },
        el("a", { class: "cta", href: `../perps/#${spec.id}/7E/buy`, text: "Long Activity" }),
        el("a", { class: "ghost-button", href: `../perps/#${spec.id}/7E/sell`, text: "Hedge (Shielded)" })),
      el("details", { class: "l1-proof" },
        el("summary", { class: "mono" },
          el("span", { text: "Inspect L1 Proof" }),
          el("span", { text: "v" })),
        el("div", { class: "l1-proof-body" },
          el("dl", { class: "facts" },
            el("dt", { text: "Newest observation" }),
            el("dd", { class: "mono", text: m.observation === null ? "pending" : `${fmtFlagshipVal(m.observation, unit)} (epoch ${m.observed_epoch})` }),
            el("dt", { text: "Average before collar" }),
            el("dd", { class: "mono", text: fmtFlagshipVal(m.average, unit) }),
            el("dt", { text: "Inputs hash" }),
            el("dd", { class: "mono", text: inputHash })),
          el("code", { class: "small mono", text: `python -m zkpi replay --market ${spec.ticker}` }))),
    );
  }).filter(Boolean);
  host.replaceChildren(...cards);
}

function drawHedgePreview() {
  const view = state.hedgeView;
  $("hedge-view-you").classList.toggle("is-active", view === VIEW_OWNER);
  $("hedge-view-you").setAttribute("aria-pressed", String(view === VIEW_OWNER));
  $("hedge-view-others").classList.toggle("is-active", view === VIEW_OBSERVER);
  $("hedge-view-others").setAttribute("aria-pressed", String(view === VIEW_OBSERVER));
  const jito = (state.data?.markets ?? []).find((m) => m.card.id === "JITO-MEV-PERP");
  const markText = jito ? `${fmtFlagshipVal(jito.index, jito.card.unit)} SOL / epoch` : "1,400.00 SOL / epoch";
  const rows = [
    { label: "Market & public mark", value: `JITO-TIP · ${markText}`, privacy: "public", width: "lg" },
    { label: "Your hedge direction & size", value: "Short 5.000 lots", privacy: "sealed", width: "md" },
    { label: "Shielded margin locked", value: "1,000.00 test USDC", privacy: "sealed", width: "md" },
    { label: "Your wallet identity on-chain", value: state.wallet ? short(state.wallet.address) : "Hidden (BN254 proof)", privacy: "sealed", width: "md" },
  ];
  $("hedge-preview-rows").replaceChildren(...rows.map((r) => el(
    "div",
    { class: "hedge-preview-row" },
    el("dt", { text: r.label }),
    el("dd", {}, createValueNode({ value: r.value, privacy: r.privacy, width: r.width, view })),
  )));
}

function draw() {
  drawFlagship();
  drawHedgePreview();
  const liveAny = Boolean(state.perps || state.contracts || state.vaults);
  const badge = $("network");
  badge.textContent = liveAny ? "DEVNET TEST" : "NOT RUNNING";
  badge.className = `venue mono ${liveAny ? "on" : "off"}`;

  $("balance").textContent = state.balance === null ? "–" : `${shown(state.balance, 2)} test USDC`;
  const button = $("faucet");
  button.disabled = !state.wallet || !state.perps || state.busy;
  button.textContent = faucetLabel(state);

  $("venues").replaceChildren(...venueRows(state).map((row) => el(
    "li", { class: "venue-row" },
    el("span", { class: "venue-name", text: row.name }),
    el("span", { class: `venue-state mono${row.live ? " is-live" : ""}`, text: row.detail }),
  )));

  $("goal-list").replaceChildren(...goalCards(state).map((card) => el(
    "article", { class: "panel goal-card" },
    el("span", { class: "lbl", text: card.tag }),
    el("h3", { text: card.title }),
    el("p", { text: card.body }),
    el("p", { class: "goal-stat mono", text: card.stat }),
    el("div", { class: "goal-links" }, ...card.links.map((link) => el(
      "a", { class: "ghost-button", href: link.href, text: link.label },
    ))),
  )));
}

async function readBalance() {
  if (!state.wallet) return;
  try {
    const account = await ask("perps/api/account", { query: { trader: state.wallet.address } });
    if (account.balance === null) state.balance = 0n;
    else state.balance = Number.isSafeInteger(account.balance) ? BigInt(account.balance) : null;
  } catch {
    state.balance = null;
  }
  draw();
}

async function waitTx(signature) {
  for (let tries = 0; tries < 25; tries += 1) {
    const status = await ask("perps/api/tx", { query: { signature } });
    if (status.done) return status.ok;
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
  return false;
}

async function claimFaucet() {
  if (!state.wallet || !state.perps || state.busy) return;
  state.busy = true;
  $("faucet-note").textContent = "Requesting test USDC on devnet…";
  draw();
  try {
    const gift = await ask("perps/api/faucet", { body: { trader: state.wallet.address } });
    const ok = await waitTx(gift.signature);
    if (!ok) throw new Error("The faucet transaction did not confirm in time.");
    const amount = shown(BigInt(gift.tokens), 0);
    $("faucet-note").textContent = `${amount} test USDC confirmed on devnet.`;
    toast(`${amount} test USDC sent to your address.`);
    await readBalance();
  } catch (error) {
    $("faucet-note").textContent = error.message;
    toast(error.message);
  } finally {
    state.busy = false;
    draw();
  }
}

async function readAll() {
  const [data, perps, contracts, vaults] = await Promise.allSettled([
    fetch(new URL("../data/zkpi.json", document.baseURI), { cache: "no-store" })
      .then((res) => (res.ok ? res.json() : null)),
    ask("perps/api/markets"),
    ask("api/contracts"),
    ask("vaults/api/vaults"),
  ]);
  state.data = data.status === "fulfilled" ? data.value : null;
  state.perps = perps.status === "fulfilled"
    && (perps.value?.test_tokens === true || Array.isArray(perps.value?.rows))
    ? perps.value
    : null;
  state.contracts = contracts.status === "fulfilled" && contracts.value?.test_tokens === true ? contracts.value : null;
  state.vaults = vaults.status === "fulfilled" && vaults.value?.test_tokens === true ? vaults.value : null;

  if (state.data?.epoch !== undefined) {
    $("epoch-line").textContent = `Measured through epoch ${state.data.epoch}.`;
  }
  if (state.data?.credits?.length) {
    $("credits").textContent = `History before the reader began is from Trillium (${state.data.credits[0].name}, ${state.data.credits[0].licence}).`;
  }
  const down = [];
  if (!state.perps) down.push("perps relayer");
  if (!state.contracts) down.push("quote service");
  if (!state.vaults) down.push("vaults service");
  $("down").hidden = down.length === 0;
  $("down").textContent = down.length ? `Not answering: ${down.join(", ")}.` : "";
  draw();
}

function drawChecklist() {
  const list = $("checklist");
  list.hidden = state.checklistHidden;
  $("checklist-toggle").textContent = state.checklistHidden ? "Show checklist" : "Hide checklist";
  list.replaceChildren(...CHECKLIST_STEPS.map((step) => {
    const done = Boolean(state.checkedSteps[step.id]);
    return el(
      "li",
      { class: done ? "check-item is-done" : "check-item" },
      el("button", {
        type: "button",
        class: "check-btn",
        "aria-pressed": String(done),
        text: `${done ? "[x] " : "[ ] "}${step.label}`,
        onclick: () => {
          state.checkedSteps[step.id] = !done;
          drawChecklist();
        },
      }),
    );
  }));
}

function drawPlanResult() {
  const apyRow = (state.data?.markets ?? []).find((m) => (m.card?.id ?? m.id) === "SOL-APY-PERP");
  const plan = sizeGoalPlan(state.goalId, state.planInputs, {
    apy: apyRow ? Number(apyRow.index) : 5.04,
  });
  $("plan-headline").textContent = plan.headline;
  $("plan-max-loss").textContent = plan.maxLoss;
  $("plan-sentences").replaceChildren(...plan.sentences.map((s) => el("li", { class: "small", text: s })));
  $("plan-assumption").textContent = plan.assumption;
  $("plan-cta").href = plan.href;
  $("plan-cta").textContent = plan.ctaLabel;
  const goal = PLAN_GOALS.find((g) => g.id === state.goalId);
  const alt = $("plan-alt");
  if (goal?.alternative) {
    alt.hidden = false;
    alt.href = goal.alternative.href;
    alt.textContent = goal.alternative.label;
  } else {
    alt.hidden = true;
  }
  $("plan-rows").replaceChildren(...plan.scenarios.map((row) => el(
    "tr", {},
    el("td", { text: row.caseLabel }),
    el("td", { class: "mono", text: row.unhedged }),
    el("td", { class: "mono", text: row.hedge }),
    el("td", { class: "mono", text: row.total }),
  )));
}

function drawPlannerControls() {
  $("plan-tabs").replaceChildren(...PLAN_GOALS.map((g) => el("button", {
    type: "button",
    class: g.id === state.goalId ? "plan-tab is-active" : "plan-tab",
    "aria-pressed": String(g.id === state.goalId),
    text: g.label,
    onclick: () => {
      state.goalId = g.id;
      state.checkedSteps.goal = true;
      drawChecklist();
      drawPlannerControls();
      drawPlanResult();
    },
  })));
  const goal = PLAN_GOALS.find((g) => g.id === state.goalId) || PLAN_GOALS[0];
  const fields = [];
  if (goal.primaryInput) {
    const f = goal.primaryInput;
    fields.push(el(
      "label", { class: "plan-field" },
      el("span", { class: "lbl", text: `${f.label} (${f.unit})` }),
      el("input", {
        class: "plan-input mono",
        type: "number",
        value: String(state.planInputs[f.key] ?? f.defaultValue),
        oninput: (e) => {
          state.planInputs[f.key] = Number(e.target.value);
          drawPlanResult();
        },
      }),
    ));
  }
  if (goal.secondaryInput) {
    const f = goal.secondaryInput;
    fields.push(el(
      "label", { class: "plan-field" },
      el("span", { class: "lbl", text: `${f.label} (${f.unit})` }),
      el("input", {
        class: "plan-input mono",
        type: "number",
        value: String(state.planInputs[f.key] ?? f.defaultValue),
        oninput: (e) => {
          state.planInputs[f.key] = Number(e.target.value);
          drawPlanResult();
        },
      }),
    ));
  }
  if (goal.protocolSelect) {
    const select = el(
      "select",
      {
        class: "plan-input mono",
        onchange: (e) => {
          state.planInputs.protocol = e.target.value;
          drawPlanResult();
        },
      },
      ...goal.protocolSelect.map((opt) => el("option", {
        value: opt.id,
        text: opt.label,
        selected: opt.id === state.planInputs.protocol,
      })),
    );
    fields.push(el("label", { class: "plan-field" }, el("span", { class: "lbl", text: "Protocol index" }), select));
  }
  $("plan-controls").replaceChildren(...fields);
}

async function start() {
  const shell = mountShell({ rootPrefix: "../", activeNav: "start", showSummaryTiles: false });
  const markOnboarded = () => {
    try { localStorage.setItem("zkpi_onboarded", "true"); } catch { /* ignore */ }
  };
  $("explore-markets").addEventListener("click", markOnboarded);
  $("view-all-markets").addEventListener("click", markOnboarded);
  $("try-hedge").addEventListener("click", () => {
    state.hedgeView = VIEW_OWNER;
    drawHedgePreview();
    $("hedge-preview").showModal();
  });
  $("hedge-view-you").addEventListener("click", () => {
    state.hedgeView = VIEW_OWNER;
    drawHedgePreview();
  });
  $("hedge-view-others").addEventListener("click", () => {
    state.hedgeView = VIEW_OBSERVER;
    drawHedgePreview();
  });
  $("hedge-close").addEventListener("click", () => $("hedge-preview").close());
  $("hedge-go").addEventListener("click", markOnboarded);
  window.addEventListener("zkpi:wallet", (ev) => {
    const active = ev.detail;
    if (active?.address) {
      $("address").textContent = short(active.address);
      $("address").title = `${active.address}. Your address is public.`;
      $("address-copy").disabled = false;
    }
  });
  try {
    state.checklistHidden = localStorage.getItem("zkpi-checklist-hidden") === "1";
  } catch { /* ignore */ }
  $("checklist-toggle").addEventListener("click", () => {
    state.checklistHidden = !state.checklistHidden;
    try { localStorage.setItem("zkpi-checklist-hidden", state.checklistHidden ? "1" : "0"); } catch { /* ignore */ }
    drawChecklist();
  });
  drawChecklist();
  drawPlannerControls();
  drawPlanResult();
  $("address-copy").addEventListener("click", async () => {
    if (!state.wallet) return;
    try {
      await navigator.clipboard.writeText(state.wallet.address);
      toast(`Copied ${short(state.wallet.address)}.`);
    } catch {
      toast(state.wallet.address);
    }
  });
  $("faucet").addEventListener("click", claimFaucet);
  try {
    state.wallet = await openWallet(keys, crypto.subtle);
    if (shell) shell.setBrowserAddress(state.wallet.address);
    $("address").textContent = short(state.wallet.address);
    $("address").title = `${state.wallet.address}. Your address is public.`;
    $("address-copy").disabled = false;
  } catch {
    $("address").textContent = "this browser keeps no key";
    $("key-note").textContent = "Try a current browser outside a private window.";
  }
  await readAll();
  await readBalance();
}

start();
