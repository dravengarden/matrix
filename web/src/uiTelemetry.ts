import { clearDualStorage, readDualStorage, safeSessionStorage, writeDualStorage } from "./storageCompat";
import { SignalRing } from "./uiSignalRing";
import { defaultIdentity, defaultScheduleIdle, defaultSend } from "./uiSignalPorts";
import { createSignalPageFence, type SignalPageFence } from "./uiSignalFence";
// Content-free failure/anomaly capture. Recording is a bounded in-memory
// operation; persistence, serialization and retry live on the idle lane.

import {
  SignalSpool,
  SignalSpoolFencedError,
  DEFAULT_SPOOL_LIMITS,
  dropEvent,
  prepareSpoolBatch,
  settleSpoolBatch,
  spoolItem,
  type BoundSpool,
  type DropCause,
  type SpoolLimits,
} from "./uiSignalSpool";
import { IdbPersistenceError } from "@cowboy/state-sync-idb";
import { productSyncPrincipal } from "./productSyncIdentity";
import {
  clearProductSignalSpool,
  installSignalLifecycle,
  openProductSpool,
  resolveProductSignalDataset,
} from "./uiSignalLifecycle";
import { SignalCodes } from "./signalCodes.generated";
import { discardSignal } from "./discardSignal";
import {
  SIGNAL_DESCRIPTIONS,
  SIGNAL_FIELDS,
  UI_SIGNAL_CODES,
  UI_TELEMETRY_DOMAINS,
  type UiSignalCode,
  type UiTelemetryDomain,
} from "./signalCodes.generated";
export { UI_TELEMETRY_DOMAINS, type UiTelemetryDomain } from "./signalCodes.generated";

export type UiTelemetryLevel = "debug" | "info" | "warn" | "error";
export type UiTelemetryScalar = string | number | boolean | null;
export type UiTelemetryFields = Record<string, UiTelemetryScalar | undefined>;

export interface UiTelemetryRecord {
  ts_ms: number;
  level: "debug" | "info" | "warning" | "error";
  code: UiSignalCode;
  /** Replayed context is not another measured observation. */
  context_only?: true;
  trace_id?: string;
  msg: string;
  fields: Record<string, UiTelemetryScalar>;
}

export interface UiTelemetryBatchPayload {
  platform: "ios" | "macos" | "web";
  surface: "mobile" | "tablet" | "desktop";
  build: string;
  events: UiTelemetryRecord[];
  batch_id: string;
  principal: string;
}

export interface SignalDataset {
  readonly id: string;
  readonly signal: AbortSignal;
}

export interface UiTelemetryOptions {
  endpoint?: string;
  maxQueue?: number;
  maxBatch?: number;
  maxBodyBytes?: number;
  flushIntervalMs?: number;
  batchThreshold?: number;
  breadcrumbLimit?: number;
  rateWindowMs?: number;
  rateBudgetPerDomain?: number;
  now?: () => number;
  send?: (
    url: string,
    body: string,
    keepalive: boolean,
    signal?: AbortSignal,
    datasetId?: string,
  ) => Promise<number | void> | number | void;
  principal?: () => string | undefined;
  online?: () => boolean;
  openSpool?: (datasetId?: string) => Promise<BoundSpool | null>;
  dataset?: () => Promise<SignalDataset | null>;
  fence?: SignalPageFence;
  clearSpool?: (epoch: string | undefined, replacement: string | undefined) => Promise<void>;
  withLease?: (key: string, drain: () => Promise<void>) => Promise<void>;
  spoolLimits?: Partial<SpoolLimits>;
  scheduleIdle?: (cb: () => void) => () => void;
  identity?: () => {
    platform: "ios" | "macos" | "web";
    surface: "mobile" | "tablet" | "desktop";
    build: string;
  };
}

