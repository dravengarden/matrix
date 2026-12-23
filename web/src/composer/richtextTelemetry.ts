// Fine-grained, zero-reflow RichText composer diagnostics routed into the
// async UI log pipeline (`uiTelemetry.ts`).
//
// Invariants:
// - Never reads `getBoundingClientRect()` or `getComputedStyle()` inside input
//   or CM6 `update()` hot paths (zero forced layout / zero IME disruption).
// - Never logs document text, pasted text, selection text, or attachment names.
// - Calls `setUiTelemetryBusy("ime", true/false)` during composition so
//   background uploads never compete with active IME typing.

import { type EditorView, ViewPlugin, type ViewUpdate } from "@codemirror/view";
import { cursorMissingExtension } from "./cursorMissingTelemetry";
import { Transaction } from "@codemirror/state";
import { imageTokensInText } from "../attachments.ts";
import {
  recordUiAnomaly,
  recordUiBreadcrumb,
  recordUiEvent,
  round1,
  sanitizeUiTraceId,
  setUiTelemetryBusy,
} from "../uiTelemetry.ts";

export type RichTextSurface = "desktop" | "mobile" | "tablet";
export type RichTextHost = "cm6" | "textarea";

export interface MdliveRebuildSample {
  reason: "init" | "doc" | "selection" | "focus" | "unfreeze" | "composing_end" | "tree_grew";
  durationMs: number;
  docLines: number;
  docLength: number;
  decoCount: number;
  activeLines: number;
  composingDeferred?: boolean;
  errorName?: string;
}

const MDLIVE_SLOW_MS = 8;
const MDLIVE_ANOMALY_MS = 16;
const CM6_SLOW_UPDATE_MS = 16;
const IME_STUCK_MS = 15_000;
const ROLLUP_INTERVAL_MS = 30_000;

export function reportRichTextHostSwap(detail: {
  traceId?: string | undefined;
  surface: RichTextSurface;
  from: RichTextHost;
  to: RichTextHost;
  reason: "image_token" | "live_preview_markup" | "plain_prose";
  imeHeld: boolean;
  hadFocus: boolean;
  hasFocusAfter: boolean;
  pastePromotion: boolean;
  caretBefore: number | null;
  caretAfter: number | null;
  docLen: number;
  swapDelayMs?: number | undefined;
}): void {
  const fields = {
    surface: detail.surface,
    from: detail.from,
    to: detail.to,
    reason: detail.reason,
    ime_held: detail.imeHeld,
    had_focus: detail.hadFocus,
    has_focus_after: detail.hasFocusAfter,
    paste_promotion: detail.pastePromotion,
    caret_before: detail.caretBefore,
    caret_after: detail.caretAfter,
    doc_len: detail.docLen,
    ...(detail.swapDelayMs !== undefined ? { swap_delay_ms: Math.round(detail.swapDelayMs) } : {}),
  };
  const caretLostToZero = detail.docLen > 0 &&
    detail.caretBefore !== null && detail.caretBefore > 0 &&
    detail.caretAfter === 0;
  const focusLost = detail.hadFocus && !detail.hasFocusAfter;
  if (caretLostToZero) {
    recordUiAnomaly(
      "richtext",
      "richtext.anomaly.caret_zero_after_swap",
      "Caret unexpectedly reset to 0 after host editor swap",
      fields,
      detail.traceId,
    );
  } else if (focusLost) {
    recordUiAnomaly(
      "richtext",
      "richtext.anomaly.focus_lost_after_swap",
      "Editor lost focus across host editor swap",
      fields,
      detail.traceId,
    );
  } else {
    recordUiEvent(
      "richtext",
      "info",
      "richtext.host_swap",
      `Composer editor swapped ${detail.from} -> ${detail.to}`,
      fields,
      detail.traceId,
    );
  }
}

