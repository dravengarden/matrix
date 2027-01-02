import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { test } from "bun:test";
import { assert, assertEquals } from "../../tools/test-assert.ts";
import { BrowserProductTheme } from "./browserProductTheme.tsx";
import { derive } from "./derive.ts";
import { SessionStatusBarView } from "./SessionStatusBarView.tsx";
import {
  canContinueFailedTurn,
  isBlockedPrompt,
  isRecoverableLiveTurnFailure,
  isRefusedInput,
  REFUSED_INPUT_HINT,
  TURN_CONTINUATION_PROMPT,
  needsAnotherStep,
  turnFailureTelemetry,
} from "./turnRecovery.ts";
import { readTranscriptSource } from "./appSource.test.ts";

const transcript = await readTranscriptSource();

test("continuing is offered only where a worker survived the turn", () => {
  // The plugin's `keep_worker_alive` decision reaches the client as "this
  // session is not crashed" — the controller keeps it out of `crashed` on a
  // recoverable turn failure (src/acp.rs).
  assertEquals(canContinueFailedTurn("running"), true);
  assertEquals(canContinueFailedTurn("busy"), true);
  for (const dead of ["crashed", "exited", "interrupted", "starting"] as const) {
    assertEquals(canContinueFailedTurn(dead), false, dead);
  }
});

test("no transport continuation where the transport did not fail", () => {
  for (const detail of [
    "The answer was cut off at the model's length limit.",
    "Internal error: turn failed: prompt is too long: 210000 tokens > 200000 maximum",
  ]) assertEquals(needsAnotherStep(detail), true, detail);
  // The worker wraps a Claude error this way (acp_prompt_finish.rs). /compact can still help there.
  const claude = `Internal error: Prompt is too long: ${JSON.stringify({ usage: { totalTokens: 1 }, agent: null }, null, 2)}`;
  for (const detail of [null, claude, "runtime: broken pipe", "Internal error: turn failed: DeepSeek Messages stream ended before message_stop"])
    assertEquals(needsAnotherStep(detail), false, String(detail));
});

test("the continuation states the one fact the agent cannot know", () => {
  // Matrix never replays the original prompt — tools already ran
  // (docs/claude-stream-recovery.md) — so the text must say what happened and
  // what is unsafe to assume, not just "continue".
  assert(TURN_CONTINUATION_PROMPT.includes("transport error"));
  assert(TURN_CONTINUATION_PROMPT.includes("not by me"));
  assert(TURN_CONTINUATION_PROMPT.includes("do not redo work"));
  assert(TURN_CONTINUATION_PROMPT.includes("side effects"));
});

test("the failure is counted once per card, and never quotes the detail", () => {
  // The raw detail can quote file contents from the interrupted turn.
  assertEquals(turnFailureTelemetry("claude-code", "server_error"), {
    provider: "claude-code",
    error_kind: "server_error",
  });
  assertEquals(turnFailureTelemetry("codex", null).error_kind, "unclassified");
  const card = transcript.slice(
    transcript.indexOf("function TurnFailureRecovery"),
    transcript.indexOf("const reportedTurnFailures"),
  );
  assert(card.includes('reportClientLog(\n      "warn",\n      "turn_failure_surfaced"'));
  assert(card.includes("reportedTurnFailures.has(itemKey)"));
  assert(
    card.includes("onContinue?.(sessionId, TURN_CONTINUATION_PROMPT)") &&
      transcript.includes("submitPrompt(sessionId, prompt)"),
  );
  // The detail reaches telemetry only through turnFailureTelemetry, which
  // returns the classified kind — never the raw text.
  assert(card.includes("turnFailureTelemetry(provider, detail ? rpcErrorKind(detail) : null)"));
});

test("the card knows which session it is offering to continue", () => {
  assert(/sessionId=\{sessionId\}\s+status=\{status\}/.test(transcript));
  assert(
    transcript.includes("const continuable = !refusedInput && !blocked && !limited && canContinueFailedTurn(status);"),
  );
});