const DEFAULT_ENDPOINT = "/api/telemetry/ui-logs";
const DEFAULT_MAX_QUEUE = 384;
const DEFAULT_MAX_BATCH = 48;
const DEFAULT_MAX_BODY_BYTES = 56 * 1024;
const DEFAULT_FLUSH_INTERVAL_MS = 15_000;
const DEFAULT_BATCH_THRESHOLD = 32;
const DEFAULT_BREADCRUMB_LIMIT = 14;
const DEFAULT_RATE_WINDOW_MS = 10_000;
const DEFAULT_RATE_BUDGET = 48;
const MAX_FIELDS_PER_RECORD = 36;
const SENSITIVE_KEY_RE =
  /token|secret|password|authorization|cookie|clipboard|prompt|raw_text|document_text|selection_text|content_text|inner_html/i;
const VALID_CODES = new Set<string>(UI_SIGNAL_CODES);
const VALID_TOKEN_RE = /^[a-zA-Z0-9_.:-]{1,64}$/;

interface RateState {
  windowStart: number;
  count: number;
  dropped: number;
}

export function round1(value: number): number {
  return Number.isFinite(value) ? Math.round(value * 10) / 10 : 0;
}

export function sanitizeUiTraceId(
  prefix: "s" | "ed",
  raw: string | null | undefined,
): string | undefined {
  if (!raw) return undefined;
  const cleaned = raw.replace(/[^a-zA-Z0-9_.:-]/g, "").slice(0, 56);
  return cleaned ? `${prefix}:${cleaned}` : undefined;
}

export function sanitizeFields(
  code: keyof typeof SIGNAL_FIELDS,
  input: UiTelemetryFields | undefined,
): Record<string, UiTelemetryScalar> {
  if (!input) return {};
  const out: Record<string, UiTelemetryScalar> = {};
  const schema = SIGNAL_FIELDS[code] as Record<string, string> | undefined;
  if (!schema) return out;
  let count = 0;
  for (const [key, value] of Object.entries(input)) {
    if (count >= MAX_FIELDS_PER_RECORD) break;
    if (value === undefined) continue;
    if (!VALID_TOKEN_RE.test(key) || SENSITIVE_KEY_RE.test(key) || !Object.hasOwn(schema, key))
      continue;
    const kind = schema[key];
    if (
      kind !== "scalar" &&
      !(kind === "string" && typeof value === "string") &&
      !(kind === "boolean" && typeof value === "boolean") &&
      !(kind === "number" && typeof value === "number") &&
      !(kind === "integer" && Number.isInteger(value))
    )
      continue;
    if (typeof value === "number") {
      if (!Number.isFinite(value)) continue;
      out[key] = Number.isInteger(value) ? value : round1(value);
      count += 1;
    } else if (typeof value === "boolean" || value === null) {
      out[key] = value;
      count += 1;
    } else if (typeof value === "string") {
      out[key] = value.slice(0, 140);
      count += 1;
    }
  }
  return out;
}

function normalizeLevel(level: UiTelemetryLevel): UiTelemetryRecord["level"] {
  return level === "warn" ? "warning" : level;
}

function domainMap<T>(create: () => T): Record<UiTelemetryDomain, T> {
  return Object.fromEntries(UI_TELEMETRY_DOMAINS.map((domain) => [domain, create()])) as Record<
    UiTelemetryDomain,
    T
  >;
}

export class UiTelemetryClient {
  private readonly endpoint: string;
  private readonly limits: SpoolLimits;
  private readonly spool: SignalSpool;
  private readonly resolveDataset: UiTelemetryOptions["dataset"];
  private readonly clearSpool: UiTelemetryOptions["clearSpool"];
  private readonly fence: SignalPageFence | undefined;
  private dataset: SignalDataset | undefined;
  private replacementEpoch: string | undefined;
  private readonly principal: () => string | undefined;
  private readonly online: () => boolean;
  private readonly withLease: UiTelemetryOptions["withLease"];
  private readonly flushIntervalMs: number;
  private readonly batchThreshold: number;
  private readonly breadcrumbLimit: number;
  private readonly rateWindowMs: number;
  private readonly rateBudget: number;
  private readonly now: () => number;
  private readonly send: NonNullable<UiTelemetryOptions["send"]>;
  private readonly scheduleIdle: NonNullable<UiTelemetryOptions["scheduleIdle"]>;
  private readonly identity: NonNullable<UiTelemetryOptions["identity"]>;