export function recordPlatformEditorSwap(params: {
  id: string;
  surface: RichTextSurface;
  promoted: boolean;
  text: string;
  imeHeld: boolean;
  hadFocus: boolean;
  hasFocusAfter: boolean;
  pastePromotion: boolean;
  caretBefore: number | null;
  caretAfter: number | null;
  swapDelayMs?: number | undefined;
}): void {
  const reason = params.promoted
    ? (imageTokensInText(params.text).length > 0
      ? "image_token"
      : "live_preview_markup")
    : "plain_prose";
  reportRichTextHostSwap({
    traceId: sanitizeUiTraceId("ed", params.id),
    surface: params.surface,
    from: params.promoted ? "textarea" : "cm6",
    to: params.promoted ? "cm6" : "textarea",
    reason,
    imeHeld: params.imeHeld,
    hadFocus: params.hadFocus,
    hasFocusAfter: params.hasFocusAfter,
    pastePromotion: params.pastePromotion,
    caretBefore: params.caretBefore,
    caretAfter: params.caretAfter,
    docLen: params.text.length,
    swapDelayMs: params.swapDelayMs,
  });
}


export function reportRichTextSourceModeToggle(enabled: boolean): void {
  recordUiEvent(
    "richtext",
    "info",
    "richtext.mode.source",
    enabled ? "Composer switched to Source mode" : "Composer switched to Live Preview",
    { source_mode: enabled },
  );
}

export function reportRichTextCommand(detail: {
  traceId?: string | undefined;
  surface: RichTextSurface;
  command: string;
  docLenBefore: number;
  docLenAfter: number;
  headBefore: number;
  headAfter: number;
  linesBefore: number;
  linesAfter: number;
  composing?: boolean;
}): void {
  recordUiEvent(
    "richtext",
    "debug",
    "richtext.command",
    `RichText command: ${detail.command}`,
    {
      surface: detail.surface,
      command: detail.command,
      doc_len_before: detail.docLenBefore,
      doc_len_after: detail.docLenAfter,
      doc_delta: detail.docLenAfter - detail.docLenBefore,
      head_before: detail.headBefore,
      head_after: detail.headAfter,
      lines_before: detail.linesBefore,
      lines_after: detail.linesAfter,
      composing: detail.composing ?? false,
    },
    detail.traceId,
  );
}


export function reportRichTextPaste(detail: {
  traceId?: string | undefined;
  surface: RichTextSurface;
  kind: "html_markdown" | "url_link" | "images" | "text" | "native_deferred" | "empty_fallback";
  insertedLen: number;
  fileCount?: number;
  deferredByIme?: boolean;
  headBefore: number;
  headAfter: number;
  docLenAfter: number;
}): void {
  const fields = {
    surface: detail.surface,
    kind: detail.kind,
    inserted_len: detail.insertedLen,
    file_count: detail.fileCount ?? 0,
    deferred_by_ime: detail.deferredByIme ?? false,
    head_before: detail.headBefore,
    head_after: detail.headAfter,
    doc_len_after: detail.docLenAfter,
  };
  if (detail.insertedLen > 0 && detail.headAfter === 0 && detail.docLenAfter > 0) {
    recordUiAnomaly(
      "richtext",
      "richtext.anomaly.caret_zero_after_paste",
      "Caret unexpectedly reset to 0 after paste",
      fields,
      detail.traceId,
    );
  } else {
    recordUiEvent(
      "richtext",
      "info",
      "richtext.paste",
      `RichText paste (${detail.kind})`,
      fields,
      detail.traceId,
    );
  }
}

export function reportRichTextRemoteSync(detail: {
  traceId?: string | undefined;
  surface: RichTextSurface;
  outcome: "applied" | "deferred_ime" | "noop";
  docLenBefore: number;
  docLenAfter: number;
  headBefore: number;
  headAfter: number;
}): void {
  if (detail.outcome === "noop") return;
  recordUiEvent(
    "richtext",
    detail.outcome === "deferred_ime" ? "debug" : "info",
    "richtext.remote_sync",
    `Remote text sync ${detail.outcome}`,
    {
      surface: detail.surface,
      outcome: detail.outcome,
      doc_len_before: detail.docLenBefore,
      doc_len_after: detail.docLenAfter,
      head_before: detail.headBefore,
      head_after: detail.headAfter,
    },
    detail.traceId,
  );
}

