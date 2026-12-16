// Exercise the actual Transcript and signed Provider presentation in an
// isolated, narrow reader. The same fixture supplies screenshot evidence and
// the automated geometry guard; it does not draw replica rows or icons.
import type {
  ActivityIndicator,
  ActivityLabel,
  ProviderCatalogEntry,
  TranscriptPresentationContract,
  UiAsset,
} from "@cowboy/provider-ui";
import { Box, CssBaseline } from "@mui/material";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import antigravity from "../../../plugins/antigravity/provider.json";
import claude from "../../../plugins/claude-code/provider.json";
import codex from "../../../plugins/codex/provider.json";
import { BrowserProductTheme } from "../browserProductTheme";
import { COARSE_POINTER_ROOT_CLASS } from "../platform";
import type { AcpUpdate, Envelope, Event } from "../protocol";
import { loadProviderCatalog, resetProviderCatalog } from "../providerCatalogRegistry";
import { managementEntryFixture } from "../providerManagement.fixture";
import { applyDocumentFontScale, LINE_HEIGHT_DEFAULT } from "../readingSettings";
import { SurfaceScope, type SurfaceProfile } from "../surface/SurfaceProfile";
import { Transcript } from "../Transcript";
import { UI_SPACE, uiIconDesignPx } from "../ui/tokens/designTokens";
import {
  assertLeadingGlyphGeometry,
  measureLeadingGlyph,
  type LeadingGlyphGeometry,
} from "./transcriptGlyphBrowserAssertions";

const providers = [antigravity, claude, codex];
type RawProvider = (typeof providers)[number];

function catalogEntry(raw: RawProvider): ProviderCatalogEntry {
  // Project the first-party authored mark, thought and activity into the
  // normal v2 wire manifest using the hermetic catalog fixture.
  const entry = managementEntryFixture(raw.id);
  const { manifest } = entry;
  entry.provider_version = manifest.version = raw.version;
  entry.publisher = manifest.publisher = raw.publisher;
  manifest.sdk_version = raw.sdk_version;
  manifest.display = {
    ...manifest.display,
    name: raw.display.name,
    vendor: raw.display.vendor,
    summary: raw.display.summary,
    accent: raw.display.accent,
    secondary_accent: raw.display.secondary_accent,
    icon_asset: "icon",
    logo_asset: "logo",
  };
  const content: UiAsset["content"] = {
    kind: "vector_path",
    view_box: raw.display.mark_view_box,
    path: raw.display.mark_path,
    ...("mark_fill" in raw.display ? { fill: raw.display.mark_fill } : {}),
    ...("mark_gradient" in raw.display ? { gradient: raw.display.mark_gradient } : {}),
  };
  manifest.ui.schema_version = 2;
  manifest.ui.assets = (["icon", "logo", "loading"] as const).map((role) => ({
    id: role,
    role,
    media_type: "image/svg+xml",
    digest: entry.package_digest,
    accessible_label: raw.display.name,
    content,
  }));
  const indicator =
    raw.activity.indicator.kind === "mark_levitate"
      ? ({
          kind: "asset_levitate",
          asset: "icon",
          interval_ms: raw.activity.indicator.interval_ms,
        } as const)
      : (raw.activity.indicator as ActivityIndicator);
  manifest.ui.surfaces.loading = {
    component: "activity",
    indicator,
    label: raw.activity.label as ActivityLabel,
    accessible_label: raw.activity.accessible_label,
  };
  manifest.host = {
    schema_version: 2,
    features: [],
    tool_presentations: [],
    transcript: raw.host.transcript as TranscriptPresentationContract,
  };
  return entry;
}

const sessionId = "glyph-fixture";
const update = (value: AcpUpdate): Event => ({ kind: "update", update: value });
const thought = (text: string): Event =>
  update({
    sessionUpdate: "agent_thought_chunk",
    content: { type: "text", text },
  });
const tool = (
  id: string,
  name: string,
  kind: string,
  input: object,
  status = "completed",
  result?: string,
): Event =>
  update({
    sessionUpdate: "tool_call",
    toolCallId: id,
    name,
    title: name,
    kind,
    rawInput: input,
    status,
    ...(result ? { rawOutput: result } : {}),
  });
const message = (text: string, role = "agent_message_chunk", extra?: object): Event =>
  update({
    sessionUpdate: role,
    content: { type: "text", text },
    ...extra,
  });
