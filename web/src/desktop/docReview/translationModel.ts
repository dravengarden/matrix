import type {
  TranslationBlock,
  TranslationResponse,
  TranslationResult,
} from "../../api/docTranslationApi";
import type { DocumentBlock } from "./blockSegmenter";
import { estimatedTokens } from "./blockSegmenter";

export type TranslationState = { status: "pending" } | TranslationResult;
export type TranslationResults = ReadonlyMap<string, TranslationResult>;

export interface TranslationUnit extends TranslationBlock {
  rowIndex: number;
  /** A logical table row has a smaller viewport priority than its whole table. */
  tableRow?: number;
}
export type VisibleTranslationRows = readonly number[];
export type VisibleTableRows = ReadonlySet<string>;
export const tableRowKey = (block: number, row: number) => `${block}:${row}`;
export const cellId = (block: number, row: number, cell: number) => `b${block}:${row}:${cell}`;
export const blockId = (block: number) => `b${block}`;

export function translationUnits(blocks: readonly DocumentBlock[]): TranslationUnit[] {
  return blocks.flatMap((block) => {
    if (!block.translatable) return [];
    if (block.table) {
      return block.table.flatMap((row, r) =>
        row.cells.flatMap((cell, c) =>
          cell.translatable
            ? [
                {
                  id: cellId(block.index, r, c),
                  block_hash: cell.blockHash,
                  en_markdown: cell.enMarkdown,
                  rowIndex: block.index,
                  tableRow: r,
                },
              ]
            : [],
        ),
      );
    }
    return [
      {
        id: blockId(block.index),
        block_hash: block.blockHash,
        en_markdown: block.enMarkdown,
        rowIndex: block.index,
      },
    ];
  });
}

export function blockTranslation(results: TranslationResults, id: string): TranslationState {
  return results.get(id) ?? { status: "pending" };
}

export function allVerified(
  units: readonly TranslationUnit[],
  results: TranslationResults,
): boolean {
  return units.every((unit) => results.get(unit.id)?.status === "verified");
}

export function blockTranslatedQuote(
  block: DocumentBlock,
  results: TranslationResults,
): string | undefined {
  // A note may only quote text that passed verification.
  const verified = (id: string) => {
    const result = results.get(id);
    return result?.status === "verified" ? result.translated_md : undefined;
  };
  if (!block.table) return verified(blockId(block.index));
  const rows = block.table.map((row, r) =>
    row.cells.map((cell, c) => verified(cellId(block.index, r, c)) ?? cell.enMarkdown).join(" | "),
  );
  const anyTranslated = block.table.some((row, r) =>
    row.cells.some((_cell, c) => Boolean(verified(cellId(block.index, r, c)))),
  );
  return anyTranslated ? rows.join("\n") : undefined;
}

export interface TranslationView {
  results: TranslationResults;
  degradedReason: string | null;
  /** The server's message for the degraded reason, when it sent one. */
  degradedMessage: string | null;
  providerModel: string | null;
}

/** The next results to show. A row that may not change now (it holds the
 * selection, or would move text while the reader scrolls) keeps what it shows;
 * `held` asks for another pass once the reader settles. */
export function admitResults(
  units: readonly TranslationUnit[],
  shown: TranslationResults,
  next: TranslationResults,
  mayChange: (rowIndex: number) => boolean,
): { results: TranslationResults; changed: boolean; held: boolean } {
  const results = new Map<string, TranslationResult>();
  const rows = new Map<number, boolean>();
  let changed = false;
  let held = false;
  for (const unit of units) {
    const before = shown.get(unit.id);
    const after = next.get(unit.id);
    let show = after;
    if (before !== after) {
      let free = rows.get(unit.rowIndex);
      if (free === undefined) rows.set(unit.rowIndex, (free = mayChange(unit.rowIndex)));
      if (free) changed = true;
      else {
        held = true;
        show = before;
      }
    }
    if (show) results.set(unit.id, show);
  }
  return { results: changed ? results : shown, changed, held };
}