export function reportRichTextCaretRepair(detail: {
  traceId?: string | undefined;
  trigger: string;
  stateLine: number;
  documentLines: number;
  previousLineIsImage: boolean;
  repaired: boolean;
}): void {
  recordUiAnomaly(
    "richtext",
    "richtext.anomaly.caret_repair",
    "Mobile empty-line caret repair triggered",
    {
      trigger: detail.trigger,
      state_line: detail.stateLine,
      document_lines: detail.documentLines,
      previous_line_is_image: detail.previousLineIsImage,
      repaired: detail.repaired,
    },
    detail.traceId,
  );
}

export function reportRichTextVimMode(detail: {
  traceId?: string | undefined;
  mode: string;
  subMode?: string | undefined;
}): void {
  recordUiEvent(
    "richtext",
    "debug",
    "richtext.vim.mode",
    `Vim mode: ${detail.mode}`,
    {
      mode: detail.mode,
      sub_mode: detail.subMode ?? "",
    },
    detail.traceId,
  );
}

/** Aggregates fast mdlive rebuilds into periodic summaries while immediately
 *  reporting slow rebuilds (>8ms), frame drops (>16ms), and errors. */
export class MdliveRebuildTracker {
  private rebuildCount = 0;
  private composingDeferCount = 0;
  private treeGrewCount = 0;
  private unfreezeCount = 0;
  private maxMs = 0;
  private totalMs = 0;
  private lastLines = 0;
  private lastDecos = 0;
  private windowStartMs: number;

  constructor(
    private readonly surface: RichTextSurface,
    private readonly traceId?: string,
    private readonly now: () => number = () => Date.now(),
  ) {
    this.windowStartMs = this.now();
  }

  record(sample: MdliveRebuildSample): void {
    const t = this.now();
    this.lastLines = sample.docLines;
    this.lastDecos = sample.decoCount;

    if (sample.composingDeferred) {
      this.composingDeferCount += 1;
      recordUiBreadcrumb(
        "richtext",
        "richtext.mdlive.composing_defer",
        "mdlive decoration rebuild deferred during IME composition",
        { surface: this.surface, doc_lines: sample.docLines, doc_len: sample.docLength },
        this.traceId,
      );
      return;
    }

    if (sample.errorName) {
      recordUiAnomaly(
        "richtext",
        "richtext.anomaly.mdlive_error",
        "mdlive decoration rebuild threw an error",
        {
          surface: this.surface,
          reason: sample.reason,
          error_name: sample.errorName,
          doc_lines: sample.docLines,
          doc_len: sample.docLength,
        },
        this.traceId,
      );
      return;
    }

    this.rebuildCount += 1;
    this.totalMs += sample.durationMs;
    if (sample.durationMs > this.maxMs) this.maxMs = sample.durationMs;
    if (sample.reason === "tree_grew") this.treeGrewCount += 1;
    if (sample.reason === "unfreeze") this.unfreezeCount += 1;

    const fields = {
      surface: this.surface,
      reason: sample.reason,
      duration_ms: round1(sample.durationMs),
      doc_lines: sample.docLines,
      doc_len: sample.docLength,
      deco_count: sample.decoCount,
      active_lines: sample.activeLines,
    };

    if (sample.durationMs >= MDLIVE_ANOMALY_MS) {
      recordUiAnomaly(
        "richtext",
        "richtext.anomaly.mdlive_slow",
        "mdlive decoration rebuild exceeded frame budget",
        fields,
        this.traceId,
      );
    } else if (
      sample.durationMs >= MDLIVE_SLOW_MS ||
      sample.reason === "composing_end" ||
      sample.reason === "tree_grew"
    ) {
      recordUiEvent(
        "richtext",
        "debug",
        "richtext.mdlive.rebuild",
        `mdlive rebuild (${sample.reason})`,
        fields,
        this.traceId,
      );
    } else {
      recordUiBreadcrumb(
        "richtext",
        "richtext.mdlive.rebuild",
        `mdlive rebuild (${sample.reason})`,
        fields,
        this.traceId,
      );
    }

