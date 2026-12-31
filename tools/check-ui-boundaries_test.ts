import { describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  evaluateUiBoundaries,
  hasRuntimeFetchCall,
  isProductionWebFile,
  parseStaticImports,
  scanUiBoundaries,
  tightenBaseline,
  type UiBoundariesBaseline,
} from "./check-ui-boundaries.ts";

function makeFixture(files: Record<string, string>): string {
  const dir = mkdtempSync(join(tmpdir(), "cowboy-ui-boundaries-"));
  for (const [rel, content] of Object.entries(files)) {
    const abs = join(dir, rel);
    mkdirSync(join(abs, ".."), { recursive: true });
    writeFileSync(abs, content);
  }
  return dir;
}

describe("check-ui-boundaries", () => {
  test("production filter excludes tests, stories, and browser conformance fixtures", () => {
    expect(isProductionWebFile("web/src/FooView.tsx")).toBe(true);
    expect(isProductionWebFile("web/src/api/sessionApi.ts")).toBe(true);
    expect(isProductionWebFile("web/src/Foo.test.tsx")).toBe(false);
    expect(isProductionWebFile("web/src/Foo.stories.tsx")).toBe(false);
    expect(isProductionWebFile("web/src/fooBrowserConformance.tsx")).toBe(false);
    expect(isProductionWebFile("web/src/fooBrowserFixture.tsx")).toBe(false);
  });

  test("parseStaticImports distinguishes runtime imports from type-only imports", () => {
    const src = `
      import type { Session } from "./store/types";
      import { type QueuedMessage, type Status } from "./store";
      import { useStoreSelector, type AppState } from "./store";
      import { fetchLogs } from "./api/logsApi";
      // import { fake } from "./store";
    `;
    const imports = parseStaticImports(src);
    expect(imports).toEqual([
      { specifier: "./store/types", typeOnly: true },
      { specifier: "./store", typeOnly: true },
      { specifier: "./store", typeOnly: false },
      { specifier: "./api/logsApi", typeOnly: false },
    ]);
  });

  test("hasRuntimeFetchCall ignores comments, strings, method calls, and declarations", () => {
    expect(hasRuntimeFetchCall('const msg = "fetch(/api)"; // fetch(url)\n')).toBe(false);
    expect(hasRuntimeFetchCall("client.fetch('/api'); function fetch(u: string) {}")).toBe(false);
    expect(hasRuntimeFetchCall("await fetch('/api/foo');")).toBe(true);
    expect(hasRuntimeFetchCall("globalThis.fetch('/api/foo');")).toBe(true);
    expect(hasRuntimeFetchCall("window.fetch('/api/foo');")).toBe(true);
  });

  test("enforces all 6 hard 0-tolerance invariants and excludes browser checks", () => {
    const dir = makeFixture({
      "web/src/components/index.ts": `
        export { PureCard } from "../PureCard";
        export { ImpureCard } from "../ImpureCard";
      `,
      "web/src/PureCard.tsx": `
        import type { Session } from "./store/types";
        export function PureCard({ session }: { session: Session }) { return null; }
      `,
      "web/src/ImpureCard.tsx": `
        import { useStoreSelector } from "./store";
        export function ImpureCard() { useStoreSelector((s) => s); return null; }
      `,
      "web/src/BadFetch.tsx": `
        export function BadFetch() { void fetch("/api/x"); return null; }
      `,
      "web/src/api/badApi.ts": `
        import { Box } from "@mui/material";
        export const x = Box;
      `,
      "web/src/services/badService.ts": `
        import { send } from "../store";
        export const s = send;
      `,
      "web/src/StoreOffender.tsx": `
        import { useStoreSelector } from "./store";
        export function StoreOffender() { return null; }
      `,
      "web/src/NewApiOffender.tsx": `
        import { x } from "./api/badApi";
        export function NewApiOffender() { return x; }
      `,
      "web/src/demoBrowserChecks.tsx": `
        import { useStoreSelector } from "./store";
        export function demoBrowserChecks() { return useStoreSelector; }
      `,
    });
    try {
      const scan = scanUiBoundaries(dir);
      const baseline: UiBoundariesBaseline = {
        version: 1,
        tsxStoreImports: ["web/src/RemovedContainer.tsx"],
        tsxApiImports: [],
      };
      const result = evaluateUiBoundaries(scan, baseline);
      expect(result.removableStoreCount).toBe(1);
      expect(result.errors.some((e) => e.includes("[no-ui-fetch] web/src/BadFetch.tsx"))).toBe(
        true,
      );
      expect(
        result.errors.some((e) => e.includes("[pure-components-barrel] web/src/ImpureCard.tsx")),
      ).toBe(true);
      expect(result.errors.some((e) => e.includes("[pure-api-layer] web/src/api/badApi.ts"))).toBe(
        true,
      );
      expect(
        result.errors.some((e) =>
          e.includes("[pure-services-layer] web/src/services/badService.ts"),
        ),
      ).toBe(true);
      expect(
        result.errors.some((e) =>
          e.includes("[no-tsx-store] web/src/ImpureCard.tsx imports runtime store/* directly"),
        ),
      ).toBe(true);
      expect(
        result.errors.some((e) =>
          e.includes("[no-tsx-store] web/src/StoreOffender.tsx imports runtime store/* directly"),
        ),
      ).toBe(true);
      expect(
        result.errors.some((e) =>
          e.includes("[no-tsx-api] web/src/NewApiOffender.tsx imports runtime api/* directly"),
        ),
      ).toBe(true);
      expect(result.errors.some((e) => e.includes("demoBrowserChecks"))).toBe(false);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("tightenBaseline accepts zero-offender scans and rejects any store or api offender", () => {
    const existing: UiBoundariesBaseline = {
      version: 1,
      tsxStoreImports: ["web/src/A.tsx"],
      tsxApiImports: ["web/src/C.tsx"],
    };
    const clean = tightenBaseline(
      {
        uiFetchCalls: [],
        impureComponentExports: [],
        impureApiModules: [],
        impureServiceModules: [],
        tsxStoreImports: [],
        tsxApiImports: [],
      },
      existing,
    );
    expect(clean.errors).toEqual([]);
    expect(clean.next.tsxStoreImports).toEqual([]);
    expect(clean.next.tsxApiImports).toEqual([]);

    const regressed = tightenBaseline(
      {
        uiFetchCalls: [],
        impureComponentExports: [],
        impureApiModules: [],
        impureServiceModules: [],
        tsxStoreImports: ["web/src/New.tsx"],
        tsxApiImports: [],
      },
      existing,
    );
    expect(regressed.errors.length).toBe(1);
    expect(regressed.errors[0]).toContain("[no-tsx-store]");
    expect(regressed.errors[0]).toContain("web/src/New.tsx");
  });

  test("enforces --no-drafts on EVERY file under stories/src/stories/Drafts while staying permissive by default", () => {
    const dir = makeFixture({
      "stories/src/stories/Drafts/fixtureHelper.ts": "export const x = 1;\n",
      "stories/src/stories/Drafts/Demo.stories.tsx": "export default {};\n",
    });
    try {
      const scan = scanUiBoundaries(dir);
      expect(scan.draftFiles).toEqual([
        "stories/src/stories/Drafts/Demo.stories.tsx",
        "stories/src/stories/Drafts/fixtureHelper.ts",
      ]);
      const baseline: UiBoundariesBaseline = {
        version: 1,
        tsxStoreImports: [],
        tsxApiImports: [],
      };
      expect(evaluateUiBoundaries(scan, baseline).errors).toEqual([]);
      const strict = evaluateUiBoundaries(scan, baseline, { noDrafts: true });
      expect(strict.errors.length).toBe(2);
      expect(strict.errors[0]).toContain("[no-drafts]");
      expect(strict.errors[1]).toContain("fixtureHelper.ts");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  test("enforces downward ui-layer-direction rules for web/src/ui/{tokens,primitives,workbench}", () => {
    const dir = makeFixture({
      "web/src/ui/tokens/bad.ts": 'import React from "react";\nexport const x = React;\n',
      "web/src/ui/primitives/bad.tsx":
        'import { ChromeBar } from "../workbench/ChromeBar";\nexport const Bad = () => ChromeBar;\n',
      "web/src/ui/workbench/bad.tsx":
        'import { foo } from "../../desktop/DesktopWorkspace";\nexport const Bad = () => foo;\n',
    });
    try {
      const scan = scanUiBoundaries(dir);
      const result = evaluateUiBoundaries(scan, {
        version: 1,
        tsxStoreImports: [],
        tsxApiImports: [],
      });
      expect(result.errors.length).toBe(3);
      expect(result.errors.every((e) => e.includes("[ui-layer-direction]"))).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
  test("semantic theme math is L0, but its runtime and MUI adapters cannot leak into pure tokens", () => {
    const dir = makeFixture({
      "web/src/ui/themes/types.ts": 'export const KEYS = ["surface.canvas"];',
      "web/src/ui/themes/resolve.ts":
        'import { KEYS } from "./types"; export const resolved = KEYS;',
      "web/src/ui/themes/community/index.ts":
        'import { resolved } from "../resolve"; export const THEMES = resolved;',
      "web/src/ui/themes/registry.ts":
        'import { THEMES } from "./community"; export const themes = THEMES;',
      "web/src/ui/themes/variables.ts":
        'import { themes } from "./registry"; export const refs = themes;',
      "web/src/ui/themes/runtime.ts":
        'import { useState } from "react"; export const runtime = useState;',
      "web/src/ui/themes/muiPalette.ts":
        'import { createTheme } from "@mui/material"; export const mui = createTheme;',
      "web/src/ui/tokens/palette.ts":
        'import { refs } from "../themes/variables"; export const tokens = refs;',
      "web/src/ui/primitives/Action.tsx":
        'import { refs } from "../themes/variables"; export const Action = () => refs;',
      "web/src/ui/tokens/badRuntime.ts":
        'import { runtime } from "../themes/runtime"; export const bad = runtime;',
      "web/src/ui/themes/color.ts": 'import { mui } from "./muiPalette"; export const bad = mui;',
      "web/src/ui/themes/community/bad.ts":
        'import { useState } from "react"; export const bad = useState;',
    });
    try {
      const errors = evaluateUiBoundaries(scanUiBoundaries(dir), {
        version: 1,
        tsxStoreImports: [],
        tsxApiImports: [],
      }).errors;
      expect(errors.length).toBe(3);
      expect(errors.every((error) => error.includes("[ui-layer-direction]"))).toBe(true);
      for (const path of ["badRuntime.ts", "themes/color.ts", "community/bad.ts"]) {
        expect(errors.some((error) => error.includes(path))).toBe(true);
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