/** Units in requests a cache-only lookup accepts. */
export function lookupPages(units: readonly TranslationUnit[]): TranslationUnit[][] {
  const pages: TranslationUnit[][] = [];
  let bytes = Number.POSITIVE_INFINITY;
  for (const unit of units) {
    // Tokens are bytes / 3; the rest is the unit's JSON envelope and escapes.
    const size = estimatedTokens(unit.en_markdown) * 3.3 + 160;
    const page = pages.at(-1);
    if (!page || page.length >= 512 || bytes + size > 200_000) {
      pages.push([unit]);
      bytes = size;
    } else {
      page.push(unit);
      bytes += size;
    }
  }
  return pages;
}

/** The first answer should come soon; later ones may carry more. */
const FIRST_BATCH_TOKENS = 400;
const BATCH_TOKENS = 900;
const BATCH_UNITS = 32;
/** Longer documents translate only around the reader. */
const WHOLE_DOCUMENT_TOKENS = 27_000;
/** A slow cache must not hold back the first batch. */
const LOOKUP_PATIENCE_MS = 1_500;

const failed = (unit: TranslationUnit, reason: string, code?: string): TranslationResult => ({
  id: unit.id,
  block_hash: unit.block_hash,
  status: "failed",
  unverified_reason: reason,
  ...(code ? { failure_code: code } : {}),
});

const wireBlock = ({
  rowIndex: _row,
  tableRow: _tableRow,
  ...block
}: TranslationUnit): TranslationBlock => block;

function verifiedResponse(
  unit: TranslationUnit,
  result: TranslationResult | undefined,
): TranslationResult {
  if (
    !result ||
    result.block_hash !== unit.block_hash ||
    (result.status === "verified" && !result.translated_md?.trim())
  ) {
    return failed(unit, "Missing or mismatched translation");
  }
  return result;
}

/** One active batch per reader. Cached translations of the whole document come
 * first, then the viewport in priority order, then the rest of an ordinary
 * document. Scrolling replaces the queue; dispatched work is never aborted,
 * even when dispose() drops its UI owner. */
export class TranslationQueue {
  private results = new Map<string, TranslationResult>();
  private queued: TranslationUnit[] = [];
  private inFlight: TranslationUnit[] = [];
  private retries = new Set<string>();
  private visible: VisibleTranslationRows = [];
  private tableRows: VisibleTableRows | undefined;
  private enabled = false;
  private disposed = false;
  private degradedReason: string | null = null;
  private degradedMessage: string | null = null;
  private providerModel: string | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private patience: ReturnType<typeof setTimeout> | undefined;
  private lookupState: "new" | "first" | "rest" | "done" = "new";
  private dispatched = 0;
  /** A batch that failed as a whole stops unattended work, not the viewport. */
  private unattended: boolean;
  constructor(
    private readonly units: readonly TranslationUnit[],
    private readonly dispatch: (
      blocks: readonly TranslationBlock[],
      targetLang?: string,
      retry?: string,
    ) => Promise<TranslationResponse>,
    private readonly publish: (view: TranslationView) => void,
    private readonly lookup?: (blocks: readonly TranslationBlock[]) => Promise<TranslationResponse>,
    private readonly onLookupFailure?: (error: unknown) => void,
  ) {
    this.unattended =
      units.reduce((sum, unit) => sum + estimatedTokens(unit.en_markdown), 0) <=
      WHOLE_DOCUMENT_TOKENS;
  }

  /** Every cached translation of the document, the viewport's first. Rejects
   * when a page fails; the pages before it stay shown. */
  private async loadCached() {
    const lookup = this.lookup;
    if (!lookup) {
      this.lookupState = "done";
      return;
    }
    this.lookupState = "first";
    this.patience = setTimeout(() => this.lookupAdvanced("rest"), LOOKUP_PATIENCE_MS);
    const wanted = new Set(this.visible);
    const pages = lookupPages([
      ...this.units.filter((unit) => wanted.has(unit.rowIndex)),
      ...this.units.filter((unit) => !wanted.has(unit.rowIndex)),
    ]);
    for (const page of pages) {
      const reply = await lookup(page.map(wireBlock));
      if (this.disposed) return;
      const byId = new Map(reply.results.map((result) => [result.id, result]));
      let found = false;
      for (const unit of page) {
        const hit = byId.get(unit.id);
        if (hit?.status !== "verified" || this.results.has(unit.id)) continue;
        const result = verifiedResponse(unit, hit);
        if (result.status !== "verified") continue;
        this.results.set(unit.id, result);
        found = true;
      }
      if (found) {
        this.providerModel ??= reply.provider_model;
        this.emit();
      }
      this.lookupAdvanced("rest");
    }
    this.lookupAdvanced("done");
  }