  private readonly queue: SignalRing;
  private breadcrumbs = domainMap<UiTelemetryRecord[]>(() => []);
  private rate = domainMap<RateState>(() => ({ windowStart: 0, count: 0, dropped: 0 }));
  private typingUntil = 0;
  private busy = { scroll: false, ime: false };
  private signedOut = false;
  private inFlight: Promise<void> | undefined;
  private active: AbortController | undefined;
  private owner: string | undefined;
  private authPaused = false;
  private wakeRetry = false;
  private recover = false;
  private sealPromise: Promise<void> | undefined;
  private pendingLoss: Partial<Record<DropCause, number>> = {};
  private storageReported = false;
  private lossRestored = false;
  private pagehidePending = false;
  private cancelIdleFlush: (() => void) | null = null;
  private intervalId: ReturnType<typeof setInterval> | null = null;
  private readonly bootTag = Math.floor(Math.random() * 0x1000000).toString(36);
  private incidentSeq = 0;
  private queueDropped = 0;

  constructor(options: UiTelemetryOptions = {}) {
    this.endpoint = options.endpoint ?? DEFAULT_ENDPOINT;
    this.queue = new SignalRing(Math.max(1, options.maxQueue ?? DEFAULT_MAX_QUEUE));
    this.principal = options.principal ?? (() => "fixture");
    this.online = options.online ?? (() => globalThis.navigator?.onLine !== false);
    this.withLease = options.withLease;
    this.limits = {
      ...DEFAULT_SPOOL_LIMITS,
      ...options.spoolLimits,
      maxBatch: options.maxBatch ?? DEFAULT_MAX_BATCH,
      maxBodyBytes: options.maxBodyBytes ?? DEFAULT_MAX_BODY_BYTES,
    };
    this.flushIntervalMs = options.flushIntervalMs ?? DEFAULT_FLUSH_INTERVAL_MS;
    this.batchThreshold = options.batchThreshold ?? DEFAULT_BATCH_THRESHOLD;
    this.breadcrumbLimit = options.breadcrumbLimit ?? DEFAULT_BREADCRUMB_LIMIT;
    this.rateWindowMs = options.rateWindowMs ?? DEFAULT_RATE_WINDOW_MS;
    this.rateBudget = options.rateBudgetPerDomain ?? DEFAULT_RATE_BUDGET;
    this.now = options.now ?? (() => Date.now());
    this.resolveDataset = options.dataset;
    this.clearSpool = options.clearSpool;
    this.fence = options.fence;
    this.spool = new SignalSpool(
      this.limits,
      this.now,
      options.openSpool ? () => options.openSpool!(this.dataset?.id) : undefined,
      this.fence,
    );
    this.send = options.send ?? defaultSend;
    this.scheduleIdle = options.scheduleIdle ?? defaultScheduleIdle;
    this.identity = options.identity ?? defaultIdentity;
  }

  get pendingCount(): number {
    return this.queue.length + this.spool.pending;
  }

  get droppedCount(): number {
    return (
      this.queueDropped +
      UI_TELEMETRY_DOMAINS.reduce((sum, domain) => sum + this.rate[domain].dropped, 0)
    );
  }

  noteTyping(): void {
    this.typingUntil = this.now() + 1_500;
  }

  get interactionBusy(): boolean {
    return this.busy.scroll || this.busy.ime || this.now() < this.typingUntil;
  }

  setBusy(channel: "scroll" | "ime", active: boolean): void {
    const wasBusy = this.busy.scroll || this.busy.ime;
    this.busy[channel] = active;
    if (wasBusy && !this.interactionBusy && this.queue.length >= this.batchThreshold) {
      this.requestIdleFlush();
    }
  }

  sealAndClear(): Promise<void> {
    this.replacementEpoch ??= this.fence?.advance();
    return this.sealFromPeer();
  }

  sealFromPeer(): Promise<void> {
    this.fence?.end();
    if (this.sealPromise) return this.sealPromise;
    if (this.owner) {
      try { clearDualStorage(`matrix:signal-loss:${this.owner}`, `cowboy:signal-loss:${this.owner}`, safeSessionStorage()); }
      catch (error) { discardSignal("expected_absence", error); }
    }
    this.signedOut = true;
    this.active?.abort();
    this.clear();
    this.stop();
    this.sealPromise = (this.inFlight ?? Promise.resolve()).then(async () => {
      await this.spool.clear(this.replacementEpoch);
      await this.clearSpool?.(this.fence?.epoch, this.replacementEpoch);
    });
    return this.sealPromise;
  }

