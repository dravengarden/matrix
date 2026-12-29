import { test, expect } from "bun:test";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { Glob } from "bun";
import { isColorSourceFile, scanColorUsage } from "../../../../tools/color-usage-audit";
import { TOKEN_KEYS } from "./types";
import { cssPropertyName } from "./variables";

const root = fileURLToPath(new URL("../../../../", import.meta.url));
const tokenProperties = new Set<string>(TOKEN_KEYS.map(cssPropertyName));

// Explicit exceptions to the product paint boundary (color-system.md §1, §5):
// - theme engine/definitions: concrete paints, colour math and CSS-var bridge;
// - SVG/raster and signed Provider artwork: fixed intrinsic identity, not UI
//   chrome. Provider brand colours enter through manifests, not a second
//   hard-coded chrome palette; insufficient contrast uses a neutral plate.
// - app icon catalogs: icon artwork is independent of the active UI theme;
// - these two browser fixtures embed sample USER image bytes;
// - test fixtures/specs/conformance/generated sources: not production paint;
// - Story drafts: separate migration (not scanned by this product guard);
// - site/**: separate marketing site;
// - web/index.html and web/passkey.html: static boot/splash paints, which
//   match the Matrix default canvas before the runtime is loaded.
const fixedAssets: Readonly<Record<string, string>> = {
  "web/src/appIconCatalog.json": "App icon artwork catalog",
  "web/src/appIconStyles.json": "App icon swatch data",
  "web/src/deviceUiFixture.tsx": "Protected fixture SVG image",
  "web/src/lightboxStageBrowserChecks.tsx": "Lightbox sample SVG image",
};

const themeDefinitionsAndMath = new Set([
  "web/src/ui/themes/matrixTheme.ts",
  "web/src/ui/themes/lilacGarden.ts",
  "web/src/ui/themes/color.ts",
  "web/src/ui/themes/resolve.ts",
  "web/src/ui/themes/variables.ts",
]);

function isProductPaintSource(file: string): boolean {
  return (
    file.startsWith("web/src/") &&
    !themeDefinitionsAndMath.has(file) &&
    !file.startsWith("web/src/ui/themes/community/") &&
    !file.endsWith(".svg") &&
    !Object.hasOwn(fixedAssets, file) &&
    isColorSourceFile(file)
  );
}