  /** Cached text is an improvement, never a condition: after a failed lookup
   * the queue translates as usual, and the owner records the failure. */
  private lookupFailed(error: unknown) {
    if (this.disposed) return;
    this.onLookupFailure?.(error);
    this.lookupAdvanced("done");
  }

  private lookupAdvanced(state: "rest" | "done") {
    if (this.patience !== undefined) clearTimeout(this.patience);
    this.patience = undefined;
    if (this.disposed || this.lookupState === "done") return;
    this.lookupState = state;
    this.update(this.visible, this.enabled, this.tableRows);
  }

  private emit() {
    if (!this.disposed)
      this.publish({
        results: new Map(this.results),
        degradedReason: this.degradedReason,
        degradedMessage: this.degradedMessage,
        providerModel: this.providerModel,
      });
  }

  update(
    visible: VisibleTranslationRows,
    enabled: boolean,
    tableRows?: VisibleTableRows,
    _onScreen?: number,
  ) {
    this.visible = visible;
    this.tableRows = tableRows;
    this.enabled = enabled;
    if (!enabled) this.retries.clear();
    // A hidden reader reports no rows: it neither looks up nor translates.
    if (enabled && visible.length && this.lookupState === "new")
      this.loadCached().catch((error: unknown) => this.lookupFailed(error));
    // Callers list rows by priority, not by position.
    const wanted = new Map(visible.map((row, priority) => [row, priority]));
    const inFlight = new Set(this.inFlight.map((unit) => unit.id));
    this.queued =
      enabled && !this.degradedReason
        ? this.units.filter(
            (unit) =>
              (this.retries.has(unit.id) ||
                (wanted.has(unit.rowIndex) &&
                  (unit.tableRow === undefined ||
                    tableRows === undefined ||
                    tableRows.has(tableRowKey(unit.rowIndex, unit.tableRow))))) &&
              !this.results.has(unit.id) &&
              !inFlight.has(unit.id),
          )
        : [];
    const priority = (unit: TranslationUnit) =>
      this.retries.has(unit.id) ? -1 : (wanted.get(unit.rowIndex) ?? visible.length);
    this.queued.sort((a, b) => priority(a) - priority(b));
    if (
      enabled &&
      visible.length > 0 &&
      !this.queued.length &&
      !this.degradedReason &&
      this.unattended &&
      this.lookupState === "done"
    )
      this.queued = this.units.filter(
        (unit) => !this.results.has(unit.id) && !inFlight.has(unit.id),
      );
    this.schedule();
  }

  retry(index: number) {
    if (!this.enabled || this.disposed) return;
    this.degradedReason = null;
    this.degradedMessage = null;
    const active = new Set(this.inFlight.map((unit) => unit.id));
    const selected = this.units.filter((unit) => unit.rowIndex === index && !active.has(unit.id));
    for (const unit of selected) {
      this.results.delete(unit.id);
      this.retries.add(unit.id);
    }
    this.update([index, ...this.visible], true, this.tableRows);
    // Explicit retry takes priority over the viewport.
    const ids = new Set(selected.map((unit) => unit.id));
    this.queued = [...selected, ...this.queued.filter((unit) => !ids.has(unit.id))];
    this.emit();
    this.schedule();
  }

