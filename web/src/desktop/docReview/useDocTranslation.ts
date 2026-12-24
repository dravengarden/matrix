import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  lookupDocTranslations,
  readTranslatorStatus,
  translateDocBlocks,
} from "../../api/docTranslationApi";
import { apiFetch } from "../../api/httpClient";
import { classifyReadFailure } from "../../networkRecovery";
import { reportClientLog } from "../../observability";
import type { ReadingMode } from "./annotations";
import type { DocumentBlock } from "./blockSegmenter";
import { type TranslatedDocument, TorresQueue } from "./torresModel";
import type { useDocViewport } from "./useDocViewport";
import {
  admitResults,
  allVerified,
  TranslationQueue,
  translationUnits,
  type TranslationView,
} from "./translationModel";

const EMPTY: TranslationView = {
  results: new Map(),
  degradedReason: null,
  degradedMessage: null,
  providerModel: null,
};

/** The reader falls back to translating; the log carries no document text. */
function reportLookupFailure(error: unknown) {
  const failure = classifyReadFailure(error, "Cached translations unavailable");
  reportClientLog("warn", "client_read_failed", "Could not read cached translations", {
    resource: "doc_translation_cache",
    kind: failure.kind,
    reason: failure.diagnostic,
    status: failure.status ?? 0,
  });
}

const TRANSLATOR_STATUS_MS = 1_500;
/** The last answer, so that only the first document of a page waits for one. */
let connectedTranslator: boolean | null = null;

/** Null until known. Without a connected Plugin, or when its state cannot be
 * read in time, the Controller's own route translates. */
function useStreamingTranslator(wanted: boolean) {
  const [streaming, setStreaming] = useState(connectedTranslator);
  const [checks, setChecks] = useState(0);
  const checkAgain = useCallback(() => setChecks((count) => count + 1), []);
  useEffect(() => {
    if (!wanted) return;
    const request = new AbortController();
    const know = (connected: boolean) => {
      if (request.signal.aborted) return;
      connectedTranslator = connected;
      setStreaming(connected);
    };
    readTranslatorStatus(
      AbortSignal.any([request.signal, AbortSignal.timeout(TRANSLATOR_STATUS_MS)]),
    ).then(
      ({ connected }) => know(connected === true),
      () => know(false),
    );
    return () => request.abort();
  }, [wanted, checks]);
  return { streaming, checkAgain };
}

export function useDocTranslation(
  blocks: readonly DocumentBlock[],
  mode: ReadingMode,
  viewport: ReturnType<typeof useDocViewport>,
  { library, path, text, frontmatter }: TranslatedDocument,
) {
  const { streaming, checkAgain } = useStreamingTranslator(mode !== "en");
  const units = useMemo(() => translationUnits(blocks), [blocks]);
  const [state, setState] = useState<{ units: typeof units; view: TranslationView }>();
  const queue = useRef<TranslationQueue | TorresQueue | null>(null);
  const view = state?.units === units ? state.view : EMPTY;
  const { capture, mayChange, whenSettled } = viewport;
  useEffect(() => {
    if (streaming === null) return;
    let latest = EMPTY;
    let shown = EMPTY;
    let cancel: (() => void) | undefined;
    const show = () => {
      cancel?.();
      cancel = undefined;
      const { results, changed, held } = admitResults(
        units,
        shown.results,
        latest.results,
        mayChange,
      );
      if (
        changed ||
        shown.degradedReason !== latest.degradedReason ||
        shown.degradedMessage !== latest.degradedMessage ||
        shown.providerModel !== latest.providerModel
      ) {
        shown = { ...latest, results };
        capture();
        setState({ units, view: shown });
      }
      if (held) cancel = whenSettled(show);
    };
    const publish = (next: TranslationView) => {
      latest = next;
      show();
    };
    const owner = streaming
      ? new TorresQueue({ library, path, text, frontmatter }, blocks, publish, {
          fetch: apiFetch,
          schedule: requestAnimationFrame,
          onRefused: checkAgain,
        })
      : new TranslationQueue(
          units,
          translateDocBlocks,
          publish,
          lookupDocTranslations,
          reportLookupFailure,
        );
    queue.current = owner;
    return () => {
      cancel?.();
      owner.dispose();
      if (queue.current === owner) queue.current = null;
    };
  }, [
    streaming,
    checkAgain,
    blocks,
    units,
    library,
    path,
    text,
    frontmatter,
    capture,
    mayChange,
    whenSettled,
  ]);
  useEffect(() => {
    queue.current?.update(viewport.visible, mode !== "en", viewport.tableRows, viewport.onScreen);
  }, [streaming, units, viewport.visible, viewport.onScreen, viewport.tableRows, mode]);
  useLayoutEffect(() => viewport.restore(), [view, viewport.restore]);
  return {
    ...view,
    allVerified: allVerified(units, view.results),
    /** Nothing translated can be shown, so the reader is English only. A
     * document with some translations keeps them when the route degrades. */
    englishOnly:
      view.degradedReason !== null &&
      ![...view.results.values()].some((result) => result.translated_md),
    retry: (index: number) => queue.current?.retry(index),
  };
}