    if (t - this.windowStartMs >= ROLLUP_INTERVAL_MS && this.rebuildCount > 0) {
      this.flushSummary();
    }
  }

  flushSummary(): void {
    if (this.rebuildCount === 0 && this.composingDeferCount === 0) return;
    recordUiEvent(
      "richtext",
      "debug",
      "richtext.mdlive.summary",
      "mdlive rebuild rollup",
      {
        surface: this.surface,
        rebuild_count: this.rebuildCount,
        composing_defer_count: this.composingDeferCount,
        tree_grew_count: this.treeGrewCount,
        unfreeze_count: this.unfreezeCount,
        max_ms: round1(this.maxMs),
        avg_ms: this.rebuildCount > 0
          ? round1(this.totalMs / this.rebuildCount)
          : 0,
        last_doc_lines: this.lastLines,
        last_deco_count: this.lastDecos,
      },
      this.traceId,
    );
    this.rebuildCount = 0;
    this.composingDeferCount = 0;
    this.treeGrewCount = 0;
    this.unfreezeCount = 0;
    this.maxMs = 0;
    this.totalMs = 0;
    this.windowStartMs = this.now();
  }
}

export function classifyTransactionUserEvent(
  transactions: readonly Transaction[],
): string {
  for (const tr of transactions) {
    const userEvent = tr.annotation(Transaction.userEvent);
    if (userEvent) return userEvent;
    if (tr.annotation(Transaction.remote)) return "remote";
  }
  return "programmatic";
}

export function isUnexpectedCaretZero(input: {
  docChanged: boolean;
  selectionSet: boolean;
  prevHead: number;
  nextHead: number;
  docLenBefore?: number | undefined;
  docLenAfter: number;
  userEvent: string;
  composing?: boolean | undefined;
}): boolean {
  if (input.docLenAfter <= 0 || input.prevHead <= 0 || input.nextHead !== 0) {
    return false;
  }
  if (!input.docChanged && !input.selectionSet) return false;
  if (
    input.userEvent.startsWith("select") ||
    input.userEvent.startsWith("move") ||
    input.userEvent.startsWith("delete") ||
    input.userEvent === "undo" ||
    input.userEvent === "redo"
  ) {
    return false;
  }
  // Vim Normal-mode navigation (e.g. `k` / `gg`) dispatches a programmatic
  // selection-only transaction to offset 0 with no document edit.
  if (!input.docChanged && input.userEvent === "programmatic") {
    return false;
  }
  // Vim Normal-mode line deletions (e.g. `dd`, `d4j`) can delete from offset 0
  // under a non-delete userEvent while not composing and land legitimately at 0.
  if (
    input.docChanged &&
    !input.composing &&
    input.docLenBefore !== undefined &&
    input.docLenAfter < input.docLenBefore
  ) {
    return false;
  }
  return true;
}

class RichTextViewTelemetry {
  private imeSession: {
    startMs: number;
    updates: number;
    docLenBefore: number;
    caretBefore: number;
  } | null = null;
  private rollupStartMs = Date.now();
  private typingEvents = 0;
  private selectionEvents = 0;
  private deleteEvents = 0;
  private maxUpdateMs = 0;
  private composingDeferred = false;

  constructor(
    readonly view: EditorView,
    private readonly surface: RichTextSurface,
    private readonly traceId: string | undefined,
    private readonly sourceMode: boolean,
  ) {}

  startIme(): void {
    if (this.imeSession) return;
    setUiTelemetryBusy("ime", true);
    this.imeSession = {
      startMs: performance.now(),
      updates: 0,
      docLenBefore: this.view.state.doc.length,
      caretBefore: this.view.state.selection.main.head,
    };
  }

