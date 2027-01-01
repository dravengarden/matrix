import { cssTint, tokenVar } from "../../ui/themes/variables";
import {
  EditorState,
  type Extension,
} from "@codemirror/state";
import {
  Decoration,
  type DecorationSet,
  EditorView,
} from "@codemirror/view";
import CodeMirror from "@uiw/react-codemirror";
import { Box, useTheme } from "@mui/material";

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  lineAnchorTarget,
  type LineScrollAnchor,
} from "./documentRefreshModel";
import {
  type LanguageSupport,
  syntaxTree,
  syntaxHighlighting,
} from "@codemirror/language";
import { cmTheme } from "../../cmTheme";
import { loadCodeLanguage } from "../../review/codeLanguage";
import { codeSyntaxPalette, reviewHighlightStyle } from "../../review/codeSyntaxTheme";
import { diffPointToNewFile } from "../../review/diffSourceModel";
import { reviewLineGutter } from "../../review/reviewLineGutter";
import { rankAndDedupeInspectCandidates } from "./symbolCandidateModel";
import {
  bindCodeViewerSwipeFreeze,
  createMobileCodeScrollIdleReporter,
  isMobileCodeSwipeFrozen,
  type MobileCodeScrollIdleReporter,
} from "../../mobileCodeSurface";
import type { CodeLanguage } from "../../review/codeApi";
import { restoreReviewScrollTop } from "./reviewScrollPosition";

import type { ReviewLineSelection } from "../../review/reviewLineSelection";

export interface CodeInspectCandidate {
  label: string;
  row: number;
  column: number;
}

export interface CodeRevealRange {
  start: { row: number; column: number };
  end: { row: number; column: number };
  id: number;
}

import {
  contextFolding,
  diffLanguageDecorations,
  diffView,
  languageDecorations,
  navigationTargetField,
  revealNavigationTarget,
} from "./codeViewerExtensions";

