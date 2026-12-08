// Global Whether zKPI shell: Three-State Privacy Rendering (Public / Sealed / Revealed),
// persistent "Others see" / "You see" view toggle, Simple / Pro mode switch, Wallet Connect
// alongside the instant browser key, live Alerts panel, 4 Summary Tiles, Chain Record
// formatter, and local Disclosure Report builder.
// Pure functions are exported for direct Node testing; mountShell() runs only in the browser.

import {
  WALLET_MODE_BROWSER,
  WALLET_MODE_EXTERNAL,
  connectExternalProvider,
  detectExternalWallets,
  disconnectExternalProvider,
  formatWalletLabel,
  registerStandardWalletListener,
  shortAddress,
} from "./wallet-connect.js";

export const VIEW_OWNER = "owner";
export const VIEW_OBSERVER = "observer";
export const MODE_SIMPLE = "simple";
export const MODE_PRO = "pro";

const MODE_KEY = "zkpi-mode";
const VIEW_KEY = "zkpi-view";

export function fieldRenderState(privacyKind, view) {
  if (privacyKind === "public") return "public";
  return view === VIEW_OBSERVER ? "sealed" : "revealed";
}

export function sealWidthClass(width = "md") {
  if (width === "sm" || width === "lg") return `is-${width}`;
  return "is-md";
}

export function deriveAlerts({
  positions = [],
  contracts = [],
  freeShieldedUsdc = 0,
  lowBalanceFloor = 50,
  nowSeconds = Math.floor(Date.now() / 1000),
  view = VIEW_OWNER,
} = {}) {
  if (view === VIEW_OBSERVER) {
    return { visible: false, count: 0, items: [] };
  }
  const items = [];
  for (const pos of positions) {
    const idx = Number(pos.index ?? pos.mark ?? 0);
    const liq = Number(pos.liquidation ?? 0);
    if (idx > 0 && liq > 0) {
      const dist = Math.abs(idx - liq) / idx;
      if (dist < 0.1) {
        items.push({
          kind: "near_liquidation",
          severity: "warning",
          title: `Near liquidation: ${pos.market}`,
          detail: `Index is within ${(dist * 100).toFixed(1)}% of liquidation level ${pos.liquidation}.`,
          href: "perps/",
        });
      }
    }
  }
  for (const c of contracts) {
    const settlesAt = Number(c.settles_on ?? 0);
    if (settlesAt > nowSeconds) {
      const hours = (settlesAt - nowSeconds) / 3600;
      if (hours <= 48) {
        items.push({
          kind: "settling_soon",
          severity: "warning",
          title: `Settling soon: ${c.card || c.id}`,
          detail: `Settles in ${Math.max(1, Math.round(hours))} hours.`,
          href: "#friday",
        });
      }
    }
  }
  if ((positions.length > 0 || contracts.length > 0) && Number(freeShieldedUsdc) < lowBalanceFloor) {
    items.push({
      kind: "low_free_balance",
      severity: "warning",
      title: "Low free shielded balance",
      detail: `Free shielded balance (${Number(freeShieldedUsdc).toFixed(2)} test USDC) is below ${lowBalanceFloor} test USDC while positions are open.`,
      href: "private/",
    });
  }
  return { visible: true, count: items.length, items };
}

export function chainRecordRows(events = []) {
  return events.map((ev) => {
    const crossesBoundary = ev.instruction === "Shield" || ev.instruction === "Unshield";
    return {
      slot: ev.slot ?? "-",
      instruction: ev.instruction ?? "Unknown",
      signer: crossesBoundary ? (ev.signer ?? "wallet") : (ev.relay ?? "ring-relay"),
      amountPublic: crossesBoundary,
      amount: crossesBoundary ? (ev.amount ?? "0.00 test USDC") : null,
      commitment: ev.commitment ?? "-",
      proof: ev.proof ?? "Verified (BN254)",
      explorerUrl: ev.signature
        ? `https://explorer.solana.com/tx/${encodeURIComponent(ev.signature)}?cluster=devnet`
        : null,
    };
  });
}

