import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import "./store";
import { loadOlder, loadPreviousQuestionPage } from "./store/history";
import { rt, waitForState } from "./store/state";
import type { Envelope } from "./protocol";

const source = (file: string) => readFileSync(new URL(file, import.meta.url), "utf8");

test("compaction checks use the paused presentation timeline", () => {
  const text = source("./transcript/useTranscriptPresentation.ts");
  for (const check of ["isCompactingTail", "isCompactionRequestTail", "isCompactionCompletionTail"]) {
    assert.ok(text.includes(`${check}(presentedTimeline)`));
    assert.ok(!text.includes(`${check}(timeline)`));
  }
});

test("history pages notify canonical subscribers once with both events and cursor", async () => {
  const original = rt.state;
  const originalFetch = globalThis.fetch;
  const id = "scroll-perf-history-test";
  const event = { session_id: id, seq: 1, kind: "update", update: {
    sessionUpdate: "user_message_chunk", content: { type: "text", text: "previous" },
  } } as Envelope;
  try {
    globalThis.fetch = (async () => Response.json({
      events: [event], next_before_seq: null, reached_start: true,
    })) as typeof fetch;
    for (const load of [loadOlder, loadPreviousQuestionPage]) {
      rt.state = { ...original, pagination: new Map([[id, { beforeSeq: 2, reachedStart: false, loadingOlder: false }]]) };
      const notifications: { loaded: boolean; reachedStart: boolean; loadingOlder: boolean }[] = [];
      const settled = waitForState((snapshot) => {
        const page = snapshot.pagination.get(id);
        if (!page) return false;
        notifications.push({
          loaded: snapshot.timelines.get(id)?.some((entry) => entry.seq === 1) ?? false,
          reachedStart: page.reachedStart,
          loadingOlder: page.loadingOlder,
        });
        return page.reachedStart;
      }, "atomic history completion");
      assert.equal(await load(id), true);
      await settled;
      // waitForState reads twice at registration; subsequent snapshots are the
      // actual canonical notifications (loading, then one atomic commit).
      assert.deepEqual(notifications.slice(2), [
        { loaded: false, reachedStart: false, loadingOlder: true },
        { loaded: true, reachedStart: true, loadingOlder: false },
      ]);
    }
  } finally {
    globalThis.fetch = originalFetch;
    rt.state = original;
  }
});

test("[PERF-CI-11] detached viewport does not observe backfill rows", () => {
  assert.match(source("./transcript/useTranscriptHistoryPaging.ts"), /needsViewportBackfillObserver =\s*managesScrollHistory && refs\.followingLive/);
});

test("message eligibility shares indexed lookup", () => {
  assert.match(source("./useTranscriptAuxStore.ts"), /sessionsById\?\.get\(originSessionId\)/);
  assert.match(source("./useMessageActionsController.ts"), /return useForkEligible\(/);
});

test("scrollback skeleton fades without animating layout height", () => {
  const skeleton = source("./transcript/TranscriptEmptyViews.tsx").split("export function ScrollbackLoadingSkeleton")[1]!;
  assert.match(skeleton, /transition: `opacity \$\{UI_MOTION\.fast\}`/);
  assert.doesNotMatch(skeleton, /transition: ["`][^"`]*height/);
  assert.match(skeleton, /"@media \(prefers-reduced-motion: reduce\)": \{ transition: "none" \}/);
});

test("only a detached spacer entering the lookahead may reveal a batch during native scrolling", () => {
  const text = source("./transcript/useTranscriptPresentation.ts");
  assert.match(text, /if \(!entry\?\.isIntersecting \|\| !observing\) return;/);
  assert.match(text, /if \(expanding\) \{\s*const next = detachedSpacerExpansion\(mountedRows, items.length, active\);\s*if \(active\) setExpandingRows\(next\);\s*else startTransition\(\(\) => setExpandingRows\(next, true\)\)/);
  assert.match(text, /else if \(!active && entry\.intersectionRect\.height > 1\)/);
  assert.match(text, /requestAnimationFrame\(\(\) => \{\s*if \(nativeScrollActiveRef\.current\) return;/);
  assert.match(text, /const next = expandingRows \+ DETACH_ROWS_PER_FRAME;[\s\S]*?startTransition\(\(\) => setExpandingRows\(next >= items\.length \? null : next, true\)\)/);
  assert.match(text, /\[windowLive, expanding, mountedRows, items.length, drawerCatchupStep\]/);
});

test("desktop history layout repin respects the native scroll owner and marks self corrections", () => {
  const text = source("./transcript/useTranscriptAnchorEffects.ts");
  assert.match(text, /const sRaf = requestAnimationFrame[\s\S]*?stick\.current &&\s*!viewportRestoreActiveRef\.current &&\s*!nativeScrollActiveRef\.current\s*\) \{\s*pinTranscriptToLatest\(el, freezeRef\.current\)/);
});

test("[ci-count] FollowBar memoizes dock controls against streaming messages array churn", () => {
  const text = source("./desktop/reader/DesktopConversationReader.tsx");
  const followBar = text.slice(text.indexOf("export function FollowBar("));
  assert.match(followBar, /const totalMessages = messages\.length;/);
  assert.match(followBar, /const dockChildren = useMemo\(/);
  assert.match(followBar, /\{dockChildren\}/);
});