  private schedule() {
    if (this.timer !== undefined) clearTimeout(this.timer);
    this.timer = undefined;
    if (this.disposed || this.inFlight.length || !this.queued.length || !this.enabled) return;
    if (this.lookupState === "first") return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.pump();
    }, 40);
  }

  private takeBatch() {
    const batch: TranslationUnit[] = [];
    let tokens = 0;
    const limit = this.dispatched++ ? BATCH_TOKENS : FIRST_BATCH_TOKENS;
    for (const unit of this.queued) {
      // A retry authorizes only the selected rows, never viewport neighbours.
      if (batch.length && this.retries.has(unit.id) !== this.retries.has(batch[0]!.id)) break;
      const size = Math.max(1, estimatedTokens(unit.en_markdown));
      if (batch.length && (tokens + size > limit || batch.length >= BATCH_UNITS)) break;
      batch.push(unit);
      tokens += size;
    }
    this.queued.splice(0, batch.length);
    return batch;
  }

  private async pump() {
    if (this.disposed || this.inFlight.length || !this.enabled || this.degradedReason) return;
    const batch = this.takeBatch();
    if (!batch.length) return;
    this.inFlight = batch;
    const retry = this.retries.has(batch[0]!.id);
    for (const unit of batch) this.retries.delete(unit.id);
    try {
      const reply = await this.dispatch(
        batch.map(wireBlock),
        undefined,
        retry ? crypto.randomUUID() : undefined,
      );
      if (this.disposed) return;
      this.providerModel = reply.provider_model;
      this.degradedReason = reply.degraded_reason || null;
      this.degradedMessage = (this.degradedReason && reply.degraded_message) || null;
      const byId = new Map(reply.results.map((result) => [result.id, result]));
      for (const unit of batch)
        this.results.set(unit.id, verifiedResponse(unit, byId.get(unit.id)));
      if (batch.every((unit) => this.results.get(unit.id)?.status === "failed"))
        this.unattended = false;
    } catch (error) {
      if (this.disposed) return;
      this.unattended = false;
      const reason = error instanceof Error ? error.message : String(error);
      for (const unit of batch) this.results.set(unit.id, failed(unit, reason, "http"));
    } finally {
      this.inFlight = [];
      if (!this.disposed) {
        this.emit();
        this.update(this.visible, this.enabled, this.tableRows);
      }
    }
  }

  dispose() {
    this.disposed = true;
    this.queued = [];
    if (this.timer !== undefined) clearTimeout(this.timer);
    if (this.patience !== undefined) clearTimeout(this.patience);
    // In-flight HTTP work is intentionally left alone.
  }
}

/** The reader notice of a degraded route; the server's message (which names
 * the account) wins over the generic text of its closed code. */
export function translationDegradedMessage(reason: string, message?: string | null): string {
  if (message) return message.endsWith(".") ? message : `${message}.`;
  switch (reason) {
    case "sign_in_required":
      return "The Codex translation account must sign in again.";
    case "account_unavailable":
      return "The translation account is unavailable; choose a Codex account in Settings.";
    case "machine_update_required":
      return "No Machine can translate yet; update the Machine and its Codex Plugin.";
    case "machine_unavailable":
      return "The translation Machine is offline.";
    case "machine_not_allowed":
      return "Host policy does not allow Codex on the translation Machine.";
    case "missing_api_key":
      return "No API key configured for the translation provider.";
    case "invalid_api_key":
      return "The translation provider rejected its API key.";
    case "translator_sign_in_required":
      return "The document translator must sign in to its model provider again.";
    case "translator_quota_exceeded":
      return "The document translator's provider quota is used up.";
    case "translator_unavailable":
      return "The document translator cannot reach its model provider; it will try again.";
    case "translator_offline":
      return "The document translator is offline; reconnecting.";
    case "translator_refused":
      return "The document translator refused this document.";
    case "daily_budget_exceeded":
      return "Daily document translation token budget reached.";
    default:
      return reason;
  }
}

/** The short reason shown beside a failed block: the server's reason (which
 * names the account where it applies), else the closed code's text. */
export function translationFailureReason(result: TranslationResult): string {
  const reason = result.unverified_reason?.trim();
  if (reason) return reason.replace(/\.$/, "");
  const code = result.failure_code;
  if (code && code !== "upstream" && code !== "http") {
    return translationDegradedMessage(code).replace(/\.$/, "");
  }
  return "no reason reported";
}