test("refused input asks for a text answer, never offers the continuation", () => {
  // sess-1795343291454: images sent while Antigravity awaited an answer.
  const backend = {
    class: "not_dispatched",
    successes: 0,
    barrier: true,
    prompts: 1,
    dispatches: 0,
    transient: 0,
    refusals: [],
  };
  const detail = (cowboy: unknown, code = "image_answer"): string =>
    `antigravity_prompt_rejected:${code}: ` +
    JSON.stringify({ message: "Antigravity is waiting.", cowboy }, null, 2);
  const proven = { prompt_rejected: "image_answer", antigravity_backend: backend };
  assert(isRefusedInput(detail(proven)));
  // Only the proxy's complete, self-consistent result counts, as the
  // Controller requires it.
  for (const unproven of [
    "antigravity_prompt_rejected:image_answer",
    "antigravity_prompt_rejected:image_answer: {not json",
    detail({ antigravity_backend: backend }),
    detail(proven, "other"),
    // Self-consistent, but not a code the Controller recognises.
    detail({ ...proven, prompt_rejected: "other" }, "other"),
    detail({ ...proven, policy_violation: "search_web" }),
    detail({ ...proven, uncertain_effect: "fs/writeFile" }),
    detail({ ...proven, antigravity_backend: { class: "not_dispatched" } }),
    detail({ ...proven, antigravity_backend: { ...backend, dispatches: 1 } }),
    detail({ ...proven, antigravity_backend: { ...backend, refusals: [{}] } }),
    "antigravity_backend_refusal:rate_limited: {}",
    "worker exited",
    null,
  ]) {
    assertEquals(isRefusedInput(unproven), false, String(unproven));
  }
  assert(REFUSED_INPUT_HINT.includes("in text"));
  assert(REFUSED_INPUT_HINT.includes("Back to Prompt"));
  // The card hides Continue for refused input: its text would answer the
  // agent's pending question.
  assert(transcript.includes("const refusedInput = isRefusedInput(detail);"));
  // A remote worker's refusal projects as `crashed`, which hides the failed
  // turn's row behind the status bar; the bar carries the hint then.
  assert(
    transcript.includes(
      'status === "crashed" && crashKey !== null && isRefusedInput(crashDetail) && (',
    ),
  );
  const refusedHtml = renderToStaticMarkup(
    createElement(
      BrowserProductTheme,
      null,
      createElement(SessionStatusBarView, {
        status: "crashed",
        desktop: true,
        crashDetail: detail(proven),
        crashKey: "k2",
        onReload: (): void => {},
      }),
    ),
  );
  assertEquals(refusedHtml.includes("data-session-crash-reload"), false);
});

