import type { TranslationResult } from "../../api/docTranslationApi";
import { type ReaderStatus, type Row, TranslationReader } from "../../vendor/targum/client";
import { assembleRange } from "../../vendor/targum/compose";
import { type DocumentBlock, estimatedTokens } from "./blockSegmenter";
import {
  blockId,
  cellId,
  tableRowKey,
  type TranslationView,
  type VisibleTableRows,
  type VisibleTranslationRows,
} from "./translationModel";

/** The document as Targum names it. Its text must be what `blocks` came from. */
export interface TranslatedDocument {
  library: string;
  path: string;
  text: string;
  frontmatter: boolean;
}

/** A translatable part of the reader: a block or a table cell. Targum cuts
 * documents finer, so a part can hold several of its units. */
export interface Part {
  id: string;
  block_hash: string;
  rowIndex: number;
  tableRow?: number;
  from: number;
  to: number;
  units: number[];
  /** A unit crosses the edge of the part, so it cannot be put together. */
  split: boolean;
}

type SourceRange = { from: number; to: number };

export function partsOf(blocks: readonly DocumentBlock[]): Part[] {
  return blocks.flatMap((block): Part[] => {
    if (!block.translatable) return [];
    const part = (id: string, source: { from: number; enMarkdown: string; blockHash: string }) => ({
      id,
      block_hash: source.blockHash,
      rowIndex: block.index,
      from: source.from,
      to: source.from + source.enMarkdown.length,
      units: [],
      split: false,
    });
    if (!block.table) return [part(blockId(block.index), block)];
    return block.table.flatMap((row, r) =>
      row.cells.flatMap((cell, c) =>
        cell.translatable ? [{ ...part(cellId(block.index, r, c), cell), tableRow: r }] : [],
      ),
    );
  });
}

/** Both lists are in document order. */
export function assignUnits(parts: readonly Part[], units: readonly SourceRange[]): Part[] {
  let at = 0;
  return parts.map((part) => {
    while (at < units.length && units[at]!.to <= part.from) at++;
    const inside: number[] = [];
    let split = false;
    for (let i = at; i < units.length && units[i]!.from < part.to; i++) {
      if (units[i]!.from >= part.from && units[i]!.to <= part.to) inside.push(i);
      else split = true;
    }
    return { ...part, units: inside, split };
  });
}

/** What the reader shows for a part, or undefined while nothing is known. */
export function partResult(
  part: Part,
  source: string,
  units: readonly (SourceRange & { linePrefix: string; index: number })[],
  row: (index: number) => Row,
): TranslationResult | undefined {
  const base = { id: part.id, block_hash: part.block_hash };
  if (part.split)
    return {
      ...base,
      status: "failed",
      unverified_reason: "This block is divided differently by the translator",
      failure_code: "split",
    };
  const rows = part.units.map((index) => ({ index, ...row(index) }));
  const failure = rows.find(({ view }) => view === "failed");
  if (failure)
    return {
      ...base,
      status: "failed",
      unverified_reason: failure.reason ?? "Translation failed",
      failure_code: "upstream",
    };
  const text = new Map(rows.map(({ index, text }) => [index, text]));
  const whole = () =>
    assembleRange(
      source,
      part.from,
      part.to,
      part.units.map((index) => units[index]!),
      (unit) => text.get(unit.index),
    );
  const unverified = rows.find(({ view }) => view === "unverified");
  if (unverified)
    return {
      ...base,
      status: "unverified",
      translated_md: whole(),
      ...(unverified.reason ? { unverified_reason: unverified.reason } : {}),
    };
  // Without units there is nothing to translate, and the source stands.
  if (rows.every(({ view }) => view === "current"))
    return { ...base, status: "verified", translated_md: whole() };
  if (rows.some(({ view }) => view === "provisional"))
    return {
      ...base,
      status: "draft",
      translated_md: rows.flatMap(({ text }) => text ?? []).join("\n\n"),
    };
  if (rows.some(({ view }) => view === "updating"))
    return { ...base, status: "updating", translated_md: whole() };
  return undefined;
}

const DEGRADED: Record<NonNullable<ReaderStatus["degraded"]>, string> = {
  authentication: "translator_sign_in_required",
  quota: "translator_quota_exceeded",
  budget: "daily_budget_exceeded",
  unavailable: "translator_unavailable",
};
/** Longer documents translate only around the reader. */
const WHOLE_DOCUMENT_TOKENS = 27_000;
/** A short loss of the connection is repaired without a notice. */
const OFFLINE_NOTICE_MS = 5_000;

export interface TargumOptions {
  fetch: typeof fetch;
  schedule?: (run: () => void) => void;
  url?: string;
  offlineNoticeMs?: number;
  /** The document was refused for good; perhaps the translator is gone. */
  onRefused?: () => void;
}

