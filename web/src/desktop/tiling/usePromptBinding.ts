import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { SessionMeta } from "../../protocol";
import { readBoundPromptSnapshot } from "../prompt/usePromptBinding";
import { desktopCompositionActive } from "../commands/keyIntent";
import { createStageStore, type StageStore } from "../stage/deviceLocalStore";
import {
  boundPromptTarget,
  createPromptTargetStore,
  setWritableTargets,
  swapPromptTarget,
  togglePromptPin,
  writePromptDraft,
  type PromptTarget,
  type PromptTargetState,
} from "../stage/promptTargetStore";
import type { TilingState } from "../stage/tilingStore";
import { activeTab, projectPromptTargets } from "./stageModel";

function sameTargets(previous: readonly PromptTarget[], next: readonly PromptTarget[]) {
  return (
    previous.length === next.length &&
    previous.every(
      (target, index) =>
        target.paneId === next[index]?.paneId && target.sessionId === next[index]?.sessionId,
    )
  );
}

/** Capture the mounted editor, then swap binding and snapshot atomically.
 * The composer owns the draft text and attachments; the stage never reads a
 * different (e.g. parked Queue) editor from the DOM. */
export function chooseTarget(
  store: StageStore<PromptTargetState>,
  target: PromptTarget,
  explicit: boolean,
) {
  if (desktopCompositionActive()) return false;
  const outgoing = readBoundPromptSnapshot(store);
  const result = swapPromptTarget(store.get(), target, {
    explicit,
    ...(outgoing ? { outgoing } : {}),
  });
  if (result.status === "composing" || result.status === "stale") return false;
  store.update(() => result.state);
  return true;
}

// The stage observes binding authority, not editor-local draft mutations.
export function createPromptStageSnapshot(store: StageStore<PromptTargetState>) {
  let cached = store.get();
  return () => {
    const next = store.get();
    if (
      cached.target !== next.target ||
      cached.pinned !== next.pinned ||
      cached.bindingRevision !== next.bindingRevision ||
      cached.writableTargets !== next.writableTargets
    ) {
      cached = next;
    }
    return cached;
  };
}