  private authorityCurrent(): boolean {
    return (
      !this.signedOut &&
      !this.dataset?.signal.aborted &&
      (this.owner === undefined || this.owner === this.principal()) &&
      (this.fence?.current() ?? true)
    );
  }

  private endAuthority(): void {
    this.sealFromPeer().catch((error) => discardSignal("shutdown", error));
  }

  private async bindDataset(): Promise<boolean> {
    if (!this.resolveDataset) return this.authorityCurrent();
    if (this.dataset) return this.authorityCurrent();
    const dataset = await this.resolveDataset();
    if (!dataset) return false;
    if (dataset.signal.aborted || !this.authorityCurrent()) {
      this.endAuthority();
      return false;
    }
    this.dataset = dataset;
    dataset.signal.addEventListener("abort", () => this.endAuthority(), { once: true });
    return this.authorityCurrent();
  }

  clear(): void {
    this.queue.clear();
    this.pendingLoss = {};
    for (const domain of UI_TELEMETRY_DOMAINS) this.breadcrumbs[domain] = [];
    this.cancelIdleFlush?.();
    this.cancelIdleFlush = null;
  }

  private admit(domain: UiTelemetryDomain, code: UiSignalCode): boolean {
    const owner = this.principal();
    if (
      this.signedOut ||
      this.dataset?.signal.aborted ||
      !owner ||
      !VALID_CODES.has(code) ||
      !code.startsWith(`${domain}.`)
    )
      return false;
    if (this.owner !== undefined && this.owner !== owner) {
      // A page lifetime never rebinds to another principal. Seal memory now;
      // its borrowed dataset is cleared by the existing sign-out barrier.
      this.endAuthority();
      return false;
    }
    this.owner = owner;
    return true;
  }

  reconnect(): void {
    this.wakeRetry = true;
    this.requestIdleFlush();
  }

  resumeAuthenticated(verifiedPrincipal?: string): void {
    if (verifiedPrincipal && verifiedPrincipal === this.owner && this.authorityCurrent()) {
      this.authPaused = false;
      this.reconnect();
    }
  }

  recoverSpool(): void {
    this.recover = true;
    this.requestIdleFlush();
  }

  private hasWork(): boolean {
    return this.queue.length > 0 || this.spool.hasWork || Object.keys(this.pendingLoss).length > 0;
  }

  start(): void {
    if (this.intervalId !== null) return;
    this.intervalId = globalThis.setInterval(() => {
      this.restorePagehideLoss();
      if (this.hasWork() || this.wakeRetry || this.recover) this.requestIdleFlush();
    }, this.flushIntervalMs);
  }

  stop(): void {
    if (this.intervalId !== null) {
      globalThis.clearInterval(this.intervalId);
      this.intervalId = null;
    }
    this.cancelIdleFlush?.();
    this.cancelIdleFlush = null;
  }

  /** Record a lightweight in-memory breadcrumb only (never uploaded unless
   *  an anomaly subsequently flushes the breadcrumb ring). */
  breadcrumb(
    domain: UiTelemetryDomain,
    code: UiSignalCode,
    _msg: string,
    fields?: UiTelemetryFields,
    traceId?: string,
  ): void {
    if (!this.admit(domain, code)) return;
    const record: UiTelemetryRecord = {
      ts_ms: this.now(),
      level: "debug",
      code,
      ...(traceId && VALID_TOKEN_RE.test(traceId) ? { trace_id: traceId } : {}),
      msg: SIGNAL_DESCRIPTIONS[code],
      fields: sanitizeFields(code, fields),
    };
    this.pushBreadcrumb(domain, record);
  }