export function buildDisclosureReport({
  address = null,
  publicUsdc = "0.00",
  shieldedUsdc = "0.00",
  positions = [],
  contracts = [],
  vaults = [],
  activity = [],
  nowIso = new Date().toISOString(),
} = {}) {
  return {
    schema: "whether.zkpi.disclosure.v1",
    generated_at: nowIso,
    generated_locally: true,
    sent_to_server: false,
    network: "Solana devnet (test tokens)",
    address,
    balances: {
      public_test_usdc: String(publicUsdc),
      shielded_test_usdc: String(shieldedUsdc),
    },
    positions,
    contracts,
    vaults,
    activity,
  };
}

export function getStoredView() {
  try {
    return sessionStorage.getItem(VIEW_KEY) === VIEW_OBSERVER ? VIEW_OBSERVER : VIEW_OWNER;
  } catch {
    return VIEW_OWNER;
  }
}

export function getStoredMode() {
  try {
    return localStorage.getItem(MODE_KEY) === MODE_PRO ? MODE_PRO : MODE_SIMPLE;
  } catch {
    return MODE_SIMPLE;
  }
}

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

export function createValueNode({ value, privacy = "sealed", width = "md", view = VIEW_OWNER }) {
  const state = fieldRenderState(privacy, view);
  if (state === "public") {
    return el("span", { class: "mono", text: String(value ?? "-") });
  }
  if (state === "sealed") {
    return el("span", {
      class: `seal-bar ${sealWidthClass(width)}`,
      role: "img",
      "aria-label": "Sealed figure",
      title: "Sealed figure (observer view)",
    });
  }
  return el(
    "span",
    { class: "revealed mono" },
    el("span", { text: String(value ?? "-") }),
    el("span", { class: "only-you", text: "only you" }),
  );
}

export function computeAccountSummary({
  ringFunds = null,
  ringPositions = [],
  ringContracts = [],
  marks = [],
  accountPositions = [],
  liveOptions = [],
  liveContracts = [],
  publicMarketCount = 10,
} = {}) {
  const freeNum = (Number(ringFunds?.balance) || 0) + (Number(ringFunds?.waiting) || 0);
  const perpRows = Array.isArray(marks) ? marks : [];
  const optionByAddr = new Map((Array.isArray(liveOptions) ? liveOptions : []).map((o) => [o.contract, o]));
  const contractByAddr = new Map((Array.isArray(liveContracts) ? liveContracts : []).map((c) => [c.contract, c]));

  let locked = 0;
  let pnl = 0;
  let openSlots = 0;

  for (const pos of Array.isArray(ringPositions) ? ringPositions : []) {
    const canClaim = Array.isArray(pos.can) ? pos.can.includes("claim") : Boolean(pos.can?.claim);
    if (pos.state !== "open" && !canClaim) continue;
    openSlots += 1;
    const marginNum = Number(pos.margin) || 0;
    if (pos.state === "open") {
      locked += marginNum;
      const mkt = perpRows.find((r) => r.market === pos.market && r.tenor === pos.tenor)
        ?? perpRows.find((r) => r.market === pos.market);
      if (mkt && Number.isFinite(mkt.mark) && Number.isFinite(mkt.point_value)) {
        const sign = pos.side === "sell" || pos.side === "short" ? -1 : 1;
        const markNum = mkt.mark / 1_000_000;
        const entryNum = Number(pos.entry);
        const effEntry = Number.isFinite(entryNum) ? entryNum : markNum;
        pnl += sign * (Number(pos.lots) || 0) * (markNum - effEntry) * (mkt.point_value / 1_000_000);
      }
    } else if (canClaim) {
      const leftNum = pos.left !== null && pos.left !== undefined ? (Number(pos.left) || 0) : marginNum;
      locked += leftNum;
      pnl += leftNum - marginNum;
    }
  }

  for (const held of Array.isArray(ringContracts) ? ringContracts : []) {
    if (held.state === "claimed") continue;
    const costNum = Number(held.cost) || 0;
    const unitsNum = Number(held.units) || 0;
    locked += costNum;
    const live = optionByAddr.get(held.contract) ?? contractByAddr.get(held.contract);
    if (!live) continue;
    if (live.state === "settled") {
      if (held.kind === "slope" && live.high_share !== null && live.high_share !== undefined) {
        const share = Number(held.side) === 1 ? Number(live.high_share) : (1 - Number(live.high_share));
        pnl += share * unitsNum - costNum;
      } else if (live.outcome_side !== null && live.outcome_side !== undefined) {
        const payout = Number(live.outcome_side) === Number(held.side) ? unitsNum : 0;
        pnl += payout - costNum;
      }
    } else if (live.state === "open" && Array.isArray(live.sides)) {
      const sideRow = live.sides.find((s) => Number(s.side) === Number(held.side));
      if (sideRow && sideRow.ask !== null && sideRow.ask !== undefined) {
        const currentAsk = Number(sideRow.ask);
        const entryPrice = Number(held.price);
        if (Number.isFinite(currentAsk) && Number.isFinite(entryPrice)) {
          pnl += (currentAsk - entryPrice) * unitsNum;
        }
      }
    }
  }

  for (const pos of Array.isArray(accountPositions) ? accountPositions : []) {
    locked += (Number(pos.margin) || 0) / 1_000_000;
    pnl += (Number(pos.pnl) || 0) / 1_000_000;
  }

  const pnlText = Math.abs(pnl) < 0.005
    ? "0.00"
    : `${pnl > 0 ? "+" : ""}${pnl.toFixed(2)}`;

  return {
    freeShieldedNum: freeNum,
    lockedMarginNum: locked,
    unrealisedPnlNum: pnl,
    openSlots,
    freeShielded: `${freeNum.toFixed(2)} test USDC`,
    lockedMargin: `${locked.toFixed(2)} test USDC`,
    unrealisedPnl: `${pnlText} test USDC`,
    publicOi: `${publicMarketCount} collared markets`,
  };
}

