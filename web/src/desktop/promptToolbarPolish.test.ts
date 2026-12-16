import { test, expect } from "bun:test";
import { ThemeProvider } from "@mui/material";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createMatrixTheme } from "../theme";
import { resolvedTheme, themeForAppearance } from "../ui/themes/registry";
import { uiSize, uiTokenReferences } from "../ui/tokens/designTokens";
import { PromptChip, type PromptChipSpec } from "./prompt/PromptChip";

for (const mode of ["light", "dark"] as const) {
  function render(disabled: boolean, join?: PromptChipSpec["join"]) {
    return renderToStaticMarkup(
      createElement(
        ThemeProvider,
        { theme: createMatrixTheme(resolvedTheme(themeForAppearance(mode))) },
        createElement(PromptChip, {
          spec: {
            id: "send",
            label: "Send",
            icon: "Send",
            shortcut: "Mod+Enter",
            tone: "primary",
            disabled,
            join,
            onClick: () => {},
          },
        }),
      ),
    );
  }

  test(`Send uses scaled corners and preserves joined edges (${mode})`, () => {
    const radius = uiSize(5);
    expect(render(false)).toContain(`border-radius:${radius};`);
    expect(render(false, "left")).toContain(`border-radius:${radius} 0 0 ${radius};`);
    expect(render(false, "right")).toContain(`border-radius:0 ${radius} ${radius} 0;`);
  });

  test(`Disabled Send uses neutral chrome and an inactive neutral keycap (${mode})`, () => {
    const tokens = uiTokenReferences(mode);
    const disabled = render(true);
    expect(disabled).toContain(`background-color:${tokens.surface.subtle};`);
    expect(disabled).toContain(`color:${tokens.text.muted};`);
    expect(disabled).toContain(`border:1px solid ${tokens.border.subtle};`);
    expect(disabled).toContain('data-shortcut-state="inactive"');
    expect(disabled).not.toContain("opacity:0.45;");
    expect(disabled).not.toContain("var(--cb-accent-onSolid) 16%");
    const enabled = render(false);
    expect(enabled).toContain(`background-color:${tokens.accent.main};`);
    expect(enabled).toContain("var(--cb-accent-onSolid) 16%");
  });
}
