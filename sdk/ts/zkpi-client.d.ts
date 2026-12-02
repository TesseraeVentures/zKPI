export const DEFAULT_BASE_URL: string;
export const USDC_SCALE: number;
export const LOT_SCALE: number;

export class ZKpiApiError extends Error {
  status: number;
  code: string;
  payload: unknown;
  constructor(status: number, code: string, message: string, payload?: unknown);
}

export interface MakerApplicationParams {
  maker: string;
  name: string;
  quoter?: string | null;
  at: number;
}

export interface IndicativeQuoteParams {
  maker: string;
  market: string;
  tenor: string;
  bid: number;
  ask: number;
  maxLots: number;
  expiry: number;
}

export interface ReplaySummary {
  ok: boolean;
  markets: number;
  steps: number;
  mismatches: Array<{ market: string; epoch: number; computed: string; expected: string }>;
}

export function makerApplicationMessage(params: MakerApplicationParams): string;
export function indicativeQuoteMessage(params: IndicativeQuoteParams): string;
export function kpiQuoteMessage(params: {
  maker: string;
  contract: string;
  side: number;
  ask: number;
  maxUnits: number;
  expiry: number;
}): string;
export function computeFundIdxBasket(
  pumpValues: Array<number | bigint>,
  jupValues: Array<number | bigint>,
  solRevValues: Array<number | bigint>,
  baseIndex?: number,
): bigint[];
export function replayEmaSeries(
  observations: Array<number | bigint | string>,
  bounds?: { floor?: number | bigint | null; cap?: number | bigint | null },
): bigint[];
export function verifyDay1Replay(day1Doc: Record<string, unknown>): ReplaySummary;

export interface ZKpiClientOptions {
  baseUrl?: string;
  apiKey?: string | null;
  fetchImpl?: typeof globalThis.fetch;
}

export class ZKpiClient {
  baseUrl: string;
  apiKey: string | null;
  constructor(options?: ZKpiClientOptions);

  ringHealth(): Promise<Record<string, unknown>>;
  ringInfo(): Promise<Record<string, unknown>>;
  ringKpiInfo(): Promise<Record<string, unknown>>;
  ringKpiAccounts(params: { contract: string; maker?: string | null; quoteId?: number | null }): Promise<Record<string, unknown>>;
  ringKpiQuote(params: { contract: string; side: number; units: number; price?: number; maker?: string | null }): Promise<Record<string, unknown>>;
  ringEscapeHatch(): Promise<Record<string, unknown>>;
  ringQuote(params: { market: string; tenor: string; side: "buy" | "sell"; lots: string; close?: boolean }): Promise<Record<string, unknown>>;
  ringFaucet(address: string): Promise<Record<string, unknown>>;
  ringLeaves(hashes: string[]): Promise<Record<string, unknown>>;
  ringSubmitRequest(envelope: Record<string, unknown>): Promise<Record<string, unknown>>;
  ringPollRequest(id: string): Promise<Record<string, unknown>>;
  ringPositions(watch: Record<string, unknown>): Promise<Record<string, unknown>>;
  ringAudit(asked: Record<string, unknown>): Promise<Record<string, unknown>>;

  perpsHealth(): Promise<Record<string, unknown>>;
  perpsInfo(): Promise<Record<string, unknown>>;
  perpsMarkets(): Promise<Record<string, unknown>>;
  perpsRegistry(): Promise<Record<string, unknown>>;
  perpsMakers(): Promise<Record<string, unknown>>;
  perpsMaker(address: string): Promise<Record<string, unknown>>;
  applyAsMaker(params: MakerApplicationParams & { signature: string }): Promise<Record<string, unknown>>;
  indicativeQuotes(params?: { market?: string | null; tenor?: string | null }): Promise<Record<string, unknown>>;
  submitIndicativeQuote(params: IndicativeQuoteParams & { signature: string }): Promise<Record<string, unknown>>;
  perpsTelemetry(): Promise<Record<string, unknown>>;
  perpsRisk(): Promise<Record<string, unknown>>;
  marginOffset(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  perpsAccount(trader: string): Promise<Record<string, unknown>>;
  perpsQuote(params: { trader: string; market: string; tenor: string; side: "buy" | "sell"; lots: number; maker?: string | null }): Promise<Record<string, unknown>>;
  perpsPrepare(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  perpsSubmit(params: { id: string; signature: string }): Promise<Record<string, unknown>>;
  perpsLanded(signature: string): Promise<Record<string, unknown>>;
  perpsFaucet(trader: string): Promise<Record<string, unknown>>;

  partnerMe(): Promise<Record<string, unknown>>;
  partnerAccounts(): Promise<Record<string, unknown>>;
  partnerStatement(): Promise<Record<string, unknown>>;
  partnerBulkPrepare(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  partnerBulkSubmit(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  partnerBulkStatus(batch: string): Promise<Record<string, unknown>>;

  kpiContracts(): Promise<Record<string, unknown>>;
  kpiOptions(): Promise<Record<string, unknown>>;
  kpiStakes(taker: string): Promise<Record<string, unknown>>;
  kpiGovernance(): Promise<Record<string, unknown>>;
  kpiMakerQuotes(params?: { contract?: string | null }): Promise<Record<string, unknown>>;
  submitKpiMakerQuote(params: { maker: string; contract: string; side: number; ask: number; maxUnits: number; expiry: number; signature: string }): Promise<Record<string, unknown>>;
  kpiQuoteSingle(params: { taker: string; contract: string; side: string; units: number }): Promise<Record<string, unknown>>;
  kpiQuoteCombo(params: { taker: string; legs: Array<{ contract: string; side: string; units: number }> }): Promise<Record<string, unknown>>;
  kpiEnter(params: { id: string; signature?: string | null; signatures?: string[] | null }): Promise<Record<string, unknown>>;

  vaultsHealth(): Promise<Record<string, unknown>>;
  vaults(): Promise<Record<string, unknown>>;
  vaultHoldings(owner: string): Promise<Record<string, unknown>>;
  vaultPrepare(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  vaultSubmit(payload: Record<string, unknown>): Promise<Record<string, unknown>>;

  zkpiIndices(): Promise<Record<string, unknown>>;
  day1Markets(): Promise<Record<string, unknown>>;
  marketFeed(): Promise<Record<string, unknown>>;

  streamMarks(options: {
    markets?: "all" | Array<{ market: string; tenor?: string }>;
    onFrame: (frame: Record<string, unknown>, ws: WebSocket) => void;
    onError?: (err: unknown) => void;
    onClose?: (ev: unknown) => void;
    WebSocketImpl?: typeof WebSocket;
  }): WebSocket;
}