  /** Record an ordinary UI diagnostic event subject to the per-domain rate
   *  budget. Always kept in the local breadcrumb ring too. */
  record(
    domain: UiTelemetryDomain,
    level: UiTelemetryLevel,
    code: UiSignalCode,
    _msg: string,
    fields?: UiTelemetryFields,
    traceId?: string,
  ): void {
    if (!this.admit(domain, code)) return;
    const ts = this.now();
    const sanitized = sanitizeFields(code, fields);
    const record: UiTelemetryRecord = {
      ts_ms: ts,
      level: normalizeLevel(level),
      code,
      ...(traceId && VALID_TOKEN_RE.test(traceId) ? { trace_id: traceId } : {}),
      msg: SIGNAL_DESCRIPTIONS[code],
      fields: sanitized,
    };
    this.pushBreadcrumb(domain, record);

    // Low-severity traffic must not consume the failure lane's admission.
    if (level === "warn" || level === "error") {
      this.enqueue(record);
      return;
    }
    const rate = this.rate[domain];
    if (ts - rate.windowStart >= this.rateWindowMs) {
      const prevDropped = rate.dropped;
      rate.windowStart = ts;
      rate.count = 0;
      rate.dropped = 0;
      if (prevDropped > 0) {
        record.fields.rate_dropped = prevDropped;
      }
    }
    if (rate.count >= this.rateBudget) {
      rate.dropped += 1;
      this.noteLoss("rate_limit", 1);
      return;
    }
    rate.count += 1;
    this.enqueue(record);
  }

  /** Record an anomaly event and flush the domain's recent breadcrumb ring
   *  with a shared `incident` correlation tag so AI can inspect the exact
   *  preceding state transitions. Bypasses the ordinary rate cap (bounded by
   *  the ring buffer). */
  anomaly(
    domain: UiTelemetryDomain,
    code: UiSignalCode,
    _msg: string,
    fields?: UiTelemetryFields,
    traceId?: string,
  ): void {
    if (!this.admit(domain, code)) return;
    const ts = this.now();
    const incident = `inc-${this.bootTag}-${++this.incidentSeq}`;
    const recent = this.breadcrumbs[domain];
    if (recent.length > 0) {
      for (const crumb of recent) {
        // Avoid re-emitting a record already tagged with an earlier incident.
        if (crumb.fields.incident !== undefined) continue;
        this.enqueue({
          ...crumb,
          context_only: true,
          fields: {
            ...crumb.fields,
            incident,
            breadcrumb: true,
          },
        });
      }
      this.breadcrumbs[domain] = [];
    }
    const sanitized = sanitizeFields(code, fields);
    sanitized.incident = incident;
    if (this.queueDropped > 0) {
      sanitized.queue_dropped = this.queueDropped;
    }
    this.enqueue({
      ts_ms: ts,
      level: "warning",
      code,
      ...(traceId && VALID_TOKEN_RE.test(traceId) ? { trace_id: traceId } : {}),
      msg: SIGNAL_DESCRIPTIONS[code],
      fields: sanitized,
    });
  }

  private pushBreadcrumb(domain: UiTelemetryDomain, record: UiTelemetryRecord): void {
    const ring = this.breadcrumbs[domain];
    if (ring.length >= this.breadcrumbLimit) ring.shift();
    ring.push(record);
  }

  private enqueue(record: UiTelemetryRecord): void {
    if (this.queue.push(record)) {
      this.queueDropped++;
      this.noteLoss("overflow", 1);
    }
  }

  private noteLoss(cause: DropCause, count: number): void {
    this.pendingLoss[cause] = (this.pendingLoss[cause] ?? 0) + count;
  }

  requestIdleFlush(): void {
    if (
      this.signedOut ||
      this.inFlight ||
      this.cancelIdleFlush !== null ||
      this.interactionBusy
    ) {
      return;
    }
    this.cancelIdleFlush = this.scheduleIdle(() => {
      this.cancelIdleFlush = null;
      if (this.interactionBusy) return;
      this.flush(false).catch((error) => this.storageFailure(error));
    });
  }

