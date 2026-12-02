import {
  CIRCUITS,
  PRIVACY_BOUNDARY,
  contractSummaryRows,
  perpSummaryRows,
  ringStatusCards,
  shortKey,
} from "./model.js";
import {
  VIEW_OWNER,
  buildDisclosureReport,
  chainRecordRows,
  createValueNode,
  mountShell,
} from "../shell.js";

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

function selectedMarketId() {
  try {
    return new URLSearchParams(location.search).get("market");
  } catch {
    return null;
  }
}

function renderMarkets(zkpiData, liveContracts, day1Data) {
  const perpsHost = $("private-perps");
  const perps = perpSummaryRows(zkpiData, day1Data);
  const picked = selectedMarketId();
  if (perps.length === 0) {
    perpsHost.replaceChildren(el("p", { className: "small" }, "No perp indices loaded."));
  } else {
    perpsHost.replaceChildren(
      ...perps.map((row) =>
        el(
          "div",
          { className: picked && row.id === picked ? "market-row is-selected" : "market-row" },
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
  const amountInput = $("shield-amount");
  const secondaryButtons = ["ring-faucet", "ring-open", "ring-audit"].map($);
  let publicUsdc = 0;
  let shieldedUsdc = 0;

  const setFraction = (ratio) => {
    const base = Math.max(publicUsdc, shieldedUsdc);
    amountInput.value = base > 0 ? (base * ratio).toFixed(2) : "100.00";
  };
  $("ring-pct-25").addEventListener("click", () => setFraction(0.25));
  $("ring-pct-50").addEventListener("click", () => setFraction(0.5));
  $("ring-pct-max").addEventListener("click", () => setFraction(1.0));

  const readAmount = () => {
    const raw = (amountInput.value || "").trim();
    if (!/^\d+(?:\.\d{1,6})?$/.test(raw) || Number(raw) <= 0) return null;
    return raw;
  };

  if (!live) {
    addrEl.textContent = "Awaiting live ring service";
    $("public-balance").textContent = "0.00 test USDC";
    feedback.textContent = "Enter an amount above and click Shield balance or Unshield balance once the devnet Privacy Ring service is running.";
    for (const button of secondaryButtons) button.disabled = true;
    $("ring-deposit").addEventListener("click", () => {
      const amt = readAmount();
      feedback.textContent = amt
        ? `Privacy Ring service is offline in this preview; once live on devnet, Shield balance moves ${amt} test USDC into your shielded note.`
        : "Enter a positive test USDC amount to shield.";
    });
    $("ring-withdraw").addEventListener("click", () => {
      const amt = readAmount();
      feedback.textContent = amt
        ? `Privacy Ring service is offline in this preview; once live on devnet, Unshield balance moves ${amt} test USDC to your public wallet.`
        : "Enter a positive test USDC amount to unshield.";
    });
    return;
  }

  try {
    const mod = await import("/ring/wallet/ring-wallet.js");
    const wallet = mod.RingWallet
      ? await mod.RingWallet.open({ base: "/ring" })
      : await mod.openRingWallet("/ring");
    if (typeof wallet.refresh === "function") {
      try { await wallet.refresh(); } catch { /* initial tree sync */ }
    }
    let arrivingTimer = null;
    const stopArrivingPoll = () => {
      if (arrivingTimer) {
        clearInterval(arrivingTimer);
        arrivingTimer = null;
      }
    };
    const syncBalances = () => {
      const f = typeof wallet.funds === "function" ? wallet.funds() : { balance: wallet.freeBalance?.() ?? "0.00", waiting: "0.00", arriving: "0.00" };
      const freeNum = Number(f.balance) || 0;
      const waitNum = Number(f.waiting) || 0;
      const arrivingNum = Number(f.arriving) || 0;
      const openList = typeof wallet.positions === "function"
        ? wallet.positions().filter((p) => p.state === "open" || p.can?.claim)
        : [];
      const openSlots = openList.length;
      let locked = 0;
      let pnlSum = 0;
      for (const pos of openList) {
        locked += Number(pos.margin) || 0;
        const mkt = ringState.livePerpRows.find((r) => r.market === pos.market && r.tenor === pos.tenor);
        if (mkt && Number.isFinite(mkt.mark) && Number.isFinite(mkt.point_value)) {
          const lotsNum = (pos.side === "sell" ? -1 : 1) * (Number(pos.lots) || 0);
          const markNum = mkt.mark / 1_000_000;
          const entryNum = Number(pos.entry) || markNum;
          pnlSum += lotsNum * (markNum - entryNum) * (mkt.point_value / 1_000_000);
        }
      }
      shieldedUsdc = freeNum + waitNum;
      ringState.address = wallet.address();
      ringState.shieldedUsdc = shieldedUsdc.toFixed(2);
      ringState.lockedMargin = locked.toFixed(2);
      ringState.unrealisedPnl = `${pnlSum >= 0 ? "+" : ""}${pnlSum.toFixed(2)}`;
      ringState.slotsText = `${openSlots} / 16`;
      addrEl.textContent = shortKey(wallet.address());
      addrEl.title = wallet.address();
      renderSealedMetrics();
      if (shellApi) shellApi.refresh();
      if (arrivingNum > 0 && !arrivingTimer) {
        feedback.textContent = `${arrivingNum.toFixed(2)} shielded test USDC arriving in the devnet pool tree…`;
        arrivingTimer = setInterval(async () => {
          try {
            await wallet.refresh();
            const next = wallet.funds();
            if (!(Number(next.arriving) > 0)) {
              stopArrivingPoll();
              syncBalances();
              if (Number(next.waiting) > 0) {
                feedback.textContent = `${Number(next.waiting).toFixed(2)} shielded test USDC confirmed in pool tree. Click Open shielded account or Shield balance.`;
              }
            }
          } catch { /* retry next tick */ }
        }, 4000);
      } else if (arrivingNum === 0) {
        stopArrivingPoll();
      }
    };
    syncBalances();
    feedback.textContent = "Privacy Ring live on Solana devnet. Request test USDC, open your shielded account note, or shield/unshield balances below.";
    for (const button of secondaryButtons) button.disabled = false;

    $("ring-faucet").addEventListener("click", async () => {
      feedback.textContent = "Requesting shielded test USDC from ring faucet…";
      try {
        const res = await wallet.faucet();
        await wallet.refresh();
        syncBalances();
        const sig = res?.signature || res?.answer?.signature || null;
        ringState.events.unshift({
          slot: res?.slot || "-",
          instruction: "Shield",
          signer: shortKey(wallet.address()),
          amount: "500.00 test USDC",
          proof: "Verified (BN254)",
          signature: sig,
        });
        renderChainRecord();
        feedback.textContent = "500.00 shielded test USDC requested from ring faucet. Click Open shielded account or Shield balance once confirmed in the pool tree.";
      } catch (err) {
        feedback.textContent = err?.message || "Faucet request failed.";
      }
    });

    $("ring-open").addEventListener("click", async () => {
      feedback.textContent = "Proving and opening shielded account note…";
      try {
        await wallet.refresh();
        const res = await wallet.deposit();
        await wallet.refresh();
        syncBalances();
        ringState.events.unshift({
          slot: res?.slot || "-",
          instruction: "OpenAccount",
          relay: "ring-venue",
          proof: "Verified (BN254)",
          signature: res?.signature || res?.answer?.signature || null,
        });
        renderChainRecord();
        feedback.textContent = "Shielded account note opened and funded via Groth16 proof.";
      } catch (err) {
        feedback.textContent = err?.message || "Could not open account (request faucet test USDC first).";
      }
    });

    $("ring-deposit").addEventListener("click", async () => {
      const amt = readAmount();
      if (!amt) {
        feedback.textContent = "Enter a positive test USDC amount to shield.";
        return;
      }
      feedback.textContent = `Generating Groth16 proof to shield ${amt} test USDC…`;
      try {
        await wallet.refresh();
        const f = typeof wallet.funds === "function" ? wallet.funds() : { waiting: "0" };
        if (!(Number(f.waiting) > 0)) {
          await wallet.faucet();
          await wallet.refresh();
        }
        const res = await wallet.deposit();
        await wallet.refresh();
        syncBalances();
        ringState.events.unshift({
          slot: res?.slot || "-",
          instruction: "Shield",
          signer: shortKey(wallet.address()),
          amount: `${amt} test USDC`,
          proof: "Verified (BN254)",
          signature: res?.signature || res?.answer?.signature || null,
        });
        renderChainRecord();
        feedback.textContent = "Shielded waiting test USDC note into your account via Groth16 proof.";
      } catch (err) {
        feedback.textContent = err?.message || "Shield request failed.";
      }
    });

    $("ring-withdraw").addEventListener("click", async () => {
      const amt = readAmount();
      if (!amt) {
        feedback.textContent = "Enter a positive test USDC amount to unshield.";
        return;
      }
      feedback.textContent = `Generating Groth16 proof to unshield ${amt} test USDC…`;
      try {
        const dest = shellApi?.getActiveWallet?.()?.address || wallet.address();
        const res = await wallet.withdraw(amt, dest);
        await wallet.refresh();
        syncBalances();
        ringState.events.unshift({
          slot: res?.slot || "-",
          instruction: "Unshield",
          signer: shortKey(dest),
          amount: `${amt} test USDC`,
          proof: "Verified (BN254)",
          signature: res?.signature || res?.answer?.signature || null,
        });
        renderChainRecord();
        feedback.textContent = `Unshielded ${amt} test USDC to your public wallet.`;
      } catch (err) {
        feedback.textContent = err?.message || "Unshield request failed.";
      }
    });

    $("ring-audit").addEventListener("click", async () => {
      feedback.textContent = "Generating auditor proof of account note…";
      try {
        const bytes = crypto.getRandomValues(new Uint8Array(32));
        const challenge = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
        const proof = await wallet.showAccount(challenge);
        const blob = new Blob([JSON.stringify({ challenge, statement: proof }, null, 2)], { type: "application/json" });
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
  } catch (err) {
    addrEl.textContent = "WASM wallet initialization error";
    feedback.textContent = err?.message || "Ring API is reachable, but the browser WASM wallet could not initialize.";
  }
}

let shellApi = null;
const ringState = {
  address: null,
  publicUsdc: "0.00",
  shieldedUsdc: "0.00",
  lockedMargin: "0.00",
  unrealisedPnl: "+0.00",
  slotsText: "0 / 16",
  livePerpRows: [],
  events: [],
};

function renderSealedMetrics() {
  const view = shellApi ? shellApi.getView() : VIEW_OWNER;
  $("public-balance").textContent = `${ringState.publicUsdc} test USDC`;
  $("shielded-balance").replaceChildren(
    createValueNode({ value: `${ringState.shieldedUsdc} test USDC`, privacy: "sealed", width: "md", view }),
  );
  $("shielded-slots").replaceChildren(
    createValueNode({ value: ringState.slotsText, privacy: "sealed", width: "sm", view }),
  );
}

function renderChainRecord() {
  const body = $("chain-record-rows");
  const rows = chainRecordRows(ringState.events);
  if (rows.length === 0) {
    body.replaceChildren(
      el(
        "tr",
        {},
        el("td", { colspan: "5", className: "small" }, "No devnet ring transactions recorded for this browser session yet. Shielding and unshielding entries appear with public amounts; trades appear with fixed-width sealed bars."),
      ),
    );
    return;
  }
  body.replaceChildren(
    ...rows.map((row) =>
      el(
        "tr",
        {},
        el("td", { className: "mono small" }, String(row.slot)),
        el("td", { className: "small" }, row.instruction),
        el("td", { className: "mono small" }, shortKey(row.signer)),
        el(
          "td",
          {},
          row.amountPublic
            ? el("span", { className: "mono small" }, row.amount)
            : el("span", { className: "seal-bar is-md", role: "img", "aria-label": "Sealed figure" }),
        ),
        el(
          "td",
          { className: "small" },
          row.explorerUrl
            ? el("a", { href: row.explorerUrl, target: "_blank", rel: "noopener" }, row.proof)
            : row.proof,
        ),
      )),
  );
}

function wireDisclosureControls() {
  const fb = $("disclosure-feedback");
  const makeJson = () => JSON.stringify(
    buildDisclosureReport({
      address: ringState.address,
      publicUsdc: ringState.publicUsdc,
      shieldedUsdc: ringState.shieldedUsdc,
      activity: ringState.events,
    }),
    null,
    2,
  );
  $("disclosure-copy").addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(makeJson());
      fb.textContent = "Local disclosure report copied to clipboard. Nothing was sent to any server.";
    } catch {
      fb.textContent = "Clipboard unavailable; use Download JSON instead.";
    }
  });
  $("disclosure-download").addEventListener("click", () => {
    const blob = new Blob([makeJson()], { type: "application/json" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = "zkpi-local-disclosure-report.json";
    link.click();
    URL.revokeObjectURL(url);
    fb.textContent = "Downloaded local disclosure report JSON.";
  });
}

async function boot() {
  shellApi = mountShell({
    rootPrefix: "../",
    activeNav: "private",
    showSummaryTiles: true,
    getSummary: () => ({
      freeShielded: `${ringState.shieldedUsdc} test USDC`,
      lockedMargin: `${ringState.lockedMargin} test USDC`,
      unrealisedPnl: `${ringState.unrealisedPnl} test USDC`,
      publicOi: "9 collared markets",
    }),
    onStateChange: () => renderSealedMetrics(),
  });
  renderBoundary();
  renderCircuits();
  renderSealedMetrics();
  renderChainRecord();
  wireDisclosureControls();
  const [health, info, zkpiData, liveContracts, day1Data, livePerps] = await Promise.all([
    fetchJson("/ring/api/health"),
    fetchJson("/ring/api/ring/info"),
    fetchJson("/data/zkpi.json"),
    fetchJson("/api/contracts"),
    fetchJson("/data/day1_markets.json"),
    fetchJson("/perps/api/markets"),
  ]);
  ringState.livePerpRows = Array.isArray(livePerps?.rows) ? livePerps.rows : [];
  renderStatus(health, info);
  renderMarkets(zkpiData, liveContracts, day1Data);
  if (zkpiData?.credits?.length) {
    $("credits").textContent = zkpiData.credits.map((c) => `${c.name} (${c.licence})`).join(" · ");
  }
  await initWallet(Boolean(health && info));
  renderSealedMetrics();
}

if (typeof document !== "undefined") {
  boot();
}