  endIme(endedBy: "compositionend" | "blur" | "destroy"): void {
    const session = this.imeSession;
    this.imeSession = null;
    setUiTelemetryBusy("ime", false);
    if (!session) return;
    const durationMs = Math.max(0, performance.now() - session.startMs);
    const docLenAfter = this.view.state.doc.length;
    const caretAfter = this.view.state.selection.main.head;
    const fields = {
      surface: this.surface,
      editor: "cm6",
      source_mode: this.sourceMode,
      ended_by: endedBy,
      duration_ms: Math.round(durationMs),
      update_count: session.updates,
      doc_len_before: session.docLenBefore,
      doc_len_after: docLenAfter,
      doc_delta: docLenAfter - session.docLenBefore,
      caret_before: session.caretBefore,
      caret_after: caretAfter,
      doc_lines: this.view.state.doc.lines,
    };
    const suspicious = endedBy !== "compositionend" ||
      durationMs > IME_STUCK_MS ||
      (docLenAfter > 0 && session.caretBefore > 0 && caretAfter === 0);
    if (suspicious) {
      recordUiAnomaly(
        "richtext",
        "richtext.anomaly.ime_session",
        `Abnormal IME composition (${endedBy})`,
        fields,
        this.traceId,
      );
    } else {
      recordUiEvent(
        "richtext",
        "info",
        "richtext.ime.session",
        "IME composition session completed",
        fields,
        this.traceId,
      );
    }
  }

  flushRollup(): void {
    const total = this.typingEvents + this.selectionEvents + this.deleteEvents;
    if (total === 0) return;
    recordUiEvent(
      "richtext",
      "debug",
      "richtext.cm6.activity",
      "CM6 editing activity rollup",
      {
        surface: this.surface,
        source_mode: this.sourceMode,
        typing_events: this.typingEvents,
        selection_events: this.selectionEvents,
        delete_events: this.deleteEvents,
        max_update_ms: round1(this.maxUpdateMs),
        doc_len: this.view.state.doc.length,
        doc_lines: this.view.state.doc.lines,
      },
      this.traceId,
    );
    this.typingEvents = 0;
    this.selectionEvents = 0;
    this.deleteEvents = 0;
    this.maxUpdateMs = 0;
    this.rollupStartMs = Date.now();
  }

  onUpdate(update: ViewUpdate): void {
    const start = performance.now();
    if (update.focusChanged) this.handleFocus(update);
    if (!update.docChanged && !update.selectionSet) return;
    this.handleEdit(update);
    const elapsed = performance.now() - start;
    if (elapsed > this.maxUpdateMs) this.maxUpdateMs = elapsed;
    if (elapsed >= CM6_SLOW_UPDATE_MS) {
      recordUiAnomaly(
        "richtext",
        "richtext.anomaly.slow_update",
        "CM6 update exceeded frame budget",
        {
          surface: this.surface,
          source_mode: this.sourceMode,
          duration_ms: round1(elapsed),
          doc_len: update.state.doc.length,
          doc_lines: update.state.doc.lines,
        },
        this.traceId,
      );
    }
    if (Date.now() - this.rollupStartMs >= ROLLUP_INTERVAL_MS) {
      this.flushRollup();
    }
  }

  private handleFocus(update: ViewUpdate): void {
    recordUiEvent(
      "richtext",
      "debug",
      "richtext.cm6.focus",
      update.view.hasFocus ? "CM6 focused" : "CM6 blurred",
      {
        surface: this.surface,
        source_mode: this.sourceMode,
        has_focus: update.view.hasFocus,
        composing: update.view.composing,
        head: update.state.selection.main.head,
        doc_len: update.state.doc.length,
        doc_lines: update.state.doc.lines,
      },
      this.traceId,
    );
    if (!update.view.hasFocus) {
      if (this.imeSession) this.endIme("blur");
      this.flushRollup();
    }
  }