test("proven Antigravity step failure offers Continue in SessionStatusBar when remote worker projects crashed", async () => {
  const stepDetail = (slug: string, payload: unknown): string =>
    `antigravity_step_failed:${slug}: ${JSON.stringify(payload, null, 2)}`;
  const valid404 = stepDetail("not_found_404", {
    message: "Antigravity backend error (NOT_FOUND, HTTP 404).",
    errorKind: "provider_step_failed",
    cowboy: {
      antigravity_backend: { class: "ok", successes: 4, refusals: [] },
      antigravity_step_failure: { status: "NOT_FOUND", code: 404 },
    },
  });
  const valid400 = stepDetail("invalid_argument_400", {
    message: "Antigravity backend error (INVALID_ARGUMENT, HTTP 400).",
    errorKind: "provider_step_failed",
    cowboy: {
      antigravity_backend: { class: "ok", successes: 1, refusals: [] },
      antigravity_step_failure: { status: "INVALID_ARGUMENT", code: 400 },
    },
  });
  assertEquals(isRecoverableLiveTurnFailure(valid404), true);
  assertEquals(isRecoverableLiveTurnFailure(valid400), true);
  for (const rejected of [
    null,
    "worker exited",
    "antigravity_step_failed:not_found_404",
    "antigravity_step_failed:not_found_404: {not json",
    stepDetail("not_found_404", {
      errorKind: "other",
      cowboy: {
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: "NOT_FOUND", code: 404 },
      },
    }),
    stepDetail("not_found_404", {
      errorKind: "provider_step_failed",
      cowboy: {
        antigravity_backend: { class: "rate_limited" },
        antigravity_step_failure: { status: "NOT_FOUND", code: 404 },
      },
    }),
    stepDetail("not_found_404", {
      errorKind: "provider_step_failed",
      cowboy: {
        policy_violation: "search_web",
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: "NOT_FOUND", code: 404 },
      },
    }),
    stepDetail("not_found_404", {
      errorKind: "provider_step_failed",
      cowboy: {
        uncertain_effect: "RunCommand",
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: "NOT_FOUND", code: 404 },
      },
    }),
    stepDetail("permission_denied_403", {
      errorKind: "provider_step_failed",
      cowboy: {
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: "PERMISSION_DENIED", code: 403 },
      },
    }),
    stepDetail("unauthenticated_401", {
      errorKind: "provider_step_failed",
      cowboy: {
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: "UNAUTHENTICATED", code: 401 },
      },
    }),
    stepDetail("cancelled", {
      errorKind: "provider_step_failed",
      cowboy: {
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: "CANCELLED", code: null },
      },
    }),
    stepDetail("not_found_404", {
      errorKind: "provider_step_failed",
      cowboy: {
        antigravity_backend: { class: "ok" },
        antigravity_step_failure: { status: null, code: null },
      },
    }),
    "antigravity_backend_refusal:rate_limited: {}",
    "antigravity_prompt_rejected:image_answer: {}",
  ]) {
    assertEquals(isRecoverableLiveTurnFailure(rejected), false, String(rejected));
  }
  const statusBar = transcript.slice(transcript.indexOf("function SessionStatusBar("));
  assert(
    statusBar.includes(
      'status === "crashed" && recoverableLiveWorker && isRecoverableLiveTurnFailure(crashDetail)',
    ),
  );
  const sessionMetaStore = await Bun.file(new URL("./useSessionMetaStore.ts", import.meta.url)).text();
  assert(statusBar.includes("useRecoverableLiveWorker(sessionId)"));
  const recoverableHook = sessionMetaStore.slice(
    sessionMetaStore.indexOf("function useRecoverableLiveWorker("),
  );
  assert(recoverableHook.includes("snapshot.connected"));
  assert(recoverableHook.includes('snapshot.sessionsSource === "live"'));
  assert(/\?\.recoverable_live_worker\s*===\s*true/.test(recoverableHook));
  assert(statusBar.includes("useContext(ComposerRecovery)"));
  assert(statusBar.includes("submitPrompt(sessionId, TURN_CONTINUATION_PROMPT)"));

  // A subsequent detail-less worker crash never inherits the earlier recoverable step-failure detail.
  const items = derive([
    { session_id: "s", seq: 1, kind: "turn_end", stop_reason: `error: ${valid404}` },
    { session_id: "s", seq: 2, kind: "lifecycle", status: "crashed", detail: valid404 },
    { session_id: "s", seq: 3, kind: "lifecycle", status: "crashed", detail: null },
  ]);
  const tail = items.at(-1);
  assert(tail?.kind === "lifecycle" && tail.status === "crashed");
  assertEquals(tail.detail, null);

  const recoverableHtml = renderToStaticMarkup(
    createElement(
      BrowserProductTheme,
      null,
      createElement(SessionStatusBarView, {
        status: "crashed",
        desktop: true,
        crashDetail: valid404,
        crashKey: "k3",
        recoverableLiveWorker: true,
        onContinue: (): void => {},
        onReload: (): void => {},
      }),
    ),
  );
  assert(recoverableHtml.includes("data-turn-failure-continue"));
  assertEquals(recoverableHtml.includes("data-session-crash-reload"), false);
});

test("a prompt blocked by its configuration was never sent and is not continuable", () => {
  const detail = 'prompt blocked: set thought_level: Thinking level "high" is not offered for model "Orchestrator (Neon)"';
  assertEquals(isBlockedPrompt(detail), true);
  assertEquals(isBlockedPrompt("Request failed: stream closed"), false);
  assertEquals(isBlockedPrompt(null), false);
});
