// The zKPI Strategies page: the vaults of `program/vaults`, each running one published rule
// on the perps, on Solana devnet with test tokens that are worth nothing.
//
// What it shows comes from three places and nowhere else: the vaults' service (`vaults-api`),
// which reads each vault and what it holds from the chain; the perps relayer, for the
// visitor's test tokens; and `data/zkpi.json`, for what each index measures and its unit.
// Where one of them does not answer, the page says so and shows no figure in its place.
//
// Everything here is public: there is no sealed figure on this page, and it says so where a
// visitor confirms. The visitor's key is the one the perps page made: it is kept by this
// browser and cannot be read out. The page reads every transaction before the key signs it
// (`model.js`).

import {
  GLOSSARY, base64, checkRequest, depositState, fromBase58, fromBase64, gateOf, holdingLines,
  indexText, marketName, money, openWallet, perShare, plainShares, positionWords,
  requestLines, ruleWords, settlementLine, sharesText, shown, timeLeft, typedMoney, typedShares,
  utc, withdrawState,
} from "./model.js";

const $ = (id) => document.getElementById(id);
// how often the chain's state is asked for while the page is in view, in milliseconds
const EVERY = 30_000;

const state = {
  live: null,       // the vaults' service's answer to `vaults`, or null while it is down
  data: null,       // data/zkpi.json, for each index's title and unit, or null
  holdings: [],     // what the visitor's address holds, by vault
  balance: null,    // the visitor's test USDC, in its smallest unit, or null if not known
  wallet: null,
  typed: {},        // by vault number: the sum and the shares typed
  holders: {},      // by vault number: every holding, once its list has been opened
  drawn: "",        // what the vaults were last drawn from, to draw again only on a change
  // a request's life: idle, preparing, review or sending
  ask: { stage: "idle", pending: null, ends: 0, timer: null },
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

// ─── what is known of a market and of the visitor ────────────────────────────

// Each index's title and unit by its ticker, from the published file.
function titles() {
  return Object.fromEntries((state.data?.markets ?? []).map((market) => [market.card.id, market.card.title]));
}

function unitOf(market) {
  return (state.data?.markets ?? []).find((found) => found.card.id === market.market)?.card.unit ?? "";
}

function holdingIn(vault) {
  return state.holdings.find((holding) => holding.number === vault.number) ?? null;
}

function typedIn(vault) {
  state.typed[vault.number] ??= { deposit: "", withdraw: "" };
  return state.typed[vault.number];
}

// ─── a vault ─────────────────────────────────────────────────────────────────

function fact(name, value) {
  return [el("dt", { text: name }), el("dd", { class: "mono", text: value })];
}

// What the vault holds: a row for each market, at its index, and its cash.
function holdsTable(vault) {
  const rows = vault.markets.map((market) => {
    const side = market.lots > 0 ? "is-long" : market.lots < 0 ? "is-short" : "";
    const unit = unitOf(market);
    return el("tr", {},
      el("th", { scope: "row", class: "ticker mono", text: marketName(market) }),
      el("td", { text: market.index === null ? "no index yet" : `${indexText(market.index, unit)} ${unit}`.trim() }),
      el("td", { class: side, text: positionWords(market.lots) }),
      el("td", { text: market.target === null ? "–" : positionWords(market.target) }),
      el("td", { text: money(market.equity) }));
  });
  rows.push(el("tr", {},
    el("th", { scope: "row", text: "Cash" }), el("td", {}), el("td", {}), el("td", {}),
    el("td", { text: money(vault.cash) })));
  return el("div", { class: "table-scroll" }, el("table", { class: "figures" },
    el("caption", { class: "lbl", text: "What it holds · public · test USDC" }),
    el("thead", {}, el("tr", {},
      el("th", { scope: "col", text: "Market" }), el("th", { scope: "col", text: "Index" }),
      el("th", { scope: "col", text: "Holds" }), el("th", { scope: "col", text: "Rule gives" }),
      el("th", { scope: "col", text: "Worth at the index" }))),
    el("tbody", {}, ...rows)));
}

// Who holds what in a vault, asked for when the list is opened: every holding is public.
function holdersList(vault) {
  const list = el("ul", {});
  const fill = () => {
    const held = state.holders[vault.number];
    if (!held) return;
    list.replaceChildren(...(held.holders.length === 0
      ? [el("li", { text: "Nobody holds anything here yet." })]
      : held.holders.map((holding) => {
        const parts = [`${sharesText(holding.shares)} shares`];
        if (holding.waiting > 0) parts.push(`${money(holding.waiting)} test USDC waiting to come in`);
        if (holding.asked > 0) parts.push(`${sharesText(holding.asked)} shares marked to go out`);
        return el("li", {}, el("span", { class: "mono", text: short(holding.owner), title: holding.owner }), `: ${parts.join(", ")}.`);
      })));
  };
  fill();
  return el("details", {
    class: "holders", open: Boolean(state.holders[vault.number]),
    ontoggle: async (event) => {
      if (!event.target.open || state.holders[vault.number]) return;
      try {
        state.holders[vault.number] = await ask("vaults/api/holders", { query: { vault: vault.number } });
        fill();
      } catch (refused) {
        list.replaceChildren(el("li", { text: refused.message }));
      }
    },
  }, el("summary", { text: `Who holds what · public · ${vault.holders} holder${vault.holders === 1 ? "" : "s"}` }), list);
}

// The buttons of one vault, set from what is typed and what is held, without the panel
// being drawn again: a sum being typed and the keyboard's place are kept.
function setButtons(vault) {
  const [typed, holding] = [typedIn(vault), holdingIn(vault)];
  const busy = state.ask.stage !== "idle";
  const deposit = depositState({
    live: state.live, vault, holding, wallet: state.wallet, balance: state.balance,
    amount: typedMoney(typed.deposit),
  });
  const withdraw = withdrawState({
    live: state.live, vault, holding, wallet: state.wallet, shares: typedShares(typed.withdraw),
  });
  const put = (id, found) => {
    const button = $(id);
    if (!button) return;
    button.disabled = busy || !found.enabled;
    button.textContent = found.label;
  };
  put(`deposit-go-${vault.number}`, deposit);
  put(`withdraw-go-${vault.number}`, withdraw);
  // a deposit can be taken back only while one waits: the button is there only then
  const back = $(`cancel-go-${vault.number}`);
  if (back) {
    back.hidden = !(holding?.waiting > 0);
    back.disabled = busy || !state.wallet || Boolean(holding?.due);
  }
}

function drawVault(vault) {
  const words = ruleWords(vault, titles());
  const [typed, holding] = [typedIn(vault), holdingIn(vault)];
  const number = vault.number;
  let standing = `settles in ${timeLeft(vault.next_settlement, state.live.time) ?? "a moment"}`;
  if (vault.unsettled > 0) standing = "settled, being paid";
  else if (vault.due) standing = "settlement due";
  const panel = el("article", { class: "panel vault", id: `vault-${number}`, "aria-labelledby": `vault-name-${number}` },
    el("div", { class: "contract-head" },
      el("span", { class: "lbl", text: `Vault ${number} · ${vault.markets.map(marketName).join(" · ")}` }),
      el("span", { class: `contract-state mono${vault.due || vault.unsettled > 0 ? "" : " is-open"}`, text: standing })),
    el("h3", { class: "vault-name", id: `vault-name-${number}`, text: words?.name ?? `Vault ${number}` }),
    el("p", { class: "vault-rule", text: words?.does ?? "This page has no words for this vault's rule. What the chain holds of it is below." }),
    words ? el("p", { class: "vault-risk", text: words.loses }) : null);

  const worth = gateOf(vault.value);
  const facts = el("dl", { class: "facts" },
    ...fact("A share at the last settlement", perShare(vault) === null ? "no settlement yet" : `${perShare(vault)} test USDC`),
    ...fact("Shares in issue", sharesText(vault.shares)),
    ...fact("Worth at the index now", vault.value === null ? "not known" : `${money(vault.value)} test USDC`),
    ...fact("Cap", `${money(vault.cap)} test USDC`),
    ...fact("Least deposit", `${money(vault.min_deposit)} test USDC`),
    ...fact("Waits to come in", `${money(vault.waiting_in)} test USDC`),
    ...fact("Marked to go out", `${sharesText(vault.asked_out)} shares`),
    ...fact("Most one settlement pays out", worth === null ? "not known" : `${money(worth)} test USDC`));
  const gate = el("p", { class: "small" });
  gate.append("Deposits and withdrawals are dealt at a ", term("settlement", "settlement"), ", through the ",
    term("gate", "gate"), " and under the ", term("cap", "cap"), ". ", settlementLine(vault, state.live.time));
  const valued = el("p", { class: "small" });
  valued.append("Its positions are read from the perps program and valued at the ", term("index", "index"),
    ", never at the mark. Each is kept at ", term("onex", "1x"), " by a ", term("rebalance", "rebalance"), ".");
  panel.append(facts, gate, holdsTable(vault), valued, holdersList(vault));

  // the visitor's own holding, and what they may ask
  panel.append(el("div", { class: "yours" },
    el("h4", { text: "Your holding · public" }),
    el("ul", {}, ...holdingLines(holding).map((text) => el("li", { text })))));
  if (!words) return panel;
  const depositInput = el("input", {
    id: `deposit-${number}`, type: "text", inputmode: "decimal", autocomplete: "off", spellcheck: "false",
    value: typed.deposit, "aria-describedby": `note-${number}`,
    oninput: (event) => {
      typed.deposit = event.target.value;
      setButtons(vault);
    },
  });
  const withdrawInput = el("input", {
    id: `withdraw-${number}`, type: "text", inputmode: "decimal", autocomplete: "off", spellcheck: "false",
    value: typed.withdraw, "aria-describedby": `note-${number}`,
    oninput: (event) => {
      typed.withdraw = event.target.value;
      setButtons(vault);
    },
  });
  panel.append(el("div", { class: "asks-of" },
    el("div", { class: "ask-row" },
      el("label", { for: depositInput.id }, "Deposit · test USDC", depositInput),
      el("button", {
        id: `deposit-go-${number}`, class: "cta", type: "button", text: "Type an amount",
        onclick: () => request(vault, { kind: "deposit", amount: typedMoney(typed.deposit) }),
      }),
      el("button", {
        id: `cancel-go-${number}`, class: "ghost-button", type: "button", text: "Take the waiting deposit back",
        onclick: () => request(vault, { kind: "cancel" }),
      })),
    el("div", { class: "ask-row" },
      el("label", { for: withdrawInput.id }, "Mark to be paid out · shares", withdrawInput),
      el("button", {
        class: "mini", type: "button", text: "All", "aria-label": "All your shares",
        onclick: () => {
          const held = holdingIn(vault);
          if (!held) return;
          typed.withdraw = plainShares(held.shares);
          withdrawInput.value = typed.withdraw;
          setButtons(vault);
        },
      }),
      el("button", {
        id: `withdraw-go-${number}`, class: "ghost-button", type: "button", text: "Type a number of shares",
        onclick: () => request(vault, { kind: "withdraw", shares: typedShares(typed.withdraw) }),
      })),
    el("p", { class: "entry-note", id: `note-${number}`, role: "status" })));
  return panel;
}

function draw() {
  const live = state.live;
  const network = $("network");
  network.textContent = live ? String(live.network).toUpperCase() : "NOT RUNNING";
  network.classList.toggle("off", !live);
  network.classList.toggle("on", Boolean(live));
  $("vaults-none").hidden = Boolean(live);
  $("vaults-none").textContent = "The vaults' service is not running.";
  if (live && live.vaults.length === 0) {
    $("vaults-none").hidden = false;
    $("vaults-none").textContent = "No vault has been made yet.";
  }
  $("read-line").textContent = live ? `Read from devnet at slot ${live.slot}. The cluster's clock reads ${utc(live.time)}.` : "";
  // The panels are drawn again only when what they are drawn from has changed: a reading
  // that says the same moves nothing on the page, and a sum being typed is kept.
  const from = JSON.stringify([live?.vaults ?? null, state.holdings, state.holders, titles(), Boolean(state.wallet)]);
  if (from !== state.drawn) {
    state.drawn = from;
    $("vault-list").replaceChildren(...(live?.vaults ?? []).map(drawVault));
  }
  for (const vault of live?.vaults ?? []) setButtons(vault);
}

// ─── a request's life: prepared, read, then confirmed, declined or run out ────

function setStage(stage) {
  state.ask.stage = stage;
  for (const vault of state.live?.vaults ?? []) setButtons(vault);
}

function endRequest() {
  clearInterval(state.ask.timer);
  state.ask.pending = null;
  state.ask.timer = null;
  if ($("review").open) $("review").close();
  setStage("idle");
}

function tick() {
  const left = Math.max(0, Math.ceil((state.ask.ends - Date.now()) / 1000));
  $("review-bar").value = left;
  $("review-left").textContent = `Expires in ${left}s`;
  if (left === 0 && state.ask.stage === "review") {
    endRequest();
    toast("The transaction waited too long and was let go. Nothing was sent. Ask again.");
  }
}

async function request(vault, wanted) {
  const note = $(`note-${vault.number}`);
  if (state.ask.stage !== "idle" || !state.wallet || !state.live) return;
  note.textContent = "";
  note.classList.remove("is-bad");
  setStage("preparing");
  try {
    const holding = holdingIn(vault);
    const prepared = await ask("vaults/api/prepare", {
      body: { owner: state.wallet.address, vault: vault.number, ...wanted },
    });
    const bytes = fromBase64(prepared.message);
    // the page reads what the service made before the key is asked for anything
    const checked = checkRequest(bytes, {
      me: state.wallet.publicKey,
      relayer: fromBase58(state.live.relayer),
      program: fromBase58(state.live.program),
      vault: fromBase58(vault.vault),
      request: wanted,
    });
    const summary = requestLines(checked, prepared, vault, holding);
    const life = Number(prepared.expires_in) > 0 ? Number(prepared.expires_in) : 60;
    state.ask.pending = { id: prepared.id, bytes, vault, kind: wanted.kind };
    state.ask.ends = Date.now() + life * 1000;
    $("review-title").textContent = summary.title;
    $("review-lines").replaceChildren(...summary.lines.map((text) => el("li", { text })));
    $("review-worst").textContent = summary.worst;
    $("review-bar").max = life;
    setStage("review");
    tick();
    state.ask.timer = setInterval(tick, 250);
    $("review").showModal();
  } catch (refused) {
    endRequest();
    // a transaction that is not the one asked for: nothing is signed
    note.textContent = refused instanceof Refused ? refused.message : `Nothing was signed: ${refused.message}.`;
    note.classList.add("is-bad");
    await readChain();
  }
}

async function confirm() {
  const pending = state.ask.pending;
  if (!pending || state.ask.stage !== "review") return;
  clearInterval(state.ask.timer);
  state.ask.stage = "sending";
  $("review-confirm").disabled = true;
  $("review-cancel").disabled = true;
  $("review-left").textContent = "Sending your transaction…";
  try {
    // the bytes signed are the bytes that were checked
    const signature = base64(await state.wallet.sign(pending.bytes));
    const landed = await ask("vaults/api/submit", { body: { id: pending.id, signature } });
    const typed = typedIn(pending.vault);
    if (pending.kind === "deposit") typed.deposit = "";
    if (pending.kind === "withdraw") typed.withdraw = "";
    state.drawn = "";
    toast(`Done · slot ${landed.slot}. Transaction ${short(landed.signature)}.`);
  } catch (refused) {
    toast(`${refused.message || "That did not work."} Nothing moved.`, 12);
  } finally {
    $("review-confirm").disabled = false;
    $("review-cancel").disabled = false;
    endRequest();
    delete state.holders[pending.vault.number];
    await Promise.all([readChain(), readBalance()]);
  }
}

function decline() {
  if (state.ask.stage !== "review") return;
  endRequest();
  toast("Declined. Nothing was sent.");
}

// ─── reading ─────────────────────────────────────────────────────────────────

async function readData() {
  try {
    const response = await fetch(new URL("../data/zkpi.json", document.baseURI), { cache: "no-cache" });
    if (!response.ok) throw new Error(String(response.status));
    state.data = await response.json();
  } catch {
    // without it a market is named by its ticker and an index has no unit beside it
    state.data = null;
  }
  $("credits").textContent = (state.data?.credits ?? []).length === 0 ? ""
    : `History before the reader began is from Trillium: ${state.data.credits.map((credit) => `${credit.name} (${credit.licence})`).join(", ")}.`;
}

async function readChain() {
  try {
    const live = await ask("vaults/api/vaults");
    // only a test instance is ever shown as running
    state.live = live.test_tokens === true ? live : null;
  } catch {
    state.live = null;
  }
  if (state.live && state.wallet) {
    try {
      state.holdings = (await ask("vaults/api/holdings", { query: { owner: state.wallet.address } })).holdings;
    } catch { /* what was held stays shown until the next reading */ }
  } else if (!state.live) {
    state.holdings = [];
  }
  $("down").hidden = Boolean(state.live);
  $("down").textContent = state.live ? "" : "The vaults could not be read. Nothing is shown in their place.";
  draw();
}

async function readBalance() {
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
  for (const vault of state.live?.vaults ?? []) setButtons(vault);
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
  $("review-cancel").addEventListener("click", decline);
  // Escape lets the request go as Decline does, and not while it is being sent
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
  try {
    state.wallet = await openWallet(keys, crypto.subtle);
    $("address").textContent = short(state.wallet.address);
    $("address").title = `${state.wallet.address}. Your address is public.`;
    $("address-copy").disabled = false;
    $("faucet").disabled = false;
  } catch {
    $("address").textContent = "this browser keeps no key";
  }
  await Promise.all([readChain(), readBalance()]);
  setInterval(() => {
    if (document.visibilityState !== "visible" || state.ask.stage !== "idle") return;
    readChain();
    readBalance();
  }, EVERY);
}

start();
