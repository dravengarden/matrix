import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { projectKeycapTarget } from "../ui/primitives/Keycap";
import { progressiveRowLimit } from "../ui/workbench/FuzzyPickerViews";

test("target projection aggregates shared caps, removes hit and cleans up on rest", () => {
  const attributes = new Map<string, string>();
  const target = {
    setAttribute: (key: string, value: string) => attributes.set(key, value),
    removeAttribute: (key: string) => attributes.delete(key),
    toggleAttribute: (key: string, value: boolean) =>
      value ? attributes.set(key, "") : attributes.delete(key),
  };
  const cap = (dataset: Record<string, string>) =>
    ({ dataset, closest: () => target }) as unknown as HTMLElement;
  const unreachable = projectKeycapTarget(cap({ slotReach: "unreachable" }))!;
  const reachable = projectKeycapTarget(cap({ slotReach: "reachable", slotHit: "true" }))!;
  assert.equal(attributes.get("data-slot-target-reach"), "reachable");
  assert.equal(attributes.get("data-slot-target-hit"), "true");
  reachable();
  assert.equal(attributes.get("data-slot-target-reach"), "unreachable");
  assert.equal(attributes.has("data-slot-target-hit"), false);
  unreachable();
  assert.equal(attributes.size, 0);
  const rest = projectKeycapTarget(cap({}))!;
  assert.equal(attributes.has("data-slot-target-reach"), false);
  rest();
  assert.equal(attributes.size, 0);
});

test("progressive rows start bounded, cover keyboard destinations and reset", () => {
  assert.equal(progressiveRowLimit(60, 0, false), 60);
  assert.equal(progressiveRowLimit(60, 55, false), 75);
  assert.equal(progressiveRowLimit(120, 0, false), 120);
  assert.equal(progressiveRowLimit(120, 0, true), 60);
});

const source = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

test("layout and stage consume stable workspace contexts rather than focus snapshots", () => {
  const controller = source("./DesktopWorkspaceController.tsx");
  assert.match(controller, /const actions = useMemo<DesktopWorkspaceActions>\(/);
  assert.match(controller, /latest\.current\.focusPane\(\.\.\.args\)/);
  assert.match(controller, /\[\],\s*\);/);
  assert.match(
    source("./tiling/useDesktopStageController.ts"),
    /workspace = useDesktopWorkspaceActions\(\)/,
  );
  assert.match(
    source("../app/useAppLayoutState.ts"),
    /desktopWorkspace = useOptionalDesktopWorkspaceLayout\(\)/,
  );
});

test("only the sessions layer mounts the DOM-reading session jump list", () => {
  const menu = source("./commands/DesktopLeaderMenu.tsx");
  const content = menu.slice(menu.indexOf("function DesktopLeaderMenuContent"));
  assert(!content.includes("currentSessionJumpTargets()"));
  assert(!content.includes("useSessionJumpTargets()"));
  assert.match(content, /sessionsLayer \? \(\s*<LeaderSessionsList/);
  assert.match(
    menu,
    /function LeaderSessionsList[\s\S]*?useSessionJumpTargets\(\);\s*const sessions = currentSessionJumpTargets\(\)/,
  );
});

test("both picker lists render progressive prefixes and grow on scroll", () => {
  const paletteHost = source("./commands/DesktopCommandPalette.tsx");
  const compact = source("../ui/workbench/FuzzyPickerCompact.tsx");
  const palette = source("../ui/workbench/FuzzyPickerCompactRows.tsx");
  assert.match(paletteHost, /<CompactFuzzyPicker/);
  assert.match(compact, /<CompactFuzzyPickerResults/);
  const fuzzy = source("../ui/workbench/FuzzyPickerViews.tsx");
  assert.match(palette, /entries\s*\.slice\(0, limit\)\s*\.map/);
  assert.match(fuzzy, /results\s*\.slice\(0, limit\)\s*\.map/);
  assert.match(palette, /onScroll=\{[\s\S]*?onScroll\(event\);/);
  assert.match(fuzzy, /onScroll=\{onScroll\}/);
  assert.match(fuzzy, /current\.limit \+ 60/);
});

test("Desktop starts one preference-gated Vim preload per workspace mount", () => {
  const controller = source("./DesktopWorkspaceController.tsx");
  const provider = controller.slice(controller.indexOf("export function DesktopWorkspaceProvider"));
  assert.equal(provider.match(/preloadDesktopVimRuntime\(\)/g)?.length, 1);
  assert.match(
    provider,
    /useEffect\(\(\) => \{\s*if \(getVimSetting\(\)\) void preloadDesktopVimRuntime\(\)\.catch\([^;]+;\s*\}, \[\]\)/,
  );
});

test("[ci-count] Command Palette rows keep container grid on list host, skip idle scrollIntoView, and avoid per-keystroke render churn", () => {
  const rows = source("../ui/workbench/FuzzyPickerCompactRows.tsx");
  const compact = source("../ui/workbench/FuzzyPickerCompact.tsx");
  const nav = source("./commands/usePaletteNavigation.ts");
  const views = source("../ui/workbench/FuzzyPickerViews.tsx");
  // Container-query grid lives once on the list container, never inside CompactPickerRow.
  const rowFn = rows.slice(rows.indexOf("function CompactPickerRowInner"), rows.indexOf("const CompactPickerRow"));
  assert(!rowFn.includes("@container"));
  assert(!rowFn.includes("ButtonBase"));
  assert.match(rows, /const CompactPickerRow = memo\(CompactPickerRowInner\)/);
  assert.match(rows, /if \(activeIndex === 0 && list\.scrollTop === 0\) return;/);
  // Typing does not publish live result counts into the global focus layer store.
  assert(!compact.includes("entries.length} results"));
  // Cursor and progressive row window do not call setState during render on every keystroke.
  const cursorFn = nav.slice(nav.indexOf("function usePaletteCursor"), nav.indexOf("interface PaletteLabels"));
  assert(!/if \(cursor\.key !== key[^)]*\)\s*setCursor/.test(cursorFn));
  const progFn = views.slice(views.indexOf("export function useProgressiveRows"), views.indexOf("export function FuzzyPickerResultsList"));
  assert(!progFn.includes("window.resetKey !== resetKey || window.limit !== limit"));
});