/** The reader's connection to Targum, with the interface of TranslationQueue. */
export class TargumQueue {
  private readonly reader: TranslationReader;
  private readonly parts: readonly Part[];
  private assigned: Part[] = [];
  private byUnit: number[][] = [];
  private readonly results = new Map<string, TranslationResult>();
  private open = false;
  private disposed = false;
  private offline: ReturnType<typeof setTimeout> | undefined;
  private lost = false;
  private visible: VisibleTranslationRows = [];
  private onScreen = 0;
  private tableRows: VisibleTableRows | undefined;

  constructor(
    private readonly document: TranslatedDocument,
    blocks: readonly DocumentBlock[],
    private readonly publish: (view: TranslationView) => void,
    private readonly options: TargumOptions,
  ) {
    this.parts = partsOf(blocks);
    this.reader = new TranslationReader({
      url: options.url ?? "/api/doc-translation/documents",
      fetch: options.fetch,
      ...(options.schedule ? { schedule: options.schedule } : {}),
      onUnits: () => this.planned(),
      onRows: (rows) => this.changed(rows),
      onStatus: () => this.statusChanged(),
    });
  }

  update(
    visible: VisibleTranslationRows,
    enabled: boolean,
    tableRows?: VisibleTableRows,
    onScreen = visible.length,
  ) {
    if (this.disposed) return;
    this.visible = visible;
    this.tableRows = tableRows;
    this.onScreen = onScreen;
    if (!enabled) {
      // The results stay, for when the reader switches back.
      if (this.open) this.reader.close();
      this.open = false;
      return;
    }
    if (this.open) this.reader.focus(this.focus());
    else if (visible.length) this.start();
  }

  retry(index: number) {
    if (this.disposed || !this.open) return;
    // Refusal ends the connection, so only opening again can help.
    if (this.reader.status.connection === "refused") return this.start();
    const units = this.assigned.flatMap((part) => (part.rowIndex === index ? part.units : []));
    // Opening again either resumes or shows why the service cannot be asked.
    const reopen = () => {
      if (!this.disposed && this.open) this.start();
    };
    this.reader.retranslate(units).then((accepted) => {
      if (!accepted) reopen();
    }, reopen);
  }

  dispose() {
    this.disposed = true;
    clearTimeout(this.offline);
    this.reader.close();
  }

  private start() {
    this.open = true;
    const { text, ...document } = this.document;
    this.reader.open(
      {
        ...document,
        source: text,
        lineage: "reader",
        revision: Date.now(),
        mode: estimatedTokens(text) <= WHOLE_DOCUMENT_TOKENS ? "progressive" : "lazy",
      },
      this.focus(),
    );
  }

  /** Before the plan is known this is empty: the plan's arrival focuses. */
  private focus() {
    const rank = new Map(this.visible.map((row, i) => [row, i]));
    const wanted = this.assigned
      .filter(
        ({ rowIndex, tableRow }) =>
          rank.has(rowIndex) &&
          (tableRow === undefined ||
            this.tableRows?.has(tableRowKey(rowIndex, tableRow)) !== false),
      )
      .toSorted((a, b) => rank.get(a.rowIndex)! - rank.get(b.rowIndex)!);
    const unitsOf = (parts: readonly Part[]) => parts.flatMap(({ units }) => units);
    return {
      visible: unitsOf(wanted.filter(({ rowIndex }) => rank.get(rowIndex)! < this.onScreen)),
      nearby: unitsOf(wanted.filter(({ rowIndex }) => rank.get(rowIndex)! >= this.onScreen)),
    };
  }

  private planned() {
    this.assigned = assignUnits(this.parts, this.reader.units);
    this.byUnit = this.reader.units.map(() => []);
    this.assigned.forEach(({ units }, part) => {
      for (const unit of units) this.byUnit[unit]!.push(part);
    });
    for (const part of this.assigned) this.refresh(part);
    this.emit();
    this.reader.focus(this.focus());
  }

  private changed(rows: readonly number[]) {
    const parts = new Set(rows.flatMap((row) => this.byUnit[row] ?? []));
    for (const part of parts) this.refresh(this.assigned[part]!);
    this.emit();
  }

  private refresh(part: Part) {
    const { units } = this.reader;
    const next = partResult(part, this.document.text, units, (i) => this.reader.row(i));
    if (next) this.results.set(part.id, next);
    else this.results.delete(part.id);
  }

  private statusChanged() {
    if (this.disposed) return;
    const { connection } = this.reader.status;
    if (connection === "offline")
      this.offline ??= setTimeout(() => {
        this.lost = true;
        this.emit();
      }, this.options.offlineNoticeMs ?? OFFLINE_NOTICE_MS);
    else if (connection !== "connecting") {
      clearTimeout(this.offline);
      this.offline = undefined;
      this.lost = false;
    }
    this.emit();
    if (connection === "refused") this.options.onRefused?.();
  }

  private emit() {
    if (this.disposed) return;
    const { connection, degraded } = this.reader.status;
    this.publish({
      results: new Map(this.results),
      degradedReason:
        connection === "refused"
          ? "translator_refused"
          : degraded
            ? DEGRADED[degraded]
            : this.lost
              ? "translator_offline"
              : null,
      degradedMessage: null,
      providerModel: null,
    });
  }
}
