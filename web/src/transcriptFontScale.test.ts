import { test } from "bun:test";
import { ThemeProvider } from "@mui/material";
import { readFileSync } from "node:fs";
import { createElement, type ReactElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { assertEquals, assertMatch, assertStringIncludes } from "../../tools/test-assert.ts";
import { ItemView, OptimisticUserBubble } from "./TranscriptItems";
import { TranscriptScaleContext } from "./transcript/TranscriptMarkdown";
import { createMatrixTheme } from "./theme";
import { resolvedTheme, themeForAppearance } from "./ui/themes/registry";

function source(file: string): string {
  return readFileSync(new URL(file, import.meta.url), "utf8");
}

test("the reader owns the body font independently of completed-message actions", () => {
  assertMatch(
    source("./Transcript.tsx"),
    /"& \[data-transcript-message-body\], & \[data-message-copy-id\]":\s*\{\s*fontFamily: UI_FONT_FAMILY\.reading,\s*fontSize: UI_TYPE\.lg,\s*lineHeight: 1\.6/,
  );
  assertStringIncludes(
    source("./Transcript.tsx"),
    "TranscriptScaleContext.Provider value={scaleContext}",
  );
});

function render(element: ReactElement): string {
  const theme = createMatrixTheme(resolvedTheme(themeForAppearance("light")));
  return renderToStaticMarkup(createElement(ThemeProvider, { theme }, element));
}

test("streaming, settled and optimistic chunks use concrete scaling without CSS-var transform math", () => {
  for (const desktop of [true, false]) {
    for (const mode of ["native", "zoom", "transform"] as const) {
      const context = {
        surface: desktop ? ("desktop" as const) : ("mobile" as const),
        mode,
        scale: 0.65,
      };
      const scoped = (element: ReactElement): string =>
        render(createElement(TranscriptScaleContext.Provider, { value: context }, element));
      for (const [role, streaming] of [
        ["assistant", true],
        ["assistant", false],
        ["user", false],
      ] as const) {
        const message = scoped(
          createElement(ItemView, {
            item: {
              kind: "message",
              key: "message",
              role,
              chunks: [{ type: "text", text: "Reading prose" }],
            },
            sessionId: "fixture",
            status: streaming ? "busy" : "running",
            provider: "codex",
            desktop,
            streaming,
            selectedToolKey: null,
            onOpenTool: (): void => undefined,
          }),
        );
        assertStringIncludes(message, 'data-transcript-message-body="true"');
        assertEquals(message.includes("data-message-copy-id="), !streaming);
        assertEquals(message.match(/data-transcript-markdown-frame=/g)?.length, 1);
        assertStringIncludes(message, `data-transcript-markdown-frame="${mode}"`);
        assertStringIncludes(message, "data-markdown-fallback");
        if (mode === "native") {
          const content =
            message.match(/data-transcript-markdown-content="true" style="([^"]+)"/)?.[1] ?? "";
          assertStringIncludes(content, "display:flow-root");
          for (const forbidden of [
            "zoom:",
            "transform:scale",
            "overflow:clip",
            "--cowboy-ui-unit:",
            "--cowboy-font-scale:",
            "--cowboy-desktop-size-unit:",
            "--matrix-table-cell-vw:",
            "width:153.8462%",
          ]) {
            assertEquals(content.includes(forbidden), false);
          }
          continue;
        }
        assertStringIncludes(
          message,
          "--cowboy-ui-unit:var(--matrix-transcript-layout-unit, 1rem)",
        );
        assertEquals(message.includes("var(--matrix-transcript-zoom"), false);
        assertEquals(message.includes("var(--cowboy-transcript-zoom"), false);
        const scaled = mode === "zoom" ? "zoom:0.65" : "transform:scale(0.65)";
        assertStringIncludes(message, scaled);
        assertStringIncludes(message, "--matrix-table-cell-vw:123.0769vw");
        if (mode === "transform" && role === "assistant") {
          assertStringIncludes(message, "width:153.8462%");
        }
        if (mode === "transform" && role === "user") {
          assertStringIncludes(message, "width:max-content");
          assertStringIncludes(message, "* 1.538462)");
        }
      }
      const unscaled = render(
        createElement(
          TranscriptScaleContext.Provider,
          { value: { ...context, scale: 1 } },
          createElement(ItemView, {
            item: {
              kind: "message",
              key: "unscaled",
              role: "assistant",
              chunks: [{ type: "text", text: "Full scale prose" }],
            },
            sessionId: "fixture",
            status: "running",
            provider: "codex",
            desktop,
            streaming: false,
            selectedToolKey: null,
            onOpenTool: (): void => undefined,
          }),
        ),
      );
      assertEquals(unscaled.includes("transform:scale"), false);
      assertEquals(unscaled.includes("overflow:clip"), false);
      assertEquals(unscaled.includes("--matrix-table-cell-vw"), false);
      const optimistic = scoped(
        createElement(OptimisticUserBubble, {
          sessionId: "fixture",
          message: {
            id: "pending",
            cmid: "pending",
            text: "Sending prose",
            attachments: [],
            status: "sending",
          },
        }),
      );
      assertStringIncludes(optimistic, "data-optimistic-user-bubble=");
      assertStringIncludes(optimistic, 'data-transcript-message-body="true"');
      assertStringIncludes(optimistic, `data-transcript-markdown-frame="${mode}"`);
      assertEquals(optimistic.includes("data-message-copy-id="), false);
    }
  }
});

test("markdown list indent scales in em so ordered markers stay inside clipped transform frames", () => {
  assertMatch(
    source("./markdown/markdownStyles.ts"),
    /& \[data-md-list='true'\]["']:\s*\{\s*pl:\s*"2em"/,
  );
});

test("migrated transcript, Markdown and Desktop glyphs and text use scale helpers, not rem literals", () => {
  const files = [
    "Transcript.tsx",
    "TranscriptItems.tsx",
    "TranscriptCachedCaption.tsx",
    "ThoughtCard.tsx",
    "Markdown.tsx",
    "MarkdownImpl.tsx",
    "markdown/markdownStyles.ts",
    "MessageActions.tsx",
    "MessageForkAction.tsx",
    "transcript/TranscriptBubbleViews.tsx",
    "transcript/TranscriptEmptyViews.tsx",
    "transcript/TranscriptRecoveryPrimitives.tsx",
    "transcript/TranscriptThinkingViews.tsx",
    "transcript/DelegatedInputRows.tsx",
    "desktop/DesktopPromptWorkbenchHelpers.tsx",
    "desktop/DesktopPromptCompanionRail.tsx",
    "desktop/DesktopTabStrip.tsx",
    "desktop/DesktopTabStripMenus.tsx",
    "desktop/DesktopTabOverflowButton.tsx",
    "desktop/review/ReviewInlineCommentBar.tsx",
    "desktop/review/ReviewAllChangesStream.tsx",
    "desktop/review/DesktopReviewView.tsx",
    "desktop/sidebar/DesktopNavigator.tsx",
    "desktop/commands/DesktopCommandPalette.tsx",
    "desktop/commands/DesktopPalettePreview.tsx",
    "ui/workbench/FuzzyPickerCompact.tsx",
    "ui/workbench/FuzzyPickerCompactRows.tsx",
    "desktop/commands/DesktopRecentDialog.tsx",
    "desktop/commands/ShortcutCatalogViews.tsx",
  ];
  // Include conditional sx values and JSX progress-ring sizes, not just
  // direct assignments. Relative em ratios (Markdown code/headings) are OK.
  const rawRem = /\b(?:fontSize\s*:|(?:fontSize|size)\s*=\s*\{?)\s*[^,;{}]*?["'`]\d*\.?\d+rem\b/g;
  const offenders = files.flatMap((file) =>
    [...source(file).matchAll(rawRem)].map((match) => `${file}: ${match[0]}`),
  );
  assertEquals(offenders, []);
});
