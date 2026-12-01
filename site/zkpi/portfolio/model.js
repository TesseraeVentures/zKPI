// What the Portfolio page works out from what it is given, kept apart from the screen so it
// can be tested on its own (node --test site/test). Nothing here reaches the network, and
// every figure it returns is one it was handed by one of the test's three services: the
// perps relayer, the quote service and the vaults' service.

import { inFull, millionths, sideLabel, stakeLine } from "../model.js";
import { indexText, lotsText, money, ruleWords, sharesText, whole } from "../strategies/model.js";

// The key's code and its encodings, and the figures' own words, from the two models that
// have them.
export { openWallet, shown, utc } from "../model.js";
export { money } from "../strategies/model.js";

const ONE = 1_000_000n;

// Money with its sign said, for a gain or a loss: a plus before a gain, a minus before a
// loss, and neither before nothing.
export function signedMoney(raw) {
  const value = whole(raw);
  if (value === null) return "–";
  if (value === 0n) return money(0n);
  return `${value > 0n ? "+" : "-"}${money(value < 0n ? -value : value)}`;
}

// A perp position as the page's row: the market, what is held, where it was entered and
// where it is marked, its margin, what it has made at the mark, and the mark at which a
// keeper may first liquidate it. `unit` is the index's own unit, or nothing.
export function positionRow(position, unit = "") {
  const at = (price) => `${indexText(price, unit)} ${unit}`.trim();
  return {
    market: position.market,
    side: position.lots > 0 ? "long" : "short",
    holds: `${position.lots > 0 ? "long" : "short"} ${lotsText(position.lots)} lots`,
    entry: at(position.entry),
    mark: at(position.mark),
    margin: money(position.margin),
    made: signedMoney(position.pnl),
    liquidation: position.liquidation === null || position.liquidation === undefined
      ? "none it can reach" : at(position.liquidation),
    below: position.liquidatable === true,
  };
}

// What a stake would receive, in words, from what the quote service says of it. A stake in a
// contract by levels is paid 1.00 a unit if its side is the one that is right, and nothing
// otherwise. A stake in an option is paid its part of each unit, by where the sum falls, and
// that part is known once the option has settled.
export function stakeReceives(stake) {
  const units = inFull(BigInt(stake.units) * ONE);
  const back = `${inFull(millionths(stake.paid))} test USDC, paid back`;
  if (stake.kind === "slope") {
    if (stake.state === "pays back") return back;
    if (stake.state === "settled") {
      return stake.receives === null || stake.receives === undefined
        ? "settled" : `${inFull(millionths(stake.receives))} test USDC`;
    }
    return `between nothing and ${units} test USDC, by where the sum falls`;
  }
  if (stake.state === "won") return `${units} test USDC`;
  if (stake.state === "lost") return "nothing";
  if (stake.state === "pays back") return back;
  return `${units} test USDC if ${sideLabel(stake.side)} is right, and nothing otherwise`;
}

// A stake as the page's row: which contract it is in, what is held, what it would receive,
// and the page it was entered on. `rows` are the contracts and the options the quote service
// lists, by which a stake's contract is named.
export function stakeRow(stake, rows) {
  const row = (rows ?? []).find((found) => found.contract === stake.contract) ?? null;
  const where = row
    ? `${row.card ? `${row.card}, epochs` : "Epochs"} ${row.first_epoch} to ${row.last_epoch}`
    : "A contract the service no longer lists";
  return {
    where,
    holds: stakeLine(stake),
    receives: stakeReceives(stake),
    option: stake.kind === "slope",
  };
}

// A holding in a vault as the page's row. `vault` is the vault's own row, or nothing if the
// service did not name it. `titles` is each market's title by its ticker, or nothing.
export function holdingRow(holding, vault, titles = null) {
  const words = vault ? ruleWords(vault, titles) : null;
  let standing = "";
  if (holding.due) standing = "dealt by the last settlement, and waiting to be paid";
  else if (holding.waiting > 0 || holding.asked > 0) standing = "waits for the next settlement";
  return {
    name: words?.name ?? `Vault ${holding.number}`,
    number: holding.number,
    shares: sharesText(holding.shares),
    worth: holding.shares > 0 ? money(holding.worth) : money(0n),
    waiting: money(holding.waiting),
    asked: sharesText(holding.asked),
    standing,
  };
}

// Whether anything at all is held somewhere, for the page's one line when nothing is.
export function holdsNothing({ account, stakes, holdings }) {
  return (account?.positions ?? []).length === 0 && (stakes ?? []).length === 0
    && (holdings ?? []).every((holding) => !(holding.shares > 0 || holding.waiting > 0));
}
