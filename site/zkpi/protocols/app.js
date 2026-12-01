// Top-30 Solana protocol revenue board: reads data/protocols.json and renders exact L1
// protocol inflow measures, sparklines, proposed weekly contract levels, and verification details.

import { filterProtocols, formatAmount, historyLine, statusBadge, summaryItems } from "./model.js";

const $ = (id) => document.getElementById(id);
const SVG = "http://www.w3.org/2000/svg";

const state = {
  data: null,
  status: "all",
  unit: "all",
  query: "",
};

const STATUS_OPTIONS = [
  ["all", "All"],
  ["ready", "Ready"],
  ["collecting", "Collecting"],
];

const UNIT_OPTIONS = [
  ["all", "All units"],
  ["SOL", "SOL"],
  ["USDC", "USDC"],
  ["Tokens", "Tokens"],
];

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

function spark(entry) {
  const [width, height] = [300, 54];
  const line = historyLine(entry.history ?? [], width, height);
  if (!line.path) return null;
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", "spark");
  svg.setAttribute("viewBox", `0 0 ${width} ${height}`);
  svg.setAttribute("preserveAspectRatio", "none");
  svg.setAttribute("role", "img");
  svg.setAttribute("aria-label", `${entry.protocol} 7-epoch average over epochs ${line.from} to ${line.to}.`);
  const path = document.createElementNS(SVG, "path");
  path.setAttribute("d", line.path);
  svg.append(path);
  return el(
    "div", {},
    svg,
    el("div", { class: "spark-range mono" },
      el("span", { text: `Epoch ${line.from} · low ${formatAmount(line.low, entry.unit)}` }),
      el("span", { text: `Epoch ${line.to} · high ${formatAmount(line.high, entry.unit)}` }),
    ),
  );
}

function fact(label, value) {
  return [el("dt", { text: label }), el("dd", { class: "mono", text: value })];
}

function drawCard(entry) {
  const badge = statusBadge(entry);
  const facts = [];
  if (entry.ema_7e !== null) facts.push(...fact("7-epoch average", formatAmount(entry.ema_7e, entry.unit)));
  if (entry.window_7e !== null) facts.push(...fact("Last 7 epochs sum", formatAmount(entry.window_7e, entry.unit)));
  if (entry.median_7e !== null) facts.push(...fact("Weekly over/under level", formatAmount(entry.median_7e, entry.unit)));
  if (entry.range_7e !== null) {
    facts.push(...fact("3-bucket range", `${formatAmount(entry.range_7e[0], entry.unit)} to ${formatAmount(entry.range_7e[1], entry.unit)}`));
  }
  facts.push(...fact("Contract form", "Fully backed 7E binary / range"));

  const verify = entry.verification;
  const verifyRows = [
    ...fact("Direction", verify.direction === "in" ? "Inflow to counted account" : "Outflow from counted account"),
    ...fact("Accounts", verify.accounts.join(", ")),
  ];
  if (verify.signed_by?.length) verifyRows.push(...fact("Signed by", `${verify.signed_by.length} named wallet${verify.signed_by.length === 1 ? "" : "s"}`));
  if (verify.invokes) verifyRows.push(...fact("Program", verify.invokes));
  if (entry.latest_inputs?.length) verifyRows.push(...fact("Epoch hash", `${entry.latest_inputs[0].slice(0, 16)}…`));

  return el(
    "article", { class: `panel proto-card${entry.status === "waiting" ? " is-waiting" : ""}` },
    el("div", { class: "proto-head" },
      el("div", { class: "proto-title-wrap" },
        el("span", { class: "proto-rank mono", text: `#${entry.rank}` }),
        el("h3", { class: "proto-name", text: entry.protocol }),
        el("span", { class: "ticker mono", text: entry.ticker }),
      ),
      el("span", { class: `proto-status mono ${badge.cls}`.trim(), text: badge.text }),
    ),
    el("p", { class: "proto-measure", text: `${entry.title} · ${entry.category}` }),
    el("div", { class: "proto-figure" },
      el("span", { class: "proto-val mono", text: formatAmount(entry.latest_value, entry.unit) }),
      el("span", { class: "proto-epoch mono", text: entry.latest_epoch !== null ? `Epoch ${entry.latest_epoch}` : "No epoch yet" }),
    ),
    spark(entry),
    el("dl", { class: "facts" }, ...facts),
    el("details", { class: "proto-verify" },
      el("summary", { text: "On-chain verification" }),
      el("p", { text: entry.why }),
      el("dl", {}, ...verifyRows),
      el("pre", { class: "proto-cmd mono", text: verify.command }),
    ),
  );
}

function drawTabs(id, options, current, onPick) {
  $(id).replaceChildren(...options.map(([value, label]) => el("button", {
    class: `proto-tab${current === value ? " on" : ""}`,
    type: "button",
    "aria-pressed": String(current === value),
    text: label,
    onclick: () => onPick(value),
  })));
}

function draw() {
  drawTabs("status-tabs", STATUS_OPTIONS, state.status, (value) => { state.status = value; draw(); });
  drawTabs("unit-tabs", UNIT_OPTIONS, state.unit, (value) => { state.unit = value; draw(); });

  const entries = state.data?.protocols ?? [];
  const shownEntries = filterProtocols(entries, state);
  $("filter-count").textContent = `${shownEntries.length} of ${entries.length} measures`;
  $("protocol-list").replaceChildren(...shownEntries.map(drawCard));
  $("protocol-none").hidden = shownEntries.length > 0;
}

async function start() {
  $("search").addEventListener("input", (event) => {
    state.query = event.target.value;
    draw();
  });
  try {
    const response = await fetch(new URL("../data/protocols.json", document.baseURI), { cache: "no-store" });
    if (!response.ok) throw new Error(String(response.status));
    state.data = await response.json();
    $("network").textContent = "DEVNET TEST";
    $("network").className = "venue mono on";
    if (state.data.latest_epoch !== null) {
      $("epoch-line").textContent = `Exact L1 transaction counts through epoch ${state.data.latest_epoch}.`;
    }
    $("summary-strip").replaceChildren(...summaryItems(state.data).map((item) => el(
      "div", { class: "panel summary-stat" },
      el("span", { class: "lbl", text: item.label }),
      el("span", { class: "summary-number mono", text: item.value }),
    )));
    $("unmeasured-rows").replaceChildren(...(state.data.unmeasured ?? []).map((row) => el(
      "tr", {},
      el("td", { class: "mono", text: `#${row.rank}` }),
      el("td", { text: row.protocol }),
      el("td", { text: row.why }),
    )));
  } catch {
    $("down").hidden = false;
    $("down").textContent = "The protocol revenue file could not be read. Nothing is shown in its place.";
  }
  draw();
}

start();
