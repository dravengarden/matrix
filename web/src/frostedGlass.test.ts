import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  FROSTED_PILL_DROP_SHADOW_GEOMETRY,
  TURN_STATUS_PILL_MIN_HEIGHT,
} from "./floatingOverlayPolicy";
import { mobileTranscriptTailGap } from "./mobileComposerPrimitives";
import {
  readAppSource,
  readComposerSource,
  readExploreSource,
  readTranscriptSource,
} from "./appSource.test.ts";

const composerSource = await readComposerSource();
const composerSurfaceSource = await readFile(
  new URL("./mobileComposerSurface.ts", import.meta.url),
  "utf8",
);
const transcriptSource = await readTranscriptSource();
const providerTranscriptSource = await readFile(
  new URL("./ProviderTranscript.tsx", import.meta.url),
  "utf8",
);
const exploreSurfaceSource = await readExploreSource();
const appSource = await readAppSource();
const frostedGlassSource = await readFile(new URL("./frostedGlass.ts", import.meta.url), "utf8");
const geometrySource = await readFile(
  new URL("./floatingComposerGeometry.ts", import.meta.url),
  "utf8",
);
const turnStatusSource = await readFile(
  new URL("./TurnStatusOverlay.tsx", import.meta.url),
  "utf8",
);

const permissionSource = await readFile(
  new URL("./PermissionOverlay.tsx", import.meta.url),
  "utf8",
);
const approvalStyleSource = await readFile(
  new URL("./approvalCardStyle.ts", import.meta.url),
  "utf8",
);
const approvalChoicesSource = await readFile(
  new URL("./ApprovalChoiceButtons.tsx", import.meta.url),
  "utf8",
);

test("floating composer stack has one border-box geometry owner", () => {
  assertEquals(transcriptSource.includes('pb: bottomInset ?? "12px"'), true);
  assertEquals(
    [transcriptSource, appSource, turnStatusSource, permissionSource].some((source) =>
      source.includes("--awaiting-h"),
    ),
    false,
  );
  assertEquals(geometrySource.includes('observer.observe(element, { box: "border-box" })'), true);
  assertEquals(geometrySource.includes('"--floating-stack-h"'), true);
  assertEquals(geometrySource.includes('"--transcript-bottom-inset"'), true);
  assertEquals(appSource.includes('"var(--transcript-bottom-inset, 0px)"'), true);
  assertEquals(turnStatusSource.includes('position: "relative"'), true);
  assertEquals(permissionSource.includes('position: "relative"'), true);
});

test("frosted pill elevation stays close to the floating surface", () => {
  assertEquals(FROSTED_PILL_DROP_SHADOW_GEOMETRY, "0 5px 16px -10px");
});

test("permission actions follow the global font scale", () => {
  // Buttons share the rem-sized approval style; the request text is rem too.
  assertEquals(approvalChoicesSource.includes("sx={approvalButtonSx}"), true);
  assertEquals(approvalStyleSource.includes('fontSize: "0.9375rem"'), true);
  assertEquals(/fontSize: \d/.test(approvalStyleSource), false);
  assertEquals(permissionSource.includes('"0.875rem"'), true);
  assertEquals(permissionSource.includes("fontSize: { xs: 15, sm: 14 }"), false);
});

test("a context reset becomes a full conversation start until new content", () => {
  assertEquals(transcriptSource.includes("data-transcript-context-boundary"), true);
  assertEquals(transcriptSource.includes("data-conversation-empty-state={kind}"), true);
  // The cleared flavour now arrives through conversationEmptyPresentation, which
  // also carries whether the agent is still booting — a cleared session restarts
  // its agent, so its copy must not claim readiness while status is "starting".
  assertEquals(
    /<ConversationEmptyState\s+sessionId=\{sessionId\}\s+kind=\{emptyPresentation\.kind\}\s+preparing=\{emptyPresentation\.preparing\}\s+sleeping=\{status === "exited"\}\s+crashDetail=\{crashDetail\}\s+context=\{conversationContext\}\s+desktop=\{desktopNavigation\}\s*\/>/u.test(
      transcriptSource,
    ),
    true,
  );
  assertEquals(transcriptSource.includes("New conversation"), true);
  assertEquals(transcriptSource.includes("Conversation cleared\n"), false);
});

test("the Explore page dock yields to the focused mobile composer", () => {
  assertEquals(exploreSurfaceSource.includes('data-mobile-page-dock="true"'), true);
  assertEquals(appSource.includes("data-mobile-page-dock='true'"), true);
  assertEquals(
    appSource.includes(
      "[data-mobile-primary-composer='true'][data-mobile-keyboard-open='true'] [data-mobile-editor-area]:focus-within",
    ),
    true,
  );
  assertEquals(transcriptSource.includes("data-conversation-empty-settings"), true);
});

