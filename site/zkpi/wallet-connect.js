// Wallet Connect helper alongside the instant non-extractable browser key.
// Supports injected Solana wallets (Phantom, Solflare) and any Wallet Standard
// Solana provider with zero external packages, keeping the instant browser key as default.

export const WALLET_MODE_BROWSER = "browser";
export const WALLET_MODE_EXTERNAL = "external";

const CHOICE_KEY = "zkpi-wallet-provider";

export function shortAddress(address) {
  if (!address || typeof address !== "string" || address.length < 10) return address || "none";
  return `${address.slice(0, 4)}…${address.slice(-4)}`;
}

export function formatWalletLabel({
  mode = WALLET_MODE_BROWSER,
  providerName = null,
  address = null,
} = {}) {
  if (mode === WALLET_MODE_EXTERNAL && providerName && address) {
    return `${providerName} · ${shortAddress(address)}`;
  }
  if (address) {
    return `Browser · ${shortAddress(address)}`;
  }
  return "Wallet";
}

export function detectExternalWallets(win = typeof window !== "undefined" ? window : null) {
  if (!win) return [];
  const found = [];
  const seen = new Set();

  const add = (id, name, provider) => {
    if (!provider || seen.has(id)) return;
    seen.add(id);
    found.push({ id, name, provider });
  };

  if (win.phantom?.solana?.isPhantom) {
    add("phantom", "Phantom", win.phantom.solana);
  } else if (win.solana?.isPhantom) {
    add("phantom", "Phantom", win.solana);
  }

  if (win.solflare?.isSolflare) {
    add("solflare", "Solflare", win.solflare);
  }

  // Generic Wallet Standard registry if present on navigator/window
  const stdList = Array.isArray(win.__zkpiStandardWallets) ? win.__zkpiStandardWallets : [];
  for (const w of stdList) {
    const hasSolana = Array.isArray(w?.chains) && w.chains.some((c) => String(c).startsWith("solana:"));
    const connectFeature = w?.features?.["standard:connect"];
    if (hasSolana && connectFeature?.connect) {
      const id = `std-${String(w.name || "wallet").toLowerCase().replace(/[^a-z0-9]+/g, "-")}`;
      add(id, w.name || "Solana Wallet", {
        isWalletStandard: true,
        wallet: w,
        async connect() {
          const res = await connectFeature.connect();
          const acct = res?.accounts?.[0] ?? w.accounts?.[0];
          return { publicKey: acct?.address ? { toBase58: () => acct.address } : null };
        },
        async disconnect() {
          const disc = w.features?.["standard:disconnect"];
          if (disc?.disconnect) await disc.disconnect();
        },
      });
    }
  }

  return found;
}

export function registerStandardWalletListener(win = typeof window !== "undefined" ? window : null) {
  if (!win || typeof win.addEventListener !== "function") return;
  if (!Array.isArray(win.__zkpiStandardWallets)) win.__zkpiStandardWallets = [];
  const register = (wallet) => {
    if (!wallet || win.__zkpiStandardWallets.includes(wallet)) return;
    win.__zkpiStandardWallets.push(wallet);
  };
  win.addEventListener("wallet-standard:register-wallet", (event) => {
    if (typeof event?.detail === "function") event.detail({ register });
  });
  try {
    win.dispatchEvent(new CustomEvent("wallet-standard:app-ready", { detail: { register } }));
  } catch { /* ignore */ }
}

export async function connectExternalProvider(entry) {
  if (!entry?.provider?.connect) {
    throw new Error("Selected wallet provider cannot connect.");
  }
  const resp = await entry.provider.connect();
  const pk = resp?.publicKey ?? entry.provider.publicKey;
  const address = typeof pk === "string"
    ? pk
    : typeof pk?.toBase58 === "function"
      ? pk.toBase58()
      : typeof pk?.toString === "function"
        ? pk.toString()
        : null;
  if (!address) {
    throw new Error(`${entry.name} did not return a Solana address.`);
  }
  try { sessionStorage.setItem(CHOICE_KEY, entry.id); } catch { /* ignore */ }
  return {
    mode: WALLET_MODE_EXTERNAL,
    providerId: entry.id,
    providerName: entry.name,
    address,
    provider: entry.provider,
  };
}

export async function disconnectExternalProvider(entry) {
  try {
    if (entry?.provider?.disconnect) await entry.provider.disconnect();
  } catch { /* ignore */ }
  try { sessionStorage.removeItem(CHOICE_KEY); } catch { /* ignore */ }
  return {
    mode: WALLET_MODE_BROWSER,
    providerId: null,
    providerName: null,
  };
}

export function getStoredWalletChoice() {
  try {
    return sessionStorage.getItem(CHOICE_KEY);
  } catch {
    return null;
  }
}
