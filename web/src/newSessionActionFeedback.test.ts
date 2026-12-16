import { expect, test } from "bun:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { NewSessionActions } from "./NewSessionActions";
import {
  buildNewSessionActionFeedback,
  type NewSessionActionFeedbackInput,
} from "./newSessionActionFeedback";

function baseInput(
  overrides: Partial<NewSessionActionFeedbackInput> = {},
): NewSessionActionFeedbackInput {
  return {
    targetLabel: "Codex",
    queued: 0,
    forkOnly: false,
    allowFork: true,
    canReplace: true,
    canFork: true,
    samePlacement: true,
    forkMode: "fork",
    submittedRunning: false,
    forkWaits: false,
    unresolved: false,
    changedElsewhere: false,
    busy: false,
    selectedTurn: false,
    full: false,
    placementReady: true,
    legacy: false,
    subscriptionAllowed: true,
    validPreset: true,
    overridesReady: true,
    ...overrides,
  };
}

test("Replace stays enabled with queued messages while Fork still waits", () => {
  const feedback = buildNewSessionActionFeedback(
    baseInput({
      queued: 2,
      canReplace: true,
      canFork: false,
      forkWaits: true,
    }),
  );
  expect(feedback.replaceReason).toBeUndefined();
  expect(feedback.replaceDetail).toContain("carries 2 queued messages & drafts");
  expect(feedback.forkReason).toBe("Wait for queued messages to be sent or removed");

  const oneQueued = buildNewSessionActionFeedback(baseInput({ queued: 1 }));
  expect(oneQueued.replaceDetail).toContain("carries 1 queued message & drafts");
});

test("every !canReplace condition surfaces an explicit replaceReason", () => {
  const cases: [Partial<NewSessionActionFeedbackInput>, string][] = [
    [{ canReplace: false, submittedRunning: true }, "Wait for the submitted message to finish"],
    [{ canReplace: false, unresolved: true }, "Resolve the interrupted send before replacing"],
    [
      { canReplace: false, changedElsewhere: true },
      "Context changed elsewhere — reload to continue",
    ],
    [{ canReplace: false, busy: true }, "Saving context changes…"],
    [{ canReplace: false, selectedTurn: true }, "Clear the selected fork point to replace"],
    [{ canReplace: false, full: true }, "Too many linked sessions — remove one to replace"],
    [
      { canReplace: false, placementReady: false },
      "Choose a project and Machine for the new agent",
    ],
    [
      { canReplace: false, legacy: true, subscriptionAllowed: false },
      "Choose an available account for this agent",
    ],
    [
      { canReplace: false, legacy: true, validPreset: false },
      "Choose an available preset for this agent",
    ],
    [{ canReplace: false, legacy: true, overridesReady: false }, "Check the target agent options"],
    [{ canReplace: false }, "Choose an agent and project to replace"],
  ];
  for (const [patch, expected] of cases) {
    const feedback = buildNewSessionActionFeedback(baseInput(patch));
    expect(feedback.replaceReason).toBe(expected);
  }
});

test("CompactSessionActions renders deduplicated warning blocker separately from muted detail", () => {
  const duplicateReason = "Choose a project and Machine";
  const html = renderToStaticMarkup(
    createElement(NewSessionActions, {
      desktop: true,
      compact: true,
      forkOnly: false,
      allowFork: true,
      canReplace: false,
      canFork: false,
      busy: false,
      onReplace: async () => {},
      onFork: async () => {},
      replaceDetail: "Replace: new Codex session takes over",
      forkDetail: "Fork: conversation copy",
      replaceReason: duplicateReason,
      forkReason: duplicateReason,
    }),
  );
  expect(html).toContain("data-new-session-blocker");
  // The detail line must NOT contain the blocker text, and the blocker text
  // must appear once (deduplicated) inside the dedicated warning block.
  const blockerIndex = html.indexOf("data-new-session-blocker");
  const beforeBlocker = html.slice(0, blockerIndex);
  const afterBlocker = html.slice(blockerIndex);
  expect(beforeBlocker).toContain("Replace: new Codex session takes over");
  expect(beforeBlocker).not.toContain(duplicateReason);
  const occurrences = afterBlocker.split(duplicateReason).length - 1;
  // Once in the title attribute, once in the visible warning caption text
  // (plus tooltip attributes only when open — tooltips render closed on SSR).
  expect(occurrences).toBe(2);

  const enabledHtml = renderToStaticMarkup(
    createElement(NewSessionActions, {
      desktop: true,
      compact: true,
      forkOnly: false,
      allowFork: true,
      canReplace: true,
      canFork: true,
      busy: false,
      onReplace: async () => {},
      onFork: async () => {},
      replaceDetail: "Replace: ready",
      forkDetail: "Fork: ready",
    }),
  );
  expect(enabledHtml).not.toContain("data-new-session-blocker");
});