const timeline: Envelope[] = (
  [
    message("Inspect the reader and verify the changed rows.", "user_message_chunk"),
    thought(
      "Tracing the render path.\n\n<!-- -->\n\nTaking the compact tool rows into account; the first text line remains the anchor even when this thought wraps.",
    ),
    tool("list", "List", "read", { path: "web/src/" }),
    tool("read1", "Read", "read", { path: "web/src/TranscriptItems.tsx" }),
    tool("read2", "Read", "read", { path: "web/src/ThoughtCard.tsx" }),
    tool("read3", "Read", "read", { path: "/missing/target" }, "failed", "error: target not found"),
    thought(
      "I can keep the tool results and reasoning distinct without changing the meaning of either.",
    ),
    tool("edit", "Edit", "edit", { path: "web/src/TranscriptItems.tsx" }),
    tool("shell", "Bash", "execute", {
      command: "bun run typecheck && bun run lint && bun run test --reporter=dot",
    }),
    message(
      "已完成检查。 The renderer is ready for verification.\n\nThe ordinary response remains a prose bubble.",
    ),
    message(
      "[Matrix] Managed call call-example (Check row status) finished: completed.",
      "user_message_chunk",
      {
        promptOrigin: { actor: "cowboy", source: "managed_call" },
      },
    ),
    message("Runtime update: preparing the next check.", "user_message_chunk", {
      promptOrigin: { actor: "agent", source: "runtime" },
      messageId: "runtime-update",
    }),
    update({ sessionUpdate: "compaction_update", compactionId: "compact", status: "completed" }),
    update({
      sessionUpdate: "notice",
      title: "Verification target unavailable",
      severity: "error",
      description: "The missing target was not read; the next attempt can use a different path.",
    }),
    { kind: "lifecycle", status: "interrupted", detail: "Earlier operation interrupted" },
    {
      kind: "permission_request",
      request_id: "req-pending",
      tool_call: { title: "Read another file" },
      options: [],
    },
    tool("running", "Bash", "execute", { command: "bun run test" }, "in_progress"),
  ] satisfies Event[]
).map((event, index) => ({ ...event, session_id: sessionId, seq: index + 1 }));

const streamingTimeline: Envelope[] = [
  ...timeline,
  {
    ...thought(
      "Checking the remaining evidence. This live thought may wrap to a second line in the narrow reader.",
    ),
    session_id: sessionId,
    seq: timeline.length + 1,
  },
];
type Surface = "desktop" | "mobile";
const profiles: Record<Surface, SurfaceProfile> = {
  desktop: {
    kind: "desktop",
    input: "keyboard-pointer",
    finePointer: true,
    hover: true,
    touchCapable: false,
  },
  mobile: { kind: "mobile", input: "touch", finePointer: false, hover: false, touchCapable: true },
};
const paint = () =>
  new Promise<void>((resolve) =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
  );

function query(scope: ParentNode, selector: string): HTMLElement {
  const result = scope.querySelector<HTMLElement>(selector);
  if (!result) throw new Error(`Missing transcript fixture element: ${selector}`);
  return result;
}

/** Baseline and after receipts use real DOM geometry, relative to the
 * reader's content edge (excluding its configured reading gutter). */
function readerContentLeft(reader: HTMLElement) {
  return (
    reader.getBoundingClientRect().left + Number.parseFloat(getComputedStyle(reader).paddingLeft)
  );
}

function measure(scope: HTMLElement) {
  const reader = query(scope, "[data-transcript-session]");
  const contentLeft = readerContentLeft(reader);
  const slots = [...reader.querySelectorAll("[data-transcript-leading-glyph]")];
  if (slots.length) return slots.map((slot) => measureLeadingGlyph(slot, contentLeft));
  // Also record the unmodified renderer, for before/after screenshots and
  // a negative control. Its variable-size slots did not have a common marker.
  const selectors = [
    "[data-tool-icon]",
    "[data-thought-step-indicator]",
    "[data-tool-group-header] > [aria-hidden]",
    "[data-call-notice] > svg:first-child",
    "[data-prompt-origin-actor=agent] [aria-hidden]",
    "[data-compacting-widget] > svg:first-child",
    "[data-key='14'] [data-transcript-focus-surface] > svg:first-child",
    "[data-key='15'] [data-transcript-focus-surface] > svg:first-child",
    "[data-key='16'] [data-transcript-focus-surface] > svg:first-child",
    "[data-provider-activity-indicator] > [aria-hidden]:first-child",
  ];
  return selectors.flatMap((selector) =>
    [...reader.querySelectorAll<HTMLElement>(selector)].map((element) => {
      const actual = element.matches("svg, img")
        ? element
        : (element.querySelector("svg, img") ?? element.firstElementChild ?? element);
      const rect = actual.getBoundingClientRect();
      const slot = element.getBoundingClientRect();
      return {
        key: element.closest("[data-key]")?.getAttribute("data-key") ?? "tail",
        kind: selector,
        x: rect.left + rect.width / 2 - contentLeft,
        y: rect.top + rect.height / 2,
        width: rect.width,
        height: rect.height,
        slotX: slot.left + slot.width / 2 - contentLeft,
        slotY: slot.top + slot.height / 2,
        slotWidth: slot.width,
        slotHeight: slot.height,
        lineY: Number.NaN,
      };
    }),
  );
}