  flush(keepalive = false): Promise<void> {
    if (this.signedOut || !this.principal()) return Promise.resolve();
    if (!this.authorityCurrent()) return this.sealFromPeer();
    if (!keepalive && this.interactionBusy) return Promise.resolve();
    this.owner ??= this.principal();
    if (this.inFlight) return this.inFlight;
    const controller = new AbortController();
    this.active = controller;
    const work = this.persistAndDrain(keepalive, controller.signal)
      .catch((error) => {
        // The spool retained the original immutable batch. Report the bounded
        // fallback cause, not arbitrary IDB/browser exception text.
        this.storageFailure(error);
      })
      .finally(() => {
        this.inFlight = undefined;
        this.active = undefined;
      });
    this.inFlight = work;
    return work;
  }

  private storageFailure(error: unknown): void {
    if (error instanceof SignalSpoolFencedError || !this.authorityCurrent()) {
      this.endAuthority();
      return;
    }
    if (this.storageReported || this.signedOut) return;
    this.storageReported = true;
    this.record("signals", "warn", SignalCodes.SignalsSpoolUnavailable, "spool unavailable", {
      kind:
        error instanceof Error && /^[A-Za-z0-9_.-]{1,64}$/.test(error.name)
          ? error.name
          : "unavailable",
      phase: "persistence",
      ...(error instanceof IdbPersistenceError
        ? { error_code: error.code, native_error_name: error.nativeErrorName }
        : {}),
    });
  }

  private async persistAndDrain(keepalive: boolean, signal: AbortSignal): Promise<void> {
    this.restorePagehideLoss();
    // An explicit first flush may recover a previous page's durable queue.
    if (!this.hasWork() && !this.wakeRetry && this.spool.key) {
      this.recover = false;
      return;
    }
    if (!(await this.bindDataset()) || signal.aborted || (!keepalive && this.interactionBusy)) return;
    if (!this.authorityCurrent()) {
      this.endAuthority();
      return;
    }
    this.recover = false;
    const identity = this.identity();
    const records = this.queue.drain();
    for (const [cause, count] of Object.entries(this.pendingLoss))
      records.push(dropEvent(cause as DropCause, count, this.now()));
    this.pendingLoss = {};
    const outcome = records.length || !this.spool.key
      ? await this.spool.append(records.map((record) => spoolItem(record, identity)))
      : "persistent";
    // Retract the provisional marker as soon as storage commits, before
    // a keepalive upload can hold the pagehide continuation open.
    if (this.pagehidePending) this.accountPagehide();
    if (outcome === "unavailable") this.storageFailure(this.spool.lastFailure);
    else this.storageReported = false;
    if (!this.spool.hasWork) {
      this.wakeRetry = false;
      return;
    }
    if (signal.aborted || !this.authorityCurrent() || !this.online() || this.authPaused) return;
    const run = () => this.drainOne(identity, keepalive, signal);
    const key = this.spool.key;
    if (key && this.withLease) await this.withLease(key, run);
    else await run();
  }

  private async drainOne(
    identity: ReturnType<UiTelemetryClient["identity"]>,
    keepalive: boolean,
    signal: AbortSignal,
  ): Promise<void> {
    const owner = this.owner;
    if (!owner || signal.aborted || !this.authorityCurrent() || (!keepalive && this.interactionBusy)) return;
    const state = await this.spool.update((stored) => {
      prepareSpoolBatch(stored, this.limits, this.now(), identity, owner);
      if (this.wakeRetry && stored.batch) stored.batch.next = 0;
    });
    this.wakeRetry = false;
    const batch = state.batch;
    if (!batch || batch.next > this.now() || signal.aborted || !this.authorityCurrent()) return;
    let outcome: "accepted" | "transient" | "rejected" = "transient";
    try {
      const status = await this.send(
        this.endpoint,
        batch.body,
        keepalive,
        signal,
        this.dataset?.id,
      );
      if (status === 409 && this.dataset) {
        this.endAuthority();
        return;
      }
      if (status === 401 || status === 403) {
        this.authPaused = true;
        return;
      }
      if (status === undefined || (status >= 200 && status < 300)) outcome = "accepted";
      else if (status !== 429 && status >= 400 && status < 500) outcome = "rejected";
    } catch (error) {
      // A network rejection is a transient outcome; its exact batch is kept.
      if (signal.aborted || this.signedOut) return;
      outcome = "transient";
    }
    if (signal.aborted || !this.authorityCurrent()) return;
    await this.spool.update((stored) => settleSpoolBatch(stored, batch.id, outcome, this.now()));
  }