// Information paint is reserved for actual informational semantics, not an
// alternate accent. Record the exact surviving use sites (not whole files)
// so extending even an existing consumer requires an explicit semantic choice.
const informationalPaint: Readonly<Record<string, readonly string[]>> = {
  "web/src/MachineResourceOverview.tsx": ['{ label: "working", value: row.working, tone: "info" },'], // chart category
  "web/src/InfoRuntimeMetrics.tsx": ['{ label: "live", value: m.sessions_live, tone: "info" },'], // chart category
  "web/src/cacheMetricsApi.ts": ['tone: "info",'], // cache data category
  "web/src/sessionCacheUi.ts": ['tone: "info",', 'tone: "info",'], // cache data categories
  "web/src/observability/ObservabilityDashboard.tsx": ['<Notice tone="info" compact title="Performance pilot disabled">'],
  "web/src/ui/primitives/Notice.tsx": ['tone = "info",'], // information notices
  "web/src/ui/primitives/StatusGlyph.tsx": ['spawned: { tone: "info", word: "Spawned worker" },'], // historical event
  "web/src/experimentsApi.ts": ['return { label: "Diagnostic", color: "info" };'],
  "web/src/cache/PromptCacheSections.tsx": ['color="info"'], // cache renewal event
  "web/src/SessionCacheSparkline.tsx": ['color: bar.renewed ? "info.main" : "text.secondary",'], // cache renewal event
  "web/src/documents/DocumentNotifications.tsx": ["color: tokens.tones.info.fg,"], // informational alert
  "web/src/widgets/widgetFormat.ts": ["return theme.palette.info.main;"], // signed widget's explicit info tone
  "web/src/usage/UsageLogDetail.tsx": [
    "info: (theme) => theme.palette.info.main,",
    '{ value: "automation", label: "Automation", color: "info" },',
    '{ value: "info", label: "Info", color: "info" },',
    '{ value: "scheduled", label: "Scheduled", color: "info" },',
    '{ value: "started", label: "Started", color: "info" },',
  ], // log category
  "web/src/desktop/review/splitSideExtensions.ts": ['".cowboy-split-hunk": { color: "var(--cb-status-info-fg)", backgroundColor: "var(--cb-diff-modified-bg)" },'],
  "web/src/desktop/review/reviewDiffDecorations.ts": ['color: "var(--cb-status-info-fg)",'], // diff hunk category
  "web/src/desktop/review/diagnosticMarks.ts": ['".cowboy-review-diagnostic-info": wavy(theme.palette.info.main),'],
  "web/src/desktop/review/ReviewInspector.tsx": ['note: <InfoOutlined sx={{ fontSize: "0.95rem", color: "info.main" }} />,'],
  "web/src/desktop/review/ReviewChangesList.tsx": [
    'renamed: { letter: "R", color: "info.main" },',
    'const BADGE_COLOR = { critical: "error.main", high: "error.main", medium: "warning.main", low: "info.main" } as const;',
  ],
  "web/src/mobile/review/CodeViewer.tsx": [
    'color: "var(--cb-status-info-fg)",', // diff hunk
    "textDecorationColor: theme.palette.info.main,", // info diagnostic
  ],
  "web/src/ui/tokens/designTokens.ts": [
    "info: toneView(t.status.info),", // semantic token bridge
    "info: tokens.tones.info.fg,", // serialized guest theme
  ],
};
const infoPaint = /(?:\bstatus\.info\.|\bstatus\.info\b|--cb-status-info-|\bpalette\.info\.|\btones\.info\.|["']info\.(?:main|light|dark|contrastText)["']|\b(?:color|tone)\s*[:=]\s*["']info["'](?!\s*\|))/;
const implicitAccent = /(?:\bpalette\.(?:primary\.light|secondary)\b|["'](?:primary\.light|secondary\.(?:main|light|dark|contrastText))["'])/;

function offThemePaint(file: string, source: string): string[] {
  const issues: string[] = [];
  const allowed = [...(informationalPaint[file] ?? [])];
  const bridge = file === "web/src/ui/themes/muiPalette.ts" || file === "web/src/ui/themes/types.ts";
  const clean = source.replace(/\/\*[\s\S]*?\*\/|^\s*\/\/[^\n]*/gm, (s) => s.replace(/[^\n]/g, " "));
  for (const [i, line] of clean.split("\n").entries()) {
    if (/\b(?:from|import)\s*\(?\s*["'][^"']*\/stories\//i.test(line))
      issues.push(`${file}:${i + 1} imports story-only code`);
    if (file !== "web/src/theme.ts" && /\bcreateTheme\s*\(/.test(line))
      issues.push(`${file}:${i + 1} creates an unbridged MUI theme`);
    if (
      /\bproviderVisual\s*\(/.test(line) &&
      !["web/src/providerVisual.ts", "web/src/ProviderTranscript.tsx", "web/src/PromptOriginNote.tsx"].includes(file)
    ) issues.push(`${file}:${i + 1} provider pigments belong to identity marks, not chrome`);
    if (bridge) continue;
    if (implicitAccent.test(line))
      issues.push(`${file}:${i + 1} use an explicit accent or syntax token instead of a MUI fallback`);
    if (infoPaint.test(line)) {
      const index = allowed.indexOf(line.trim());
      if (index < 0) issues.push(`${file}:${i + 1} information paint requires informational semantics: ${line.trim()}`);
      else allowed.splice(index, 1);
    }
  }
  return issues;
}

function violations(file: string, source: string): string[] {
  const issues = offThemePaint(file, source);
  for (const row of scanColorUsage(file, source)) {
    if (
      row.kind === "hex" ||
      row.kind === "function" ||
      (row.kind === "named" && row.raw !== "transparent" && row.raw !== "currentcolor") ||
      // CSS-only interpolation of tokens is permitted. JS colour transforms
      // and a component-local rgb/hsl/oklch palette are not.
      (row.kind === "computed" && !row.raw.startsWith("color-mix(in oklch,"))
    ) {
      issues.push(`${file}:${row.line}:${row.column} ${row.kind} ${row.raw}`);
    }
    if (row.kind === "variable") {
      const property = /^var\(\s*(--cb-[\w-]+)/.exec(row.raw)?.[1];
      if (property && !tokenProperties.has(property))
        issues.push(`${file}:${row.line} unknown token ${property}`);
    }
  }
  return issues;
}

test("semantic colour guard rejects literal paint, ad-hoc JS colour maths and misspelled tokens", () => {
  for (const sample of [
    'const sx = { color: "#cafe00" };',
    'const sx = { color: "#1976d2" };',
    'const sx = { bgcolor: tokenVar("status.info.bg") };',
    'const sx = { color: theme.palette.info.main };',
    'const sx = { color: tokens.tones.info.fg };',
    'const sx = { color: "var(--cb-status-info-fg)" };',
    'const sx = { borderColor: theme.palette.primary.light };',
    'const sx = { color: "secondary.main" };',
    '<CircularProgress color="info" />',
    '<LoadingMark tone="info" />',
    'const badge = { tone: "info" };',
    'const theme = createTheme({});',
    'const accent = providerVisual(provider, mode).primary;',
    'import { demoTheme } from "../../stories/src/demo";',
    'const sx = { bgcolor: "rgba(4, 3, 2, 0.5)" };',
    "const sx = { borderColor: alpha(theme.palette.primary.main, 0.2) };",
    'const sx = { color: "rebeccapurple" };',
    "const sx = { color: dimHex(theme.palette.background.default, 0.4) };",
    'const sx = { backgroundImage: "linear-gradient(black, white)" };',
    'const sx = { color: "var(--cb-surface-canavs)" };',
    'const sx = { color: "color-mix(in oklch, #fff 20%, transparent)" };',
  ]) {
    expect(violations("web/src/example.tsx", sample).length, sample).toBeGreaterThan(0);
  }
  expect(
    violations(
      "web/src/example.tsx",
      `
    const sx = {
      color: "text.secondary",
      backgroundColor: "var(--cb-surface-canvas)",
      borderColor: "color-mix(in oklch, var(--cb-accent-solid) 20%, transparent)",
      fill: "currentColor",
    };
  `,
    ),
  ).toEqual([]);
});

test("all production UI paint comes from the semantic theme", () => {
  // Do not depend on git status: a new untracked production file must fail too.
  const files = [...new Glob("web/src/**/*.{ts,tsx,js,jsx,css,html,json,svg}").scanSync(root)]
    .filter(isProductPaintSource)
    .sort();
  const problems = files.flatMap((file) => violations(file, readFileSync(root + file, "utf8")));
  expect(problems).toEqual([]);
});
