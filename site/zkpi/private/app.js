import {
  CIRCUITS,
  PRIVACY_BOUNDARY,
  contractSummaryRows,
  perpSummaryRows,
  ringStatusCards,
  shortKey,
} from "./model.js";

const $ = (id) => document.getElementById(id);

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === "className") node.className = value;
    else if (value !== null && value !== undefined) node.setAttribute(key, String(value));
  }
  for (const child of children) {
    if (child === null || child === undefined) continue;
    node.append(typeof child === "string" ? document.createTextNode(child) : child);
  }
  return node;
}

async function fetchJson(url) {
  try {
    const response = await fetch(url, { cache: "no-store" });
    if (!response.ok) return null;
    return await response.json();
  } catch {
    return null;
  }
}

function renderStatus(health, info) {
  const live = Boolean(health && info);
  const badge = $("network");
  badge.textContent = live ? "RING LIVE" : "NOT RUNNING";
  badge.classList.toggle("off", !live);
  $("ring-slot").textContent = live
    ? `Solana devnet · slot ${health.slot ?? "active"}`
    : "Ring service offline · public devnet markets remain live";

  const down = $("down");
  if (!live) {
    down.hidden = false;
    down.textContent = "The Privacy Ring service (/ring/api/) is not running on devnet yet. Its Groth16 circuits, CPI entry points, and browser wallet are built and awaiting Ben's devnet setup.";
  } else {
    down.hidden = true;
  }

  const host = $("status-cards");
  host.replaceChildren(
    ...ringStatusCards(health, info).map((card) =>
      el(
        "div",
        { className: "panel ring-stat" },
        el("p", { className: "label" }, card.label),
        el("p", { className: `mono ring-value${card.ok ? " is-live" : ""}` }, card.value),
        el("p", { className: "small mono ring-detail" }, card.detail),
      )),
  );
}

function renderBoundary() {
  const host = $("boundary-grid");
  const column = (heading, items, tone) =>
    el(
      "div",
      { className: `panel boundary-col ${tone}` },
      el("h3", {}, heading),
      el(
        "dl",
        { className: "boundary-list" },
        ...items.flatMap((item) => [
          el("dt", {}, item.title),
          el("dd", { className: "small" }, item.detail),
        ]),
      ),
    );
  host.replaceChildren(
    column("Hidden from Solana", PRIVACY_BOUNDARY.hidden, "is-hidden"),
    column("Stated in the clear", PRIVACY_BOUNDARY.public, "is-public"),
  );
}

function renderCircuits() {
  const body = $("circuit-rows");
  body.replaceChildren(
    ...CIRCUITS.map((circuit) =>
      el(
        "tr",
        {},
        el("td", { className: "circuit-name" }, circuit.name),
        el("td", { className: "mono small" }, circuit.scope),
        el("td", { className: "mono small" }, circuit.tag),
        el("td", { className: "small" }, circuit.detail),
      )),
  );
}

function renderMarkets(zkpiData, liveContracts) {
  const perpsHost = $("private-perps");
  const perps = perpSummaryRows(zkpiData);
  if (perps.length === 0) {
    perpsHost.replaceChildren(el("p", { className: "small" }, "No perp indices loaded."));
  } else {
    perpsHost.replaceChildren(
      ...perps.map((row) =>
        el(
          "div",
          { className: "market-row" },
          el(
            "div",
            {},
            el("p", { className: "mono market-id" }, row.id),
            el("p", { className: "small" }, `${row.title} · collar ${row.collar}`),
          ),
          el(
            "div",
            { className: "market-right" },
            el("span", { className: "mono" }, row.index ? `${row.index} ${row.unit}` : "Waiting"),
            el("a", { className: "ghost-button", href: row.href }, "Open terminal"),
          ),
        )),
    );
  }

  const contractsHost = $("private-contracts");
  const contracts = contractSummaryRows(zkpiData, liveContracts);
  if (contracts.length === 0) {
    contractsHost.replaceChildren(el("p", { className: "small" }, "No contracts loaded."));
  } else {
    contractsHost.replaceChildren(
      ...contracts.map((row) =>
        el(
          "div",
          { className: "market-row" },
          el(
            "div",
            {},
            el("p", { className: "mono market-id" }, row.id),
            el("p", { className: "small" }, `${row.title} · ${row.window}`),
          ),
          el(
            "div",
            { className: "market-right" },
            el("span", { className: "mono small status-pill" }, row.state.toUpperCase()),
            el("a", { className: "ghost-button", href: row.href }, "View contract"),
          ),
        )),
    );
  }
}