  private handleEdit(update: ViewUpdate): void {
    if (this.imeSession && update.docChanged) this.imeSession.updates += 1;
    if (update.view.composing) {
      this.composingDeferred = true;
    } else if (this.composingDeferred) {
      this.composingDeferred = false;
      recordUiEvent(
        "richtext",
        "debug",
        "richtext.mdlive.composing_resume",
        "Live preview resumed after composition",
        {
          surface: this.surface,
          source_mode: this.sourceMode,
          doc_len: update.state.doc.length,
          doc_lines: update.state.doc.lines,
          head: update.state.selection.main.head,
        },
        this.traceId,
      );
    }

    const prevSel = update.startState.selection.main;
    const nextSel = update.state.selection.main;
    const userEvent = classifyTransactionUserEvent(update.transactions);
    const linesBefore = update.startState.doc.lines;
    const linesAfter = update.state.doc.lines;
    const docLenBefore = update.startState.doc.length;
    const docLenAfter = update.state.doc.length;

    if (
      isUnexpectedCaretZero({
        docChanged: update.docChanged,
        selectionSet: update.selectionSet,
        prevHead: prevSel.head,
        nextHead: nextSel.head,
        docLenBefore,
        docLenAfter,
        userEvent,
        composing: update.view.composing,
      })
    ) {
      recordUiAnomaly(
        "richtext",
        "richtext.anomaly.caret_zero_unexpected",
        "CM6 caret unexpectedly jumped to offset 0",
        {
          surface: this.surface,
          source_mode: this.sourceMode,
          user_event: userEvent,
          composing: update.view.composing,
          prev_head: prevSel.head,
          next_head: nextSel.head,
          doc_len_before: docLenBefore,
          doc_len_after: docLenAfter,
          lines_before: linesBefore,
          lines_after: linesAfter,
        },
        this.traceId,
      );
    }

    const structural = userEvent.startsWith("input.paste") ||
      userEvent === "undo" ||
      userEvent === "redo" ||
      userEvent === "remote" ||
      linesAfter !== linesBefore ||
      Math.abs(docLenAfter - docLenBefore) > 8;

    if (structural && !update.view.composing) {
      recordUiEvent(
        "richtext",
        "debug",
        "richtext.cm6.transaction",
        `CM6 structural update (${userEvent})`,
        {
          surface: this.surface,
          source_mode: this.sourceMode,
          user_event: userEvent,
          doc_len_before: docLenBefore,
          doc_len_after: docLenAfter,
          doc_delta: docLenAfter - docLenBefore,
          lines_before: linesBefore,
          lines_after: linesAfter,
          prev_head: prevSel.head,
          next_head: nextSel.head,
          selection_empty: nextSel.empty,
          composing: update.view.composing,
        },
        this.traceId,
      );
      return;
    }

    if (userEvent.startsWith("delete")) this.deleteEvents += 1;
    else if (update.docChanged) this.typingEvents += 1;
    else this.selectionEvents += 1;

    recordUiBreadcrumb(
      "richtext",
      "richtext.cm6.step",
      `CM6 ${userEvent}`,
      {
        user_event: userEvent,
        doc_delta: docLenAfter - docLenBefore,
        head: nextSel.head,
        line: update.state.doc.lineAt(nextSel.head).number,
        composing: update.view.composing,
      },
      this.traceId,
    );
  }

  destroy(): void {
    if (this.imeSession) this.endIme("destroy");
    this.flushRollup();
  }
}

/** Lightweight, zero-reflow CM6 ViewPlugin for always-on RichText telemetry. */
export function richtextTelemetryExtension(
  surface: RichTextSurface,
  rawTraceId?: string,
  sourceMode = false,
) {
  const traceId = sanitizeUiTraceId("ed", rawTraceId);
  const telemetry = ViewPlugin.fromClass(
    class {
      readonly tracker: RichTextViewTelemetry;
      constructor(view: EditorView) {
        this.tracker = new RichTextViewTelemetry(view, surface, traceId, sourceMode);
      }
      update(update: ViewUpdate): void {
        this.tracker.onUpdate(update);
      }
      destroy(): void {
        this.tracker.destroy();
      }
    },
    {
      eventHandlers: {
        compositionstart(): void {
          this.tracker.startIme();
        },
        compositionend(): void {
          this.tracker.endIme("compositionend");
        },
      },
    },
  );
  return surface === "desktop" ? [telemetry, cursorMissingExtension(rawTraceId)] : telemetry;
}
