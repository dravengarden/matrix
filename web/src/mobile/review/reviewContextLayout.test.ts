import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals, assertStringIncludes } from "../../../../tools/test-assert.ts";
import { readReviewAppSource , readStoreSource } from "../../appSource.test.ts";

const source = await readReviewAppSource();
const treeSource = await readFile(new URL("./ReviewFileTree.tsx", import.meta.url), "utf8");
const storeSource = await readStoreSource();

test("review sheets portal off the product-pager containing block", () => {
  const symbolsAt = source.indexOf("? `Symbols · ${inspectCandidates.length}`");
  assertEquals(symbolsAt >= 0, true);
  const symbolsSheet = source.slice(symbolsAt, symbolsAt + 240);
  assertStringIncludes(symbolsSheet, "portal");
  assertStringIncludes(symbolsSheet, 'mobileDismiss="footer"');
  const contextAt = source.indexOf("forceSheet");
  assertEquals(contextAt >= 0, true);
  assertStringIncludes(source.slice(contextAt, contextAt + 320), "portal");
});

test("symbol navigation disables actions without destinations", () => {
  for (const kind of [
    "definition",
    "declaration",
    "typeDefinition",
    "implementation",
    "references",
  ]) {
    assertStringIncludes(source, `navigationButton("${kind}"`);
  }
  assertStringIncludes(source, 'result.locations.length > 0 ? "available" : "unavailable"');
  assertStringIncludes(source, 'disabled={availability !== "available"}');
  assertStringIncludes(source, "data-navigation-status={availability}");
});

test("mobile symbol choices keep a stable correctable grid", () => {
  assertStringIncludes(source, "data-mobile-symbol-current");
  assertStringIncludes(source, "data-mobile-symbol-grid");
  assertStringIncludes(source, "data-mobile-symbol-choice");
  assertStringIncludes(source, 'data-selected={selected ? "true" : undefined}');
  assertStringIncludes(source, "aria-pressed={selected}");
  assertStringIncludes(source, "{inspectCandidates.map((candidate) => {");
  assertStringIncludes(source, 'gridTemplateColumns: "repeat(auto-fit, minmax(7rem, 1fr))"');
  assertStringIncludes(source, "minHeight: 44");
  assertEquals(source.includes('flexWrap={inspectCandidatesExpanded ? "wrap" : "nowrap"}'), false);
  const gridStart = source.indexOf("data-mobile-symbol-grid");
  const gridEnd = source.indexOf("</Box>", gridStart);
  assertEquals(
    source.slice(gridStart, gridEnd).includes("setInspectCandidatesExpanded(false)"),
    false,
  );
});

test("session context leads with the active session without a history row", () => {
  assertEquals(source.includes("function ContextPreviousSessionRow"), false);
  assertEquals(source.includes('label = "Previous session"'), false);
  assertEquals(/useState<"sessions" \| "projects">\(\s*"sessions"/u.test(source), true);
  assertStringIncludes(source, "Current session");
  assertStringIncludes(source, 'currentSession ? "Other sessions" : "Sessions"');
  assertEquals(/sessions\s*\.filter\(\(session\) =>/u.test(source), true);
  assertStringIncludes(source, "session.id !== activeSessionId");
});

test("session context list consumes duplicate floating-footer clearance", () => {
  assertStringIncludes(source, '"calc(100dvh - 148px + 76px + env(safe-area-inset-bottom, 0px))"');
  assertStringIncludes(source, 'mb: "calc(-76px - env(safe-area-inset-bottom, 0px))"');
  assertStringIncludes(source, 'pb: "calc(88px + env(safe-area-inset-bottom, 0px))"');
});

test("project targets do not inherit worktree-only labels", () => {
  assertEquals(
    /const contextLabel =\s*projectCodeContext\s*\?\s*\(?projectCodeContext\.kind \?\? "Project code"\)?\s*:\s*\(?sessionLocation\?\.kind \?\? "Worktree"\)?;/u.test(
      source,
    ),
    true,
  );
  assertStringIncludes(source, "Open context. Current ${contextLabel.toLowerCase()}");
  assertStringIncludes(source, "`${contextLabel} · ${projectCodeContext.project}`");
  assertStringIncludes(treeSource, 'contextLabel = "Worktree"');
  assertStringIncludes(treeSource, "{contextLabel}");
});

test("registered project code does not enter the session review sync channel", () => {
  assertStringIncludes(storeSource, 'return sessionId.startsWith("workspace::") || joinedSession(sessionId);');
  assertStringIncludes(storeSource, "const mutate = mobileReviewMutators[name]");
  assertStringIncludes(storeSource, "const value = mutate(current, args)");
});