async function initWallet(live) {
  const addrEl = $("shielded-address");
  const feedback = $("ring-feedback");
  const buttons = ["ring-faucet", "ring-open", "ring-deposit", "ring-withdraw", "ring-audit"].map($);

  if (!live) {
    addrEl.textContent = "Awaiting live ring service";
    feedback.textContent = "Once the devnet Privacy Ring service is running, your browser derives its local shielded seed and enables one-click shielded actions here.";
    for (const button of buttons) button.disabled = true;
    return;
  }

  try {
    const mod = await import("/ring/wallet/ring-wallet.js");
    const wallet = await mod.openRingWallet("/ring");
    addrEl.textContent = shortKey(wallet.address());
    addrEl.title = wallet.address();
    $("shielded-balance").textContent = `${wallet.freeBalance()} test USDC`;
    $("shielded-slots").textContent = `${wallet.openCount()} / 16`;
    for (const button of buttons) button.disabled = false;

    $("ring-faucet").addEventListener("click", async () => {
      feedback.textContent = "Requesting shielded test USDC from ring faucet…";
      try {
        await wallet.faucet();
        $("shielded-balance").textContent = `${wallet.freeBalance()} test USDC`;
        feedback.textContent = "Shielded test USDC credited.";
      } catch (err) {
        feedback.textContent = err?.message || "Faucet request failed.";
      }
    });

    $("ring-open").addEventListener("click", async () => {
      feedback.textContent = "Proving and opening shielded account note…";
      try {
        await wallet.openAccount();
        feedback.textContent = "Shielded account note is open.";
      } catch (err) {
        feedback.textContent = err?.message || "Could not open account.";
      }
    });

    $("ring-deposit").addEventListener("click", async () => {
      feedback.textContent = "Depositing shielded note into account…";
      try {
        await wallet.deposit();
        $("shielded-balance").textContent = `${wallet.freeBalance()} test USDC`;
        feedback.textContent = "Shielded account balance updated.";
      } catch (err) {
        feedback.textContent = err?.message || "Deposit failed.";
      }
    });

    $("ring-withdraw").addEventListener("click", async () => {
      feedback.textContent = "Withdrawing shielded balance…";
      try {
        await wallet.withdraw();
        $("shielded-balance").textContent = `${wallet.freeBalance()} test USDC`;
        feedback.textContent = "Withdrawal completed.";
      } catch (err) {
        feedback.textContent = err?.message || "Withdrawal failed.";
      }
    });

    $("ring-audit").addEventListener("click", async () => {
      feedback.textContent = "Generating auditor proof of account note…";
      try {
        const proof = await wallet.exportAudit();
        const blob = new Blob([JSON.stringify(proof, null, 2)], { type: "application/json" });
        const url = URL.createObjectURL(blob);
        const link = document.createElement("a");
        link.href = url;
        link.download = "zkpi-ring-audit-proof.json";
        link.click();
        URL.revokeObjectURL(url);
        feedback.textContent = "Auditor proof downloaded for whether-ring-audit.";
      } catch (err) {
        feedback.textContent = err?.message || "Audit proof generation failed.";
      }
    });
  } catch {
    addrEl.textContent = "WASM wallet bundle unavailable";
    feedback.textContent = "Ring API is reachable, but /ring/wallet/ring-wallet.js is not built or served yet.";
  }
}

async function boot() {
  renderBoundary();
  renderCircuits();
  const [health, info, zkpiData, liveContracts] = await Promise.all([
    fetchJson("/ring/api/health"),
    fetchJson("/ring/api/ring/info"),
    fetchJson("/data/zkpi.json"),
    fetchJson("/api/contracts"),
  ]);
  renderStatus(health, info);
  renderMarkets(zkpiData, liveContracts);
  if (zkpiData?.credits?.length) {
    $("credits").textContent = zkpiData.credits.map((c) => `${c.name} (${c.licence})`).join(" · ");
  }
  await initWallet(Boolean(health && info));
}

if (typeof document !== "undefined") {
  boot();
}