function verifyRichRows(reader: HTMLElement, desktop: boolean, streaming: boolean) {
  // Require the expected real rows, rather than passing with just one
  // well-aligned subset after a regression hides another row kind.
  const counts: [string, number][] = [
    ["[data-tool-icon]", 7],
    ["[data-thought-step-indicator]", streaming ? 4 : 3],
    ["[data-tool-group-header] [data-transcript-leading-glyph]", desktop ? 0 : 1],
    ["[data-call-notice] [data-transcript-leading-glyph]", 1],
    ["[data-prompt-origin-actor=agent] [data-transcript-leading-glyph]", 1],
    ["[data-compacting-widget] [data-transcript-leading-glyph]", 1],
    ["[data-key='14'] [data-transcript-leading-glyph]", 1],
    ["[data-key='15'] [data-transcript-leading-glyph]", 1],
    ["[data-key='16'] [data-transcript-leading-glyph]", 1],
    ["[data-transcript-tail-row=activity] [data-transcript-leading-glyph]", streaming ? 0 : 1],
  ];
  for (const [selector, expected] of counts) {
    const found = reader.querySelectorAll(selector).length;
    if (found !== expected) throw new Error(`Expected ${expected} ${selector}, found ${found}`);
  }
  if (
    !query(reader, "[data-key='10'] [data-transcript-message-body]").textContent?.includes(
      "ordinary response",
    )
  )
    throw new Error("Assistant prose bubble missing");
  if (!streaming) {
    const activity = query(reader, "[data-transcript-tail-row=activity]");
    const glyph = query(activity, "[data-transcript-leading-glyph]");
    const gap = glyph.getBoundingClientRect().top - activity.getBoundingClientRect().top;
    if (gap < 8) throw new Error(`Expected 8px of headroom for activity motion, found ${gap}px`);
  }
  const dots = [...reader.querySelectorAll("[data-tool-icon]")].filter(
    (el) => !el.querySelector("svg"),
  );
  if (dots.length < 2) throw new Error("Repeated tool status dots missing");
}

function assertAlignment(glyphs: LeadingGlyphGeometry[], scale: number, label: string) {
  const span = Math.max(...glyphs.map((g) => g.x)) - Math.min(...glyphs.map((g) => g.x));
  if (span > 1)
    throw new Error(
      `${label}: leading glyph centers span ${span.toFixed(2)}px: ${JSON.stringify(glyphs)}`,
    );
  const size = uiIconDesignPx("md") * scale;
  for (const glyph of glyphs) {
    if (Math.abs(glyph.slotX - (UI_SPACE.sm * scale + size / 2)) > 1)
      throw new Error(`${label}: incorrect reader inset for ${glyph.kind}`);
  }
  assertLeadingGlyphGeometry(glyphs, size, label);
}