export function mountShell({
  rootPrefix = "",
  activeNav = "",
  showSummaryTiles = false,
  alwaysShowTiles = false,
  getSummary = () => ({
    freeShielded: "0.00 test USDC",
    lockedMargin: "0.00 test USDC",
    unrealisedPnl: "0.00 test USDC",
    publicOi: "10 markets",
  }),
  getAlertState = () => ({ positions: [], contracts: [], freeShieldedUsdc: 0 }),
  onStateChange = null,
} = {}) {
  if (typeof document === "undefined") return null;

  let currentView = getStoredView();
  let currentMode = getStoredMode();
  let alertsOpen = false;
  let walletOpen = false;
  let privacyTipOpen = false;
  let bannerDismissed = false;
  let browserAddress = null;
  let walletState = {
    mode: WALLET_MODE_BROWSER,
    providerId: null,
    providerName: null,
    address: null,
    provider: null,
    statusNote: "",
  };
  registerStandardWalletListener(window);

  const navMore = document.querySelector("header.top .nav-more");
  if (navMore) {
    document.addEventListener("click", (ev) => {
      if (navMore.open && !navMore.contains(ev.target)) navMore.open = false;
    });
    document.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape" && navMore.open) navMore.open = false;
    });
    navMore.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => {
        navMore.open = false;
        try { localStorage.setItem("zkpi_onboarded", "true"); } catch { /* ignore */ }
      });
    });
  }

  const statusHost = document.querySelector("header.top .status");
  const controls = el("div", { class: "shell-controls" });

  const viewGroup = el("div", {
    class: "seg-group",
    role: "group",
    "aria-label": "Privacy view",
    title: "See what an outside observer sees on-chain when you shield a hedge with Helius Privacy Rings",
  });
  const btnYou = el("button", { type: "button", class: "seg-btn mono", text: "You see" });
  const btnOthers = el("button", {
    type: "button",
    class: "seg-btn mono",
    text: "Others see",
    title: "See what an outside observer sees on-chain when you shield a hedge with Helius Privacy Rings",
  });
  const btnPrivacyTip = el("button", {
    type: "button",
    class: "seg-btn mono privacy-tip-btn",
    "aria-expanded": "false",
    "aria-label": "Explain You see and Others see privacy preview",
    title: "See what an outside observer sees on-chain when you shield a hedge with Helius Privacy Rings",
    text: "?",
  });
  viewGroup.append(btnYou, btnOthers, btnPrivacyTip);
  const privacyPopover = el(
    "div",
    { class: "panel privacy-popover", hidden: true, role: "region", "aria-label": "Privacy Ring preview guide" },
    el("span", { class: "lbl", text: "HELIUS PRIVACY RINGS" }),
    el("p", {
      class: "small",
      text: "See what an outside observer sees on-chain when you shield a hedge with Helius Privacy Rings. Market prices stay public; your size, collateral, and identity seal behind BN254 Groth16 proofs.",
    }),
  );
  const privacyTryBtn = el("button", { type: "button", class: "cta privacy-try-btn", text: "Preview Others see" });
  privacyPopover.append(privacyTryBtn);

  const modeGroup = el("div", { class: "seg-group", role: "group", "aria-label": "Interface mode" });
  const btnSimple = el("button", { type: "button", class: "seg-btn mono", text: "Simple" });
  const btnPro = el("button", { type: "button", class: "seg-btn mono", text: "Pro" });
  modeGroup.append(btnSimple, btnPro);

  const alertsBtn = el("button", {
    type: "button",
    class: "seg-btn mono alerts-trigger",
    "aria-expanded": "false",
    text: "Alerts",
  });
  const alertsPopover = el("div", { class: "panel alerts-popover", hidden: true, role: "region", "aria-label": "Account alerts" });

  const walletBtn = el("button", {
    type: "button",
    class: "seg-btn mono wallet-trigger",
    "aria-expanded": "false",
    title: "Your address is public on Solana devnet. Switch between the instant browser key and a Solana wallet extension.",
    text: "Browser key",
  });
  const walletPopover = el("div", { class: "panel wallet-popover", hidden: true, role: "region", "aria-label": "Wallet connection" });

  controls.append(viewGroup, modeGroup, alertsBtn, walletBtn);
  if (statusHost) {
    statusHost.prepend(controls);
    statusHost.append(privacyPopover, alertsPopover, walletPopover);
  }

  let tilesHost = null;
  if (showSummaryTiles) {
    const main = document.querySelector("main");
    if (main) {
      tilesHost = el("section", { class: "summary-tiles", "aria-label": "Account summary" });
      main.prepend(tilesHost);
    }
  }

  function hasNonZeroFigure(text) {
    const num = Number.parseFloat(String(text || "0").replace(/[^0-9.-]/g, ""));
    return Number.isFinite(num) && Math.abs(num) > 0;
  }

  function renderTiles() {
    if (!tilesHost) return;
    const s = getSummary();
    const isConnected = walletState.mode === WALLET_MODE_EXTERNAL
      || hasNonZeroFigure(s.freeShielded)
      || hasNonZeroFigure(s.lockedMargin)
      || hasNonZeroFigure(s.unrealisedPnl);
    if (!alwaysShowTiles && !isConnected) {
      if (bannerDismissed) {
        tilesHost.hidden = true;
        tilesHost.replaceChildren();
        return;
      }
      tilesHost.hidden = false;
      tilesHost.className = "devnet-connect-wrap";
      tilesHost.replaceChildren(
        el(
          "div",
          { class: "panel devnet-connect-banner", role: "status" },
          el("span", {
            class: "small devnet-connect-text",
            text: "Devnet Live: Connect wallet to mint test USDC & test shielded hedges via Helius Privacy Rings.",
          }),
          el(
            "div",
            { class: "devnet-connect-actions" },
            el("button", {
              type: "button",
              class: "cta devnet-connect-btn",
              text: "Connect Wallet",
              onclick: () => {
                walletOpen = true;
                alertsOpen = false;
                privacyTipOpen = false;
                alertsPopover.hidden = true;
                privacyPopover.hidden = true;
                renderWallet();
                walletPopover.hidden = false;
                walletBtn.setAttribute("aria-expanded", "true");
              },
            }),
            el("button", {
              type: "button",
              class: "mini",
              "aria-label": "Dismiss devnet banner",
              text: "×",
              onclick: () => {
                bannerDismissed = true;
                renderTiles();
              },
            }),
          ),
        ),
      );
      return;
    }
    tilesHost.hidden = false;
    tilesHost.className = "summary-tiles";
    const tiles = [
      { label: "Free shielded balance", value: s.freeShielded, privacy: "sealed", width: "md" },
      { label: "Locked margin & collateral", value: s.lockedMargin, privacy: "sealed", width: "md" },
      { label: "Unrealised PnL", value: s.unrealisedPnl, privacy: "sealed", width: "sm" },
      { label: "Public open markets", value: s.publicOi, privacy: "public", width: "md" },
    ];
    tilesHost.replaceChildren(
      ...tiles.map((t) =>
        el(
          "div",
          { class: "panel summary-tile" },
          el("span", { class: "lbl", text: t.label }),
          createValueNode({ value: t.value, privacy: t.privacy, width: t.width, view: currentView }),
        )),
    );
  }

  function renderAlerts() {
    const res = deriveAlerts({ ...getAlertState(), view: currentView });
    if (!res.visible) {
      alertsBtn.textContent = "Alerts";
      alertsBtn.classList.remove("has-alerts");
      alertsPopover.replaceChildren(
        el("p", { class: "small", text: "Alerts are sealed in the observer view." }),
        el("span", { class: "seal-bar is-lg", role: "img", "aria-label": "Sealed figure" }),
      );
      return;
    }
    alertsBtn.textContent = res.count > 0 ? `Alerts (${res.count})` : "Alerts (0)";
    alertsBtn.classList.toggle("has-alerts", res.count > 0);
    if (res.items.length === 0) {
      alertsPopover.replaceChildren(
        el("p", { class: "small", text: "No active risk or settlement alerts." }),
      );
    } else {
      alertsPopover.replaceChildren(
        ...res.items.map((item) =>
          el(
            "a",
            { class: `alert-item is-${item.severity}`, href: `${rootPrefix}${item.href}` },
            el("strong", { text: item.title }),
            el("span", { class: "small", text: item.detail }),
          )),
      );
    }
  }

  function activeWalletSnapshot() {
    const addr = walletState.mode === WALLET_MODE_EXTERNAL ? walletState.address : browserAddress;
    return {
      mode: walletState.mode,
      providerId: walletState.providerId,
      providerName: walletState.providerName,
      address: addr,
      browserAddress,
    };
  }

  function renderWallet() {
    const snap = activeWalletSnapshot();
    walletBtn.textContent = formatWalletLabel(snap);
    walletBtn.classList.toggle("is-connected", snap.mode === WALLET_MODE_EXTERNAL);
    walletBtn.title = snap.address
      ? `${snap.address} (public on Solana devnet). Click to switch signer.`
      : "Your address is public on Solana devnet. Click to connect a Solana wallet or use the instant browser key.";

    const detected = detectExternalWallets(window);
    const items = [
      el("div", { class: "wallet-pop-head" },
        el("strong", { text: "Signer on Solana devnet" }),
        el("span", { class: "small", text: "Addresses are public on devnet; use Privacy Ring to shield balances." })),
      el("div", { class: snap.mode === WALLET_MODE_BROWSER ? "wallet-option is-active" : "wallet-option" },
        el("div", { class: "wallet-opt-row" },
          el("strong", { text: "Instant browser key" }),
          el("span", { class: "mono small", text: snap.mode === WALLET_MODE_BROWSER ? "ACTIVE" : "READY" })),
        el("p", {
          class: "small mono",
          text: browserAddress ? `${shortAddress(browserAddress)} (non-extractable WebCrypto Ed25519)` : "Created automatically in this browser (no popups)",
        }),
        el("div", { class: "wallet-opt-actions" },
          browserAddress ? el("button", {
            type: "button",
            class: "mini",
            text: "Copy address",
            onclick: async () => {
              try {
                await navigator.clipboard.writeText(browserAddress);
                walletState.statusNote = `Copied ${shortAddress(browserAddress)}.`;
              } catch {
                walletState.statusNote = browserAddress;
              }
              renderWallet();
            },
          }) : null,
          snap.mode === WALLET_MODE_EXTERNAL ? el("button", {
            type: "button",
            class: "mini",
            text: "Use browser key",
            onclick: async () => {
              await disconnectExternalProvider(walletState);
              walletState = {
                mode: WALLET_MODE_BROWSER,
                providerId: null,
                providerName: null,
                address: null,
                provider: null,
                statusNote: "Switched back to the instant browser key.",
              };
              renderWallet();
              window.dispatchEvent(new CustomEvent("zkpi:wallet", { detail: activeWalletSnapshot() }));
            },
          }) : null)),
      el("div", { class: "wallet-ext-group" },
        el("span", { class: "lbl", text: "External Solana wallet" }),
        ...(detected.length > 0
          ? detected.map((entry) => {
            const isActive = snap.mode === WALLET_MODE_EXTERNAL && snap.providerId === entry.id;
            return el("div", { class: isActive ? "wallet-option is-active" : "wallet-option" },
              el("div", { class: "wallet-opt-row" },
                el("strong", { text: entry.name }),
                el("button", {
                  type: "button",
                  class: isActive ? "mini" : "cta",
                  text: isActive ? "Disconnect" : `Connect ${entry.name}`,
                  onclick: async () => {
                    try {
                      if (isActive) {
                        await disconnectExternalProvider(entry);
                        walletState = {
                          mode: WALLET_MODE_BROWSER,
                          providerId: null,
                          providerName: null,
                          address: null,
                          provider: null,
                          statusNote: `Disconnected ${entry.name}. Instant browser key is active.`,
                        };
                      } else {
                        const res = await connectExternalProvider(entry);
                        try { localStorage.setItem("zkpi_onboarded", "true"); } catch { /* ignore */ }
                        walletState = {
                          ...res,
                          statusNote: `Connected ${entry.name} (${shortAddress(res.address)}).`,
                        };
                      }
                    } catch (err) {
                      walletState.statusNote = err?.message || `Could not connect ${entry.name}.`;
                    }
                    renderTiles();
                    renderWallet();
                    window.dispatchEvent(new CustomEvent("zkpi:wallet", { detail: activeWalletSnapshot() }));
                  },
                })),
              isActive && snap.address ? el("p", { class: "small mono", text: `${shortAddress(snap.address)} · public on devnet` }) : null);
          })
          : [el("p", {
            class: "small",
            text: "No Solana wallet extension detected in this browser (Phantom, Solflare, or Wallet Standard). Your instant browser key works immediately with zero setup.",
          })])),
    ];
    if (walletState.statusNote) {
      items.push(el("p", { class: "small mono wallet-note", text: walletState.statusNote }));
    }
    walletPopover.replaceChildren(...items);
  }

  function sync() {
    document.body.dataset.view = currentView;
    document.body.dataset.mode = currentMode;
    btnYou.classList.toggle("is-on", currentView === VIEW_OWNER);
    btnYou.setAttribute("aria-pressed", String(currentView === VIEW_OWNER));
    btnOthers.classList.toggle("is-on", currentView === VIEW_OBSERVER);
    btnOthers.setAttribute("aria-pressed", String(currentView === VIEW_OBSERVER));
    privacyTryBtn.textContent = currentView === VIEW_OBSERVER ? "Switch back to You see" : "Preview Others see";
    btnSimple.classList.toggle("is-on", currentMode === MODE_SIMPLE);
    btnSimple.setAttribute("aria-pressed", String(currentMode === MODE_SIMPLE));
    btnPro.classList.toggle("is-on", currentMode === MODE_PRO);
    btnPro.setAttribute("aria-pressed", String(currentMode === MODE_PRO));
    renderTiles();
    renderAlerts();
    renderWallet();
    if (onStateChange) onStateChange({ view: currentView, mode: currentMode });
    window.dispatchEvent(new CustomEvent("zkpi:shell", { detail: { view: currentView, mode: currentMode } }));
  }

  btnYou.addEventListener("click", () => {
    currentView = VIEW_OWNER;
    try { sessionStorage.setItem(VIEW_KEY, currentView); } catch { /* ignore */ }
    sync();
  });
  btnOthers.addEventListener("click", () => {
    currentView = VIEW_OBSERVER;
    try { sessionStorage.setItem(VIEW_KEY, currentView); } catch { /* ignore */ }
    sync();
  });
  btnPrivacyTip.addEventListener("click", () => {
    privacyTipOpen = !privacyTipOpen;
    if (privacyTipOpen) {
      alertsOpen = false;
      walletOpen = false;
      alertsPopover.hidden = true;
      walletPopover.hidden = true;
      alertsBtn.setAttribute("aria-expanded", "false");
      walletBtn.setAttribute("aria-expanded", "false");
    }
    privacyPopover.hidden = !privacyTipOpen;
    btnPrivacyTip.setAttribute("aria-expanded", String(privacyTipOpen));
  });
  privacyTryBtn.addEventListener("click", () => {
    currentView = currentView === VIEW_OBSERVER ? VIEW_OWNER : VIEW_OBSERVER;
    try { sessionStorage.setItem(VIEW_KEY, currentView); } catch { /* ignore */ }
    privacyTipOpen = false;
    privacyPopover.hidden = true;
    btnPrivacyTip.setAttribute("aria-expanded", "false");
    sync();
  });
  btnSimple.addEventListener("click", () => {
    currentMode = MODE_SIMPLE;
    try { localStorage.setItem(MODE_KEY, currentMode); } catch { /* ignore */ }
    sync();
  });
  btnPro.addEventListener("click", () => {
    currentMode = MODE_PRO;
    try { localStorage.setItem(MODE_KEY, currentMode); } catch { /* ignore */ }
    sync();
  });
  alertsBtn.addEventListener("click", () => {
    alertsOpen = !alertsOpen;
    if (alertsOpen) {
      walletOpen = false;
      privacyTipOpen = false;
      walletPopover.hidden = true;
      privacyPopover.hidden = true;
      walletBtn.setAttribute("aria-expanded", "false");
      btnPrivacyTip.setAttribute("aria-expanded", "false");
    }
    alertsPopover.hidden = !alertsOpen;
    alertsBtn.setAttribute("aria-expanded", String(alertsOpen));
  });
  walletBtn.addEventListener("click", () => {
    walletOpen = !walletOpen;
    if (walletOpen) {
      alertsOpen = false;
      privacyTipOpen = false;
      alertsPopover.hidden = true;
      privacyPopover.hidden = true;
      alertsBtn.setAttribute("aria-expanded", "false");
      btnPrivacyTip.setAttribute("aria-expanded", "false");
      renderWallet();
    }
    walletPopover.hidden = !walletOpen;
    walletBtn.setAttribute("aria-expanded", String(walletOpen));
  });
  document.addEventListener("click", (ev) => {
    if (privacyTipOpen && !privacyPopover.contains(ev.target) && !btnPrivacyTip.contains(ev.target)) {
      privacyTipOpen = false;
      privacyPopover.hidden = true;
      btnPrivacyTip.setAttribute("aria-expanded", "false");
    }
    if (alertsOpen && !alertsPopover.contains(ev.target) && !alertsBtn.contains(ev.target)) {
      alertsOpen = false;
      alertsPopover.hidden = true;
      alertsBtn.setAttribute("aria-expanded", "false");
    }
    if (walletOpen && !walletPopover.contains(ev.target) && !walletBtn.contains(ev.target)) {
      walletOpen = false;
      walletPopover.hidden = true;
      walletBtn.setAttribute("aria-expanded", "false");
    }
  });
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape") {
      if (privacyTipOpen) {
        privacyTipOpen = false;
        privacyPopover.hidden = true;
        btnPrivacyTip.setAttribute("aria-expanded", "false");
      }
      if (alertsOpen) {
        alertsOpen = false;
        alertsPopover.hidden = true;
        alertsBtn.setAttribute("aria-expanded", "false");
      }
      if (walletOpen) {
        walletOpen = false;
        walletPopover.hidden = true;
        walletBtn.setAttribute("aria-expanded", "false");
      }
    }
  });

  sync();

  return {
    refresh: sync,
    getView: () => currentView,
    getMode: () => currentMode,
    setBrowserAddress(addr) {
      browserAddress = addr || null;
      renderWallet();
    },
    getActiveWallet: activeWalletSnapshot,
  };
}