test("transport state stays out of the transcript tail and judge UI stays retired", () => {
  assertEquals(TURN_STATUS_PILL_MIN_HEIGHT, 36);
  assertEquals(turnStatusSource.includes("TURN_STATUS_PILL_MIN_HEIGHT"), true);
  // The Mobile sync pill and the Desktop status line own reconnection
  // (docs/offline-first-sync.md §4); the transcript paints no tail row for it.
  assertEquals(transcriptSource.includes('data-transcript-tail-row="reconnecting"'), false);
  assertEquals(transcriptSource.includes("TranscriptReconnectingActivity"), false);
  assertEquals(transcriptSource.includes("showReconnecting"), false);
  assertEquals(turnStatusSource.includes('label: "Reconnecting…"'), false);
  assertEquals(transcriptSource.includes('data-transcript-tail-row="judging"'), false);
  assertEquals(transcriptSource.includes("showJudging && ("), false);
  assertEquals(transcriptSource.includes("<TranscriptJudgingActivity />"), false);
  assertEquals(transcriptSource.includes("data-transcript-tail-clearance"), true);
  assertEquals(appSource.includes("judging={judging}"), false);
});

test("mobile composer chrome restores resting frost without a swipe filter", () => {
  assertEquals(appSource.includes("frostedChrome"), true);
  assertEquals(appSource.includes("mobileFrostFollowRef"), true);
  assertEquals(appSource.includes('data-mobile-backdrop-chrome="true"'), true);
});

test("mobile status chrome stays subtle and adapts its tint to the theme", () => {
  assertEquals(frostedGlassSource.includes("frostedStatusChrome"), true);
  assertEquals(appSource.includes(": { backgroundColor: t.palette.background.default }"), true);
  assertEquals(
    frostedGlassSource.includes("cssTint(tokenVar(\"surface.canvas\"), dark ? 0.72 : 0.78)"),
    true,
  );
  assertEquals(frostedGlassSource.includes('"blur(24px) saturate(150%) brightness(1.02)"'), true);
});

test("focused mobile composer owns a real frosted material", () => {
  assertEquals(composerSurfaceSource.includes("return theme.palette.background.paper;"), true);
  assertEquals(
    composerSource.includes(
      "\"&[data-mobile-keyboard-open='true'] [data-mobile-editor-area], &[data-mobile-keyboard-open='true'] [data-mobile-action-row]",
    ),
    true,
  );
  assertEquals(composerSurfaceSource.includes("backdropFilter"), false);
  assertEquals(composerSurfaceSource.includes("WebkitBackdropFilter"), false);
  assertEquals(composerSource.match(/\.\.\.mobileFocusedComposerSurfaceSx/g)?.length, 3);
  assertEquals(composerSource.includes("mobileFocusedComposerFill"), true);
});

test("every Mobile transcript tail shares one external boundary gap", () => {
  assertEquals(mobileTranscriptTailGap, 12);
  assertEquals(transcriptSource.includes("data-transcript-tail-clearance"), true);
  assertEquals(transcriptSource.includes("height: `${mobileTranscriptTailGap}px`"), true);
  assertEquals(transcriptSource.includes("mobileTranscriptActivitySurfaceGap"), false);
});

test("Provider thought shimmer uses a static non-repeating gradient and paint-only glyph pulses", () => {
  assertEquals(providerTranscriptSource.includes("keyframes`"), false);
  assertEquals(providerTranscriptSource.match(/backgroundPosition: "50% 0"/g)?.length, 2);
  assertEquals(providerTranscriptSource.match(/backgroundRepeat: "no-repeat"/g)?.length, 2);
  assertEquals(providerTranscriptSource.includes("background-position: -110% 0"), false);
  assertEquals(providerTranscriptSource.includes("matrix-thought-glyph-pulse"), true);
  assertEquals(providerTranscriptSource.includes("matrix-thought-dot-pulse"), true);
  assertEquals(providerTranscriptSource.includes("matrix-thought-caret"), true);
});

test("thought indicators align to the inherited first-line box", () => {
  assertEquals(providerTranscriptSource.includes("data-thought-step-indicator-lane"), true);
  assertEquals(providerTranscriptSource.includes("minHeight: THOUGHT_FIRST_LINE"), true);
  assertEquals(
    providerTranscriptSource.includes("top: `calc((${THOUGHT_FIRST_LINE} - ${TRANSCRIPT_LEADING.size}) / 2)`,"),
    true,
  );
  assertEquals(
    providerTranscriptSource.includes("`${TRANSCRIPT_LEADING.size} minmax(0, 1fr)`,"),
    true,
  );
  assertEquals(providerTranscriptSource.includes('top: current ? "0.43em"'), false);
  assertEquals(providerTranscriptSource.includes('top: "0.62em"'), false);
});