export async function mountTranscriptGlyphFixture() {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const html = document.documentElement;
  const originalStyle = html.style.cssText;
  const coarse = html.classList.contains(COARSE_POINTER_ROOT_CLASS);
  const touchPoints = Object.getOwnPropertyDescriptor(navigator, "maxTouchPoints");
  const fetchBefore = globalThis.fetch;
  resetProviderCatalog();
  globalThis.fetch = ((input, init) =>
    String(input) === "/api/plugins"
      ? Promise.resolve(
          Response.json({
            providers: providers.map(catalogEntry),
            authentications: [],
            authentication_executors: [],
          }),
        )
      : fetchBefore(input, init)) as typeof fetch;
  const dispose = () => {
    flushSync(() => root.unmount());
    host.remove();
    resetProviderCatalog();
    globalThis.fetch = fetchBefore;
    html.style.cssText = originalStyle;
    html.classList.toggle(COARSE_POINTER_ROOT_CLASS, coarse);
    if (touchPoints) Object.defineProperty(navigator, "maxTouchPoints", touchPoints);
    else Reflect.deleteProperty(navigator, "maxTouchPoints");
  };
  try {
    await loadProviderCatalog();
  } catch (error) {
    dispose();
    throw error;
  }
  const render = async (
    surface: Surface,
    provider: string,
    scale = 1,
    width = surface === "desktop" ? 520 : 390,
    streaming = false,
  ) => {
    const desktop = surface === "desktop";
    Object.defineProperty(navigator, "maxTouchPoints", {
      configurable: true,
      value: desktop ? 0 : 1,
    });
    html.classList.toggle(COARSE_POINTER_ROOT_CLASS, !desktop);
    applyDocumentFontScale(html, scale, LINE_HEIGHT_DEFAULT);
    html.style.setProperty(
      "--cowboy-desktop-size-unit",
      desktop ? "var(--matrix-ui-unit, var(--cowboy-ui-unit, 1rem))" : "16px",
    );
    flushSync(() =>
      root.render(
        <SurfaceScope profile={profiles[surface]}>
          <BrowserProductTheme key={surface}>
            <CssBaseline />
            <Box
              sx={{
                width,
                maxWidth: "100%",
                height: "100dvh",
                mx: "auto",
                display: "flex",
                flexDirection: "column",
              }}
            >
              <Transcript
                key={`${surface}:${provider}:${streaming}`}
                sessionId={sessionId}
                timeline={streaming ? streamingTimeline : timeline}
                status="busy"
                provider={provider}
                cwd="/fixture"
                connected
                loading={false}
                desktopNavigation={desktop}
                historyPaging="page"
                statusBar={false}
                shortContentAtTop
                suppressTasksInspector
                topInset="0px"
                magneticHaptics={false}
              />
            </Box>
          </BrowserProductTheme>
        </SurfaceScope>,
      ),
    );
    for (let attempt = 0; attempt < 90; attempt++) {
      await paint();
      if (
        host.querySelector(
          streaming
            ? "[data-thought-step-current=true] [data-md-root]"
            : "[data-provider-activity-indicator]",
        ) &&
        host.querySelector("[data-thought-step-content] [data-md-root]")
      )
        break;
    }
    query(
      host,
      streaming
        ? "[data-thought-step-current=true] [data-md-root]"
        : "[data-provider-activity-indicator]",
    );
    query(host, "[data-thought-step-content] [data-md-root]");
    return measure(host);
  };
  return { render, dispose, host };
}

export async function runTranscriptGlyphBrowserConformance(): Promise<string[]> {
  const fixture = await mountTranscriptGlyphFixture();
  try {
    const results: string[] = [];
    for (const surface of ["desktop", "mobile"] as const) {
      for (const provider of providers) {
        const label = `${surface}/${provider.id}`;
        const baseline = await fixture.render(surface, provider.id, 1);
        assertAlignment(baseline, 1, label);
        verifyRichRows(
          query(fixture.host, "[data-transcript-session]"),
          surface === "desktop",
          false,
        );
        for (const scale of [0.7, 1.25]) {
          const glyphs = await fixture.render(surface, provider.id, scale);
          assertAlignment(glyphs, scale, `${label}/${scale}`);
          verifyRichRows(
            query(fixture.host, "[data-transcript-session]"),
            surface === "desktop",
            false,
          );
          if (glyphs.length !== baseline.length)
            throw new Error(`${label}: glyph disappeared while scaling`);
          for (const [index, glyph] of glyphs.entries()) {
            const original = baseline[index]!;
            if (
              Math.abs(glyph.width - original.width * scale) > 1 ||
              Math.abs(glyph.height - original.height * scale) > 1
            )
              throw new Error(
                `${label}: actual ${glyph.kind} glyph did not follow font scale: ${JSON.stringify(glyph)}`,
              );
          }
        }
        if (surface === "desktop") {
          const narrow = await fixture.render(surface, provider.id, 1, 380);
          assertAlignment(narrow, 1, `${label}/narrow`);
          verifyRichRows(query(fixture.host, "[data-transcript-session]"), true, false);
        }
        const streaming = await fixture.render(
          surface,
          provider.id,
          1,
          surface === "desktop" ? 520 : 390,
          true,
        );
        assertAlignment(streaming, 1, `${label}/streaming`);
        verifyRichRows(
          query(fixture.host, "[data-transcript-session]"),
          surface === "desktop",
          true,
        );
        results.push(`${surface}: ${provider.id} leading glyph alignment and scale`);
      }
    }
    return results;
  } finally {
    fixture.dispose();
  }
}
