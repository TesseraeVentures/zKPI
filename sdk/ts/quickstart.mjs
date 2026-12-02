// Zero-dependency quickstart against live https://zkpi.whether.market:
//   node sdk/ts/quickstart.mjs
// Optional WebSocket smoke check:
//   node sdk/ts/quickstart.mjs --ws

import { ZKpiClient, verifyDay1Replay } from "./zkpi-client.mjs";

const client = new ZKpiClient({ baseUrl: process.env.ZKPI_URL ?? "https://zkpi.whether.market" });

const [ringInfo, ringKpi, ringQuote, markets, telemetry, contracts, vaults, day1] = await Promise.all([
  client.ringInfo(),
  client.ringKpiInfo(),
  client.ringQuote({ market: "SOL-REV-PERP", tenor: "7E", side: "buy", lots: "1.000" }),
  client.perpsMarkets(),
  client.perpsTelemetry(),
  client.kpiContracts(),
  client.vaults(),
  client.day1Markets(),
]);

const replay = verifyDay1Replay(day1);
console.log(`Privacy Ring: ${ringInfo.ring_program} (${ringInfo.network}, kpi_linked=${ringKpi.linked})`);
console.log(`Firm Ring Quote SOL-REV-PERP 1.000 buy: price=${ringQuote.price} limit=${ringQuote.ring.limit} margin=${ringQuote.ring.margin}`);
console.log(`Perps: ${markets.rows?.length ?? 0} markets (admitted_makers=${telemetry.admitted_makers}, gross_oi=${telemetry.total_gross_open_lots}) | Contracts: ${contracts.contracts?.length ?? 0} | Vaults: ${vaults.vaults?.length ?? 0}`);
console.log(`Replay check: ok=${replay.ok} (${replay.markets} markets, ${replay.steps} EMA steps, ${replay.mismatches.length} diffs)`);

if (process.argv.includes("--ws")) {
  console.log("Connecting to WebSocket stream...");
  await new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      ws.close();
      reject(new Error("WebSocket timed out waiting for hello/mark frames"));
    }, 15_000);
    let sawHello = false;
    let sawSubscribed = false;
    const ws = client.streamMarks({
      markets: "all",
      onFrame(frame) {
        console.log("WS frame:", JSON.stringify(frame));
        if (frame.type === "hello") sawHello = true;
        if (frame.type === "subscribed") sawSubscribed = true;
        if (sawHello && sawSubscribed) {
          clearTimeout(timer);
          ws.close();
          resolve();
        }
      },
      onError(err) {
        clearTimeout(timer);
        reject(err);
      },
    });
  });
}