  accountPagehide(): void {
    if (!this.owner || !this.authorityCurrent()) return;
    this.restorePagehideLoss();
    this.pagehidePending = true;
    const lost = this.queue.length + this.spool.memoryLoss();
    // Until the page actually ends, this is a provisional marker, not
    // reported loss. A successful asynchronous write retracts it. Only a
    // later page can account for memory that was never persisted.
    try {
      const k = `matrix:signal-loss:${this.owner}`, lk = `cowboy:signal-loss:${this.owner}`, s = safeSessionStorage();
      if (lost > 0) writeDualStorage(k, String(lost), s); else clearDualStorage(k, lk, s);
    } catch (error) { this.storageFailure(error); }
  }

  restorePagehideLoss(): void {
    const owner = this.principal();
    if (!owner || this.lossRestored || this.pagehidePending) return;
    this.lossRestored = true;
    try {
      const k = `matrix:signal-loss:${owner}`, lk = `cowboy:signal-loss:${owner}`, s = safeSessionStorage();
      const count = Number(readDualStorage(k, lk, s) ?? 0);
      if (Number.isSafeInteger(count) && count > 0) this.noteLoss("memory_unload", count);
      clearDualStorage(k, lk, s);
    } catch (error) { this.storageFailure(error); }
  }
}

const browserFence = createSignalPageFence();
const singleton = new UiTelemetryClient({
  principal: productSyncPrincipal,
  dataset: resolveProductSignalDataset,
  fence: browserFence,
  clearSpool: clearProductSignalSpool,
  openSpool: (expected) => openProductSpool(expected, browserFence),
  withLease: async (key, drain) => {
    await globalThis.navigator.locks.request(key, { ifAvailable: true }, async (lock) => {
      if (lock) await drain();
    });
  },
});
let installed = false;

export function sealUiTelemetry(permanentSignOut = false): Promise<void> {
  return permanentSignOut ? singleton.sealAndClear() : singleton.sealFromPeer();
}

export function installUiTelemetry(): void {
  if (installed || typeof globalThis.window === "undefined") return;
  installed = true;
  installSignalLifecycle(singleton, browserFence);
  const typing = (event: Event) => {
    if (event.isTrusted) singleton.noteTyping();
  };
  document.addEventListener("keydown", typing, { capture: true, passive: true });
  document.addEventListener("beforeinput", typing, { capture: true, passive: true });
  document.addEventListener("compositionupdate", typing, { capture: true, passive: true });
  document.addEventListener("compositionend", typing, { capture: true, passive: true });
}

export function recordClientSignalDrop(
  count: number,
  cause: DropCause,
  channel: "ui" | "otlp",
): void {
  if (count > 0)
    singleton.record("signals", "warn", SignalCodes.SignalsClientDropped, "client signal dropped", {
      count,
      cause,
      channel,
    });
}

export function recoverUiSpool(): void {
  if (installed) singleton.recoverSpool();
}

export function isUiTelemetryBusy(): boolean {
  return singleton.interactionBusy;
}

export function setUiTelemetryBusy(channel: "scroll" | "ime", active: boolean): void {
  singleton.setBusy(channel, active);
}

export function recordUiBreadcrumb(
  domain: UiTelemetryDomain,
  code: UiSignalCode,
  msg: string,
  fields?: UiTelemetryFields,
  traceId?: string,
): void {
  singleton.breadcrumb(domain, code, msg, fields, traceId);
}

export function recordUiEvent(
  domain: UiTelemetryDomain,
  level: UiTelemetryLevel,
  code: UiSignalCode,
  msg: string,
  fields?: UiTelemetryFields,
  traceId?: string,
): void {
  singleton.record(domain, level, code, msg, fields, traceId);
}

export function recordUiAnomaly(
  domain: UiTelemetryDomain,
  code: UiSignalCode,
  msg: string,
  fields?: UiTelemetryFields,
  traceId?: string,
): void {
  singleton.anomaly(domain, code, msg, fields, traceId);
}

export function flushUiTelemetry(keepalive = false): Promise<void> {
  return singleton.flush(keepalive);
}
