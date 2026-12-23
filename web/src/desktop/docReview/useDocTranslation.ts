import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { lookupDocTranslations, translateDocBlocks } from "../../api/docTranslationApi";
import { classifyReadFailure } from "../../networkRecovery";
import { reportClientLog } from "../../observability";
import type { ReadingMode } from "./annotations";
import type { DocumentBlock } from "./blockSegmenter";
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

export function useDocTranslation(
  blocks: readonly DocumentBlock[],
  mode: ReadingMode,
  viewport: ReturnType<typeof useDocViewport>,
) {
  const units = useMemo(() => translationUnits(blocks), [blocks]);
  const [state, setState] = useState<{ units: typeof units; view: TranslationView }>();
  const queue = useRef<TranslationQueue | null>(null);
  const view = state?.units === units ? state.view : EMPTY;
  const { capture, mayChange, whenSettled } = viewport;
  useEffect(() => {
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
    const owner = new TranslationQueue(
      units,
      translateDocBlocks,
      (next) => {
        latest = next;
        show();
      },
      lookupDocTranslations,
      reportLookupFailure,
    );
    queue.current = owner;
    return () => {
      cancel?.();
      owner.dispose();
      if (queue.current === owner) queue.current = null;
    };
  }, [units, capture, mayChange, whenSettled]);
  useEffect(() => {
    queue.current?.update(viewport.visible, mode !== "en", viewport.tableRows);
  }, [units, viewport.visible, viewport.tableRows, mode]);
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