export function usePromptBinding(
  rootKey: string,
  stage: TilingState,
  sessions: ReadonlyMap<string, SessionMeta>,
) {
  const targets = useMemo(() => projectPromptTargets(stage, sessions), [stage, sessions]);
  const focused = activeTab(stage)?.surface;
  const wanted =
    focused?.kind === "session"
      ? targets.find((target) => target.sessionId === focused.sessionId)
      : undefined;
  const stores = useRef(new Map<string, StageStore<PromptTargetState>>());
  // Seed a private snapshot. Never notify the outgoing editor or write to
  // localStorage during a speculative render. Persist only committed bindings.
  const { store, persisted } = useMemo(() => {
    const persisted = stores.current.get(rootKey) ?? createPromptTargetStore(rootKey);
    const ready = setWritableTargets(persisted.get(), targets);
    const target = wanted ?? boundPromptTarget(ready) ?? targets.find((t) => t.sessionId === rootKey);
    const initial = target && !desktopCompositionActive() ? swapPromptTarget(ready, target).state : ready;
    return { store: createStageStore(initial), persisted };
  }, [rootKey]);
  useEffect(() => {
    stores.current.delete(rootKey);
    stores.current.set(rootKey, persisted);
    if (stores.current.size > 12) stores.current.delete(stores.current.keys().next().value!);
    const save = () => persisted.update(() => store.get());
    save();
    return store.subscribe(save);
  }, [rootKey, persisted, store]);
  const getSnapshot = useMemo(() => createPromptStageSnapshot(store), [store]);
  const state = useSyncExternalStore(store.subscribe, getSnapshot, getSnapshot);
  const pending = useRef<{ store: typeof store; target: PromptTarget; explicit: boolean } | null>(
    null,
  );
  const lastFocus = useRef<{
    store: typeof store;
    sessionId: string | null;
    paneId: number | null;
  } | null>(null);
  const [compositionEpoch, setCompositionEpoch] = useState(0);
  useLayoutEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const ended = () => {
      clearTimeout(timer);
      if (!pending.current) return;
      timer = setTimeout(() => {
        if (pending.current) setCompositionEpoch((n) => n + 1);
      }, 80);
    };
    document.addEventListener("compositionend", ended);
    return () => {
      clearTimeout(timer);
      document.removeEventListener("compositionend", ended);
    };
  }, []);
  useLayoutEffect(() => {
    if (!sameTargets(store.get().writableTargets, targets))
      store.update((current) => setWritableTargets(current, targets));
    const current = store.get();
    const requested = pending.current?.store === store ? pending.current : null;
    const focusChanged =
      lastFocus.current?.store !== store ||
      lastFocus.current.sessionId !== (wanted?.sessionId ?? null) ||
      lastFocus.current.paneId !== (wanted?.paneId ?? null);
    lastFocus.current = {
      store,
      sessionId: wanted?.sessionId ?? null,
      paneId: wanted?.paneId ?? null,
    };
    const next =
      requested?.target ??
      (current.pinned
        ? undefined
        : ((focusChanged ? wanted : undefined) ??
          (!boundPromptTarget(current)
            ? (wanted ?? targets.find((t) => t.sessionId === rootKey))
            : undefined)));
    if (!next || (current.pinned && !requested?.explicit)) return;
    if (current.target?.sessionId === next.sessionId && current.target.paneId === next.paneId) {
      pending.current = null;
      return;
    }
    if (chooseTarget(store, next, requested?.explicit ?? false)) pending.current = null;
    else pending.current = { store, target: next, explicit: requested?.explicit ?? false };
  }, [store, targets, wanted, rootKey, compositionEpoch]);

  const select = useCallback(
    (target: PromptTarget) => {
      if (!chooseTarget(store, target, true)) pending.current = { store, target, explicit: true };
    },
    [store],
  );
  const togglePin = useCallback(() => {
    const state = store.update(togglePromptPin);
    if (!state.pinned && wanted && !chooseTarget(store, wanted, false))
      pending.current = { store, target: wanted, explicit: false };
  }, [store, wanted]);
  const snapshot = () => {
    if (desktopCompositionActive()) return false;
    const outgoing = readBoundPromptSnapshot(store);
    if (!outgoing) return true; // No mounted editor.
    if (outgoing.draft.composing) return false;
    const { binding, draft } = outgoing;
    const current = store.get();
    if (
      current.bindingRevision !== binding.bindingRevision ||
      current.target?.sessionId !== binding.sessionId ||
      (current.drafts.get(binding.sessionId)?.draftRevision ?? 0) !== draft.draftRevision
    )
      return false;
    store.update((state) => writePromptDraft(state, binding, draft.draftRevision, draft));
    return true;
  };
  // Re-check against the current facts in render, not the previous effect's
  // authority. A removed target cannot leave a live send control for a frame.
  const bound = state.target
    ? (targets.find((target) => target.sessionId === state.target?.sessionId) ?? null)
    : null;
  return {
    store,
    state,
    targets,
    bound,
    select,
    togglePin,
    snapshot,
  };
}