export default function CodeViewer({
  text,
  kind,
  path,
  softWrap,
  fontSize,
  revealLine,
  revealRange,
  revealRequestId,
  languageData,
  diagnostics,
  inlayHints,
  semanticHighlighting,
  onInspect,
  mapDiffPoint,
  selection,
  onToggleLine,
  onVisibleLine,
  scrollRestoreKey,
  savedScrollTop,
  onScrollTopChange,
}: {
  text: string;
  kind: "source" | "diff";
  path: string;
  softWrap: boolean;
  fontSize: number;
  revealLine?: number | undefined;
  revealRange?: CodeRevealRange | undefined;
  revealRequestId?: number | undefined;
  languageData?: CodeLanguage | undefined;
  diagnostics: boolean;
  inlayHints: boolean;
  semanticHighlighting: boolean;
  onInspect?: ((
    candidates: CodeInspectCandidate[],
    anchor: { top: number; left: number },
  ) => void) | undefined;
  /** An owned diff supplies its complete-content proof; null never falls back. */
  mapDiffPoint?:
    | ((row: number, column: number) => { row: number; column: number } | null)
    | undefined;
  /** Selected document lines; a tap on a line number reports that line. */
  selection?: ReviewLineSelection | undefined;
  onToggleLine?: ((line: number) => void) | undefined;
  onVisibleLine?: ((line: number) => void) | undefined;
  scrollRestoreKey: string;
  savedScrollTop?: unknown;
  onScrollTopChange: (key: string, top: number) => void;
}): React.JSX.Element {
  const theme = useTheme();
  const editorRef = useRef<EditorView | null>(null);
  const freezeDisposeRef = useRef<(() => void) | undefined>(undefined);
  const appliedRevealRequest = useRef<number | undefined>(undefined);
  const appliedScrollRestore = useRef<string | undefined>(undefined);
  const scrollRestoreFrame = useRef(0);
  const onVisibleLineRef = useRef(onVisibleLine);
  onVisibleLineRef.current = onVisibleLine;
  const onToggleLineRef = useRef(onToggleLine);
  onToggleLineRef.current = onToggleLine;
  const selectionExtensions = useMemo(() => [
    reviewLineGutter(kind, (row) => {
      onToggleLineRef.current?.(row);
      return onToggleLineRef.current !== undefined;
    }),
  ], [kind]);
  const visibleLineReporterRef = useRef<
    MobileCodeScrollIdleReporter<EditorView> | null
  >(null);
  visibleLineReporterRef.current ??= createMobileCodeScrollIdleReporter(
    (view) => {
      const report = onVisibleLineRef.current;
      if (
        !report || view !== editorRef.current || isMobileCodeSwipeFrozen()
      ) return;
      // Geometry is required for wrap-on code because the page, rather than
      // `.cm-scroller`, owns Y scroll. Read it once after momentum settles;
      // doing this in every viewport update forces WebKit layout mid-scroll.
      const top = view.lineBlockAtHeight(
        view.scrollDOM.getBoundingClientRect().top - view.documentTop,
      );
      report(view.state.doc.lineAt(top.from).number);
    },
  );
  const [language, setLanguage] = useState<LanguageSupport | null>(null);
  const lineAnchor = useRef<LineScrollAnchor | undefined>(undefined);
  const anchoredText = useRef(text);

  // A refreshed document replaces the whole editor text. Layout effects run
  // before @uiw/react-codemirror's passive value sync, so the view still shows
  // the previous snapshot here and its top line can be recorded.
  useLayoutEffect(() => {
    if (anchoredText.current === text) return;
    anchoredText.current = text;
    const view = editorRef.current;
    if (!view || softWrap || view.state.doc.length === 0) {
      lineAnchor.current = undefined;
      return;
    }
    const height = view.scrollDOM.getBoundingClientRect().top -
      view.documentTop;
    const block = view.lineBlockAtHeight(height);
    const line = view.state.doc.lineAt(block.from);
    lineAnchor.current = {
      line: line.number,
      text: line.text,
      offset: height - block.top,
    };
  }, [softWrap, text]);

  useEffect(() => {
    const view = editorRef.current;
    const anchor = lineAnchor.current;
    lineAnchor.current = undefined;
    if (!view || !anchor || softWrap) return undefined;
    const doc = view.state.doc;
    const line = lineAnchorTarget(
      doc.lines,
      (number) => doc.line(number).text,
      anchor,
    );
    const frame = globalThis.requestAnimationFrame(() => {
      if (editorRef.current !== view) return;
      const current = view.state.doc;
      const block = view.lineBlockAt(
        current.line(Math.min(line, current.lines)).from,
      );
      const height = view.scrollDOM.getBoundingClientRect().top -
        view.documentTop;
      view.scrollDOM.scrollTop += block.top + anchor.offset - height;
      onScrollTopChange(scrollRestoreKey, view.scrollDOM.scrollTop);
    });
    return () => globalThis.cancelAnimationFrame(frame);
  }, [onScrollTopChange, scrollRestoreKey, softWrap, text]);

  useEffect(() => {
    return () => {
      globalThis.cancelAnimationFrame(scrollRestoreFrame.current);
      visibleLineReporterRef.current?.cancel();
      freezeDisposeRef.current?.();
      freezeDisposeRef.current = undefined;
    };
  }, []);

  useEffect(() => {
    let current = true;
    setLanguage(null);
    void loadCodeLanguage(path, text).then((support) => {
      if (current) setLanguage(support);
    });
    return () => {
      current = false;
    };
  }, [kind, path, text]);

  const extensions = useMemo(() => {
    const syntax = codeSyntaxPalette(theme.palette.mode);
    const highlightStyle = reviewHighlightStyle(theme.palette.mode);
    const values: Extension[] = [
      EditorState.readOnly.of(true),
      EditorView.editable.of(false),
      navigationTargetField,
      cmTheme(theme, true),
      syntaxHighlighting(highlightStyle),
      EditorView.theme({
        "&": {
          backgroundColor: "var(--cb-editor-background)",
          height: softWrap ? "auto" : "100%",
          ...(softWrap ? { minHeight: "100%" } : {}),
          fontSize: `${fontSize}px`,
        },
        ".cm-scroller": {
          fontSize: `${fontSize}px`,
          // Wrap-on must not be a nested ScrollView. README scrolls the
          // page layer (`data-mobile-overflow-layer`); that tile is what
          // swipe flatten can kill. A `.cm-scroller { overflow: auto }`
          // inside a translated page is the remaining compositor hitch.
          overflow: softWrap ? "visible" : "auto",
          overflowX: softWrap ? "visible" : "auto",
          overscrollBehavior: "contain",
          touchAction: softWrap ? "pan-y pinch-zoom" : "pan-x pan-y pinch-zoom",
          ...(softWrap ? {} : { WebkitOverflowScrolling: "touch" }),
        },
        ".cm-content": {
          fontSize: `${fontSize}px`,
          padding: "12px 0 48px",
          minWidth: softWrap ? 0 : "max-content",
          width: softWrap ? "100%" : "max-content",
        },
        ".cm-line": { padding: "0 12px" },
        ".cm-gutters": {
          backgroundColor: "var(--cb-editor-gutter)",
          color: "var(--cb-editor-lineNumber)",
          borderRightColor: "var(--cb-border-subtle)",
          // Sticky gutters re-stick under a parent translate. Wrap-on
          // has no X pan, so keep them in flow and unpromoted.
          ...(softWrap
            ? { position: "relative", left: "auto", zIndex: 0 }
            : {}),
        },
        ".cowboy-diff-added": {
          backgroundColor: "var(--cb-diff-added-bg)",
        },
        ".cowboy-diff-removed": {
          backgroundColor: "var(--cb-diff-removed-bg)",
        },
        ".cowboy-diff-hunk": {
          color: "var(--cb-status-info-fg)",
          backgroundColor: "var(--cb-diff-modified-bg)",
        },
        ".cowboy-diff-word-added": {
          backgroundColor: "var(--cb-diff-added-word)",
          borderRadius: "2px",
        },
        ".cowboy-diff-word-removed": {
          backgroundColor: "var(--cb-diff-removed-word)",
          borderRadius: "2px",
        },
        ".cowboy-diff-context-fold": {
          width: "100%",
          minHeight: "36px",
          border: "0",
          borderTop: `1px solid ${theme.palette.divider}`,
          borderBottom: `1px solid ${theme.palette.divider}`,
          color: theme.palette.text.secondary,
          background: theme.palette.action.hover,
          font: "inherit",
          textAlign: "left",
          padding: "0 12px",
        },
        ".cowboy-inlay-hint": {
          color: theme.palette.text.secondary,
          background: theme.palette.action.hover,
          borderRadius: "4px",
          fontSize: "0.82em",
          marginLeft: "4px",
          padding: "1px 4px",
        },
        ".cowboy-diagnostic": {
          textDecorationLine: "underline",
          textDecorationStyle: "wavy",
          textUnderlineOffset: "3px",
        },
        ".cowboy-diagnostic-1": { textDecorationColor: theme.palette.error.main },
        ".cowboy-diagnostic-2": {
          textDecorationColor: theme.palette.warning.main,
        },
        ".cowboy-diagnostic-3, .cowboy-diagnostic-4": {
          textDecorationColor: theme.palette.info.main,
        },
        ".cowboy-semantic-0": { color: syntax.keyword },
        ".cowboy-semantic-1": { color: syntax.type },
        ".cowboy-semantic-2": { color: syntax.function },
        ".cowboy-semantic-3": { color: syntax.string },
        ".cowboy-semantic-4": { color: syntax.number },
        ".cowboy-semantic-5": {
          color: syntax.property,
          fontStyle: "italic",
        },
        "@keyframes matrix-navigation-pulse": {
          "0%": {
            backgroundColor: cssTint(tokenVar("accent.solid"), 0.34),
            boxShadow: `0 0 0 3px ${
              cssTint(tokenVar("accent.solid"), 0.18)
            }`,
          },
          "38%": {
            backgroundColor: cssTint(tokenVar("accent.solid"), 0.24),
            boxShadow: `0 0 0 6px ${
              cssTint(tokenVar("accent.solid"), 0.08)
            }`,
          },
          "100%": {
            backgroundColor: cssTint(tokenVar("accent.solid"), 0),
            boxShadow: `0 0 0 0 ${
              cssTint(tokenVar("accent.solid"), 0)
            }`,
          },
        },
        ".cowboy-navigation-target": {
          borderRadius: "3px",
          animation:
            "matrix-navigation-pulse 1.8s cubic-bezier(0.22, 1, 0.36, 1) both",
        },
        "@media (prefers-reduced-motion: reduce)": {
          ".cowboy-navigation-target": {
            animationDuration: "0.01ms",
            backgroundColor: cssTint(tokenVar("accent.solid"), 0.18),
          },
        },
      }),
    ];
    if (softWrap) values.push(EditorView.lineWrapping);
    if (kind === "source" && language) values.push(language);
    if (kind === "diff") values.push(diffView, contextFolding);
    if (kind === "diff" && language) {
      values.push(
        EditorView.decorations.of(
          diffLanguageDecorations(text, language, highlightStyle),
        ),
      );
    }
    if (languageData) {
      values.push(
        EditorView.decorations.of(
          languageDecorations(
            EditorState.create({ doc: text }),
            languageData,
            diagnostics,
            inlayHints,
            semanticHighlighting,
          ),
        ),
      );
    }
    if (onInspect) {
      values.push(
        EditorView.domEventHandlers({
          click: (event, view) => {
            const selection = globalThis.getSelection?.();
            if (selection && !selection.isCollapsed) return false;
            const offset = view.posAtCoords({
              x: event.clientX,
              y: event.clientY,
            });
            if (offset === null) return false;
            const line = view.state.doc.lineAt(offset);
            const column = offset - line.from;
            // A tap on an old-side/header row must not borrow a nearby new-side
            // symbol merely because candidate ranking searches adjacent rows.
            if (
              kind === "diff" && mapDiffPoint &&
              !mapDiffPoint(line.number - 1, column)
            ) return false;
            const firstLine = Math.max(1, line.number - 5);
            const lastLine = Math.min(
              view.state.doc.lines,
              line.number + 5,
            );
            const nearbyLines = Array.from(
              { length: lastLine - firstLine + 1 },
              (_, index) => view.state.doc.line(firstLine + index),
            );
            const candidates = rankAndDedupeInspectCandidates(
              nearbyLines.flatMap((candidateLine) =>
                Array.from(
                  candidateLine.text.matchAll(/[\p{L}\p{N}_$]+/gu),
                ).flatMap((match) => {
                  const start = match.index;
                  const end = start + match[0].length;
                  const from = candidateLine.from + start;
                  const to = candidateLine.from + end;
                  const syntaxNode = syntaxTree(view.state).resolveInner(
                    from,
                    1,
                  );
                  if (/comment|string/i.test(syntaxNode.name)) return [];
                  const fromCoords = view.coordsAtPos(from);
                  const toCoords = view.coordsAtPos(to);
                  if (!fromCoords || !toCoords) return [];
                  const left = Math.min(fromCoords.left, toCoords.left);
                  const right = Math.max(fromCoords.right, toCoords.right);
                  const top = Math.min(fromCoords.top, toCoords.top);
                  const bottom = Math.max(
                    fromCoords.bottom,
                    toCoords.bottom,
                  );
                  const horizontalDistance = event.clientX < left
                    ? left - event.clientX
                    : event.clientX > right
                    ? event.clientX - right
                    : 0;
                  const verticalDistance = event.clientY < top
                    ? top - event.clientY
                    : event.clientY > bottom
                    ? event.clientY - bottom
                    : 0;
                  if (
                    Math.hypot(horizontalDistance, verticalDistance) > 120
                  ) {
                    return [];
                  }
                  const sourcePoint = kind === "diff"
                    ? mapDiffPoint
                      ? mapDiffPoint(candidateLine.number - 1, start)
                      : diffPointToNewFile(
                        text,
                        candidateLine.number - 1,
                        start,
                      )
                    : { row: candidateLine.number - 1, column: start };
                  return sourcePoint
                    ? [{
                      candidate: {
                        label: match[0],
                        ...sourcePoint,
                      },
                      horizontalDistance,
                      verticalDistance,
                      rowDistance: Math.abs(
                        candidateLine.number - line.number,
                      ),
                      contains: candidateLine.number === line.number &&
                        column >= start && column <= end,
                    }]
                    : [];
                })
              ).map(({
                candidate,
                contains,
                horizontalDistance,
                verticalDistance,
                rowDistance,
              }) => ({
                ...candidate,
                containsTap: contains,
                horizontalDistance,
                verticalDistance,
                rowDistance,
                row: candidate.row,
                column: candidate.column,
              })),
              12,
            ).map((
              {
                containsTap: _containsTap,
                horizontalDistance: __,
                verticalDistance: ___,
                rowDistance: ____,
                ...candidate
              },
            ) => candidate);
            if (candidates.length === 0) return false;
            event.preventDefault();
            onInspect(candidates, {
              top: event.clientY,
              left: event.clientX,
            });
            return true;
          },
        }),
      );
    }
    if (onVisibleLine) {
      values.push(
        EditorView.updateListener.of((update) => {
          if (!update.viewportChanged || isMobileCodeSwipeFrozen()) return;
          visibleLineReporterRef.current?.schedule(update.view);
        }),
      );
    }
    values.push(
      EditorView.updateListener.of((update) => {
        if (
          !update.viewportChanged || softWrap ||
          appliedScrollRestore.current !== scrollRestoreKey
        ) return;
        onScrollTopChange(scrollRestoreKey, update.view.scrollDOM.scrollTop);
      }),
    );
    return values;
  }, [
    diagnostics,
    fontSize,
    inlayHints,
    kind,
    language,
    languageData,
    onInspect,
    mapDiffPoint,
    onScrollTopChange,
    onVisibleLine,
    scrollRestoreKey,
    semanticHighlighting,
    softWrap,
    text,
    theme,
  ]);

  useLayoutEffect(() => {
    const view = editorRef.current;
    if (
      !view ||
      softWrap ||
      revealRequestId !== undefined ||
      appliedScrollRestore.current === scrollRestoreKey
    ) return undefined;
    scrollRestoreFrame.current = globalThis.requestAnimationFrame(() => {
      const current = editorRef.current;
      if (!current || appliedScrollRestore.current === scrollRestoreKey) return;
      appliedScrollRestore.current = scrollRestoreKey;
      const restored = restoreReviewScrollTop(
        current.scrollDOM,
        savedScrollTop,
      );
      onScrollTopChange(scrollRestoreKey, restored);
    });
    return () => globalThis.cancelAnimationFrame(scrollRestoreFrame.current);
  }, [
    onScrollTopChange,
    revealRequestId,
    savedScrollTop,
    scrollRestoreKey,
    softWrap,
    text,
  ]);

  useEffect(() => {
    const view = editorRef.current;
    if (
      !view ||
      revealRequestId === undefined ||
      appliedRevealRequest.current === revealRequestId ||
      (revealLine === undefined && revealRange === undefined)
    ) {
      return;
    }
    const targetLine = revealRange
      ? revealRange.start.row + 1
      : revealLine!;
    const line = view.state.doc.line(
      Math.max(1, Math.min(targetLine, view.state.doc.lines)),
    );
    view.dispatch({
      effects: EditorView.scrollIntoView(line.from, {
        y: revealRange ? "center" : "start",
        yMargin: revealRange ? 48 : 12,
      }),
    });
    appliedRevealRequest.current = revealRequestId;
  }, [revealLine, revealRange, revealRequestId, text]);

  useEffect(() => {
    const view = editorRef.current;
    if (!view || !revealRange || view.state.doc.length === 0) return;
    const line = view.state.doc.line(
      Math.max(
        1,
        Math.min(revealRange.start.row + 1, view.state.doc.lines),
      ),
    );
    const endLine = view.state.doc.line(
      Math.max(
        1,
        Math.min(revealRange.end.row + 1, view.state.doc.lines),
      ),
    );
    const from = Math.min(
      Math.max(0, view.state.doc.length - 1),
      Math.min(line.to, line.from + revealRange.start.column),
    );
    const to = Math.min(
      view.state.doc.length,
      Math.max(
        from + 1,
        Math.min(endLine.to, endLine.from + revealRange.end.column),
      ),
    );
    if (to <= from) return;
    view.dispatch({
      effects: revealNavigationTarget.of({
        from,
        to,
        id: revealRange.id,
      }),
    });
  }, [extensions, revealRange, text]);

  const allExtensions = useMemo(() => {
    if (!selection) return [...selectionExtensions, ...extensions];
    const line = Decoration.line({ class: "cm-review-selected-line" });
    const marks = (state: EditorState): DecorationSet =>
      Decoration.set(
        Array.from(
          {
            length: Math.max(
              0,
              Math.min(selection.to, state.doc.lines) - selection.from + 1,
            ),
          },
          (_, index) =>
            line.range(state.doc.line(selection.from + index).from),
        ),
      );
    return [
      ...selectionExtensions,
      ...extensions,
      EditorView.decorations.compute(["doc"], marks),
    ];
  }, [extensions, selection, selectionExtensions]);

  return (
    <Box
      data-mobile-code-layer="true"
      data-mobile-code-wrap={softWrap ? "true" : undefined}
      sx={{
        height: softWrap ? "auto" : "100%",
        minHeight: softWrap ? "100%" : 0,
        "& > div": {
          backgroundColor: "var(--cb-editor-background)",
          height: softWrap ? "auto" : "100%",
          minHeight: softWrap ? "100%" : undefined,
        },
        // `cmTheme` is shared with the Agent composer and intentionally follows
        // the global reading scale. Code Review owns a separate code-only
        // setting, so enforce it at this product boundary instead of changing
        // the shared theme. `!important` is required because CodeMirror mounts
        // theme style modules in an order that can change after a lazy grammar
        // reconfiguration.
        "& .cm-editor, & .cm-scroller, & .cm-content": {
          fontSize: `${fontSize}px !important`,
        },
        "& .cm-review-selected-line": { bgcolor: "action.selected" },
      }}
    >
      <CodeMirror
        value={text}
        extensions={allExtensions}
        onCreateEditor={(view) => {
          editorRef.current = view;
          freezeDisposeRef.current?.();
          freezeDisposeRef.current = bindCodeViewerSwipeFreeze(view);
          if (!softWrap && revealRequestId === undefined) {
            globalThis.cancelAnimationFrame(scrollRestoreFrame.current);
            scrollRestoreFrame.current = globalThis.requestAnimationFrame(
              () => {
                if (appliedScrollRestore.current === scrollRestoreKey) return;
                appliedScrollRestore.current = scrollRestoreKey;
                const restored = restoreReviewScrollTop(
                  view.scrollDOM,
                  savedScrollTop,
                );
                onScrollTopChange(scrollRestoreKey, restored);
              },
            );
          }
        }}
        basicSetup={{
          lineNumbers: false,
          foldGutter: false,
          highlightActiveLine: false,
          highlightActiveLineGutter: false,
          autocompletion: false,
          bracketMatching: false,
          closeBrackets: false,
          searchKeymap: false,
        }}
        editable={false}
        theme="none"
        height={softWrap ? "auto" : "100%"}
      />
    </Box>
  );
}