// In-source switch regressions. Vite removes this branch from the product.
if (!import.meta.env.PROD && import.meta.env.NODE_ENV === "test") {
  const { require } = import.meta as ImportMeta & {
    require(id: "bun:test"): { test(name: string, run: () => void | Promise<void>): void };
    require(id: "node:assert/strict"): {
      equal(actual: unknown, expected: unknown): void;
      match(value: string, pattern: RegExp): void;
      doesNotMatch(value: string, pattern: RegExp): void;
    };
    require(id: "node:fs"): { readFileSync(path: URL, encoding: "utf8"): string };
  };
  const { test } = require("bun:test");
  const assert = require("node:assert/strict");
  const source = (path: string) => require("node:fs").readFileSync(new URL(path, import.meta.url), "utf8");

  test("ci-count: session changes retain a single editor and reset both history branches", async () => {
    const { rebindPromptDocument } = await import("../DesktopComposer");
    const { EditorState } = await import("@codemirror/state");
    const { history, undoDepth, redoDepth, undo } = await import("@codemirror/commands");
    const stage = source("./DesktopStagePrompt.tsx");
    const composer = source("../DesktopComposer.tsx");
    assert.match(stage, /<\/NonMainPromptConfirmation>\s*<PromptDestinationContext.Provider/);
    assert.match(stage, /<NonMainPromptConfirmation\s+key=\{main.id\}/);
    assert.doesNotMatch(stage, /<(PromptEditor|DesktopComposer|Box)\s+key=/);
    assert.doesNotMatch(composer, /<(DesktopPromptSelection|BoundDesktopComposer|DesktopPromptWorkbench|PersistentCanvas|NewPromptCanvas)\s+key=/);
    const editor = {
      state: EditorState.create({ extensions: [history()] }),
      dispatch(spec: import("@codemirror/state").TransactionSpec) {
        editor.state = editor.state.update(spec).state;
      },
    };
    const view = editor as unknown as import("@codemirror/view").EditorView;
    for (const text of ["first", "second", "second", "", "first"]) {
      editor.dispatch({ changes: { from: 0, insert: "edit" } });
      assert.equal(undoDepth(editor.state) > 0, true);
      undo({ state: editor.state, dispatch: (transaction) => { editor.state = transaction.state; } });
      assert.equal(redoDepth(editor.state) > 0, true);
      rebindPromptDocument(view, text, { anchor: 1, head: 2 });
      assert.equal(editor.state.doc.toString(), text);
      assert.equal(editor.state.selection.main.head, Math.min(text.length, 2));
      assert.equal(undoDepth(editor.state) + redoDepth(editor.state), 0);
    }
  });

  test("ci-count: dock measurement coalesces onto rAF with no synchronous layout reads or React clearance updates", () => {
    const reader = source("../reader/DesktopConversationReader.tsx");
    const dock = reader.slice(reader.indexOf("function useDockClearance"), reader.indexOf("export function FollowBar"));
    assert.match(dock, /reader.style.setProperty\("--cowboy-dock-clearance"/);
    assert.match(dock, /requestAnimationFrame\(apply\)/);
    assert.match(dock, /cancelAnimationFrame\(frame\)/);
    assert.doesNotMatch(dock, /getBoundingClientRect|offsetHeight|useState/);
    assert.doesNotMatch(reader, /setClearance|onClearance/);
  });

  test("ci-count: a detached 800-row history seeds 20 rows including the anchor", async () => {
    const { historyWindowStart } = await import("../../transcript/useTranscriptPresentation");
    const { TRANSCRIPT_LIVE_MOUNTED_ROWS: count } = await import("../../transcriptLiveWindow");
    const rows = Array.from({ length: 800 }, (_, index) => ({ key: String(index) }));
    for (const anchor of ["0", "394", "799"]) {
      const start = historyWindowStart(rows, count, anchor);
      const mounted = rows.slice(start, start + count);
      assert.equal(mounted.length, 20);
      assert.equal(mounted.some((row) => row.key === anchor), true);
    }
    const refs = source("../../transcript/useTranscriptSharedRefs.ts");
    assert.doesNotMatch(refs.slice(refs.indexOf("const windowed"), refs.indexOf("return { sessionId, viewport, windowed")), /following/);
  });

  test("ci-count: older pages publish immediately and a committed invisible prefix takes one frame", async () => {
    const { waitForScrollbackMount } = await import("../../transcriptScrollTelemetry");
    const { rt, subscribe } = await import("../../store/state");
    const { commitOlderPage } = await import("../../store/history");
    const previous = rt.state;
    const original = globalThis.requestAnimationFrame;
    let notifications = 0;
    let frames = 0;
    const unsubscribe = subscribe(() => { notifications++; });
    try {
      globalThis.requestAnimationFrame = (callback) => {
        frames++;
        queueMicrotask(() => callback(0));
        return frames;
      };
      commitOlderPage("test-invisible", { events: [], reached_start: true, next_before_seq: null });
      assert.equal(notifications, 1);
      assert.equal(frames, 0);
      assert.equal(await waitForScrollbackMount({} as HTMLElement, 0, 0, () => frames < 3,
        () => false, () => frames === 1), true);
      assert.equal(frames, 1);
    } finally {
      unsubscribe();
      globalThis.requestAnimationFrame = original;
      rt.presentedState = rt.state = previous;
    }
  });
}
