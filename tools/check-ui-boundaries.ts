#!/usr/bin/env bun
/**
 * Frontend 4-layer UI boundary guardrail for Cowboy (`web/src/`).
 *
 * Hard 0-tolerance invariants (all 6 enforced at zero legacy baseline):
 *   1. `[no-ui-fetch]`: No production UI `.tsx` file under `web/src/` may call `fetch(`.
 *   2. `[pure-components-barrel]`: Every module re-exported by `web/src/components/index.ts`
 *      must stay pure: no runtime `store` / `store/*` imports, no runtime `api/*`
 *      imports, and no `fetch(` calls (type-only imports from `store/types` are allowed).
 *   3. `[pure-api-layer]`: Layer 0 HTTP modules under `web/src/api/` must not import
 *      React, `@mui/*`, or runtime `store` / `store/*`.
 *   4. `[pure-services-layer]`: Layer 1 DI ports under `web/src/services/` must not
 *      import runtime `store` / `store/*` or `api/*`.
 *   5. `[no-tsx-api]`: No production `.tsx` file under `web/src/` may import runtime
 *      `api/*` directly (HTTP calls belong in Layer 2 `.ts` hooks or store actions).
 *   6. `[no-tsx-store]`: No production `.tsx` file under `web/src/` may import runtime
 *      `store` / `store/*` directly (store selectors/actions belong in Layer 2 `.ts`
 *      controller hooks; UI `.tsx` components receive props or call Layer 2 hooks).
 */

import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, posix, resolve } from "node:path";

export interface UiBoundariesBaseline {
  version: 1;
  tsxStoreImports: string[];
  tsxApiImports: string[];
  draftFiles?: string[];
}

export interface ParsedImport {
  specifier: string;
  typeOnly: boolean;
}

export interface UiBoundaryScan {
  uiFetchCalls: string[];
  impureComponentExports: Array<{ file: string; reason: string }>;
  impureApiModules: Array<{ file: string; reason: string }>;
  impureServiceModules: Array<{ file: string; reason: string }>;
  tsxStoreImports: string[];
  tsxApiImports: string[];
  draftFiles?: string[];
  uiLayerViolations?: Array<{ file: string; reason: string }>;
}

export interface UiBoundaryCheckResult {
  errors: string[];
  removableStoreCount: number;
  removableApiCount: number;
}

const EXCLUDED_FILE_RE =
  /(?:\.test\.(?:ts|tsx)|\.stories\.(?:ts|tsx)|BrowserConformance\.tsx|BrowserChecks\.tsx|BrowserFixture\.tsx|Fixture\.tsx)$/;

export function isProductionWebFile(relPath: string): boolean {
  if (!relPath.startsWith("web/src/")) return false;
  return !EXCLUDED_FILE_RE.test(relPath);
}

/**
 * Replaces JS/TS comments with spaces (preserving newlines). When
 * `blankStrings` is true, string/template literal contents are also blanked so
 * identifier scans (like `fetch(`) never match copy or doc text.
 */
export function stripCommentsAndStrings(source: string, blankStrings: boolean): string {
  const out: string[] = [];
  let i = 0;
  const n = source.length;
  while (i < n) {
    const ch = source[i];
    const next = source[i + 1];
    if (ch === "/" && next === "/") {
      out.push("  ");
      i += 2;
      while (i < n && source[i] !== "\n") {
        out.push(" ");
        i += 1;
      }
      continue;
    }
    if (ch === "/" && next === "*") {
      out.push("  ");
      i += 2;
      while (i < n && !(source[i] === "*" && source[i + 1] === "/")) {
        out.push(source[i] === "\n" ? "\n" : " ");
        i += 1;
      }
      if (i < n) {
        out.push("  ");
        i += 2;
      }
      continue;
    }
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      out.push(blankStrings ? " " : ch);
      i += 1;
      while (i < n) {
        const cur = source[i];
        if (cur === "\\") {
          out.push(blankStrings ? "  " : `${cur}${source[i + 1] ?? ""}`);
          i += 2;
          continue;
        }
        if (cur === quote) {
          out.push(blankStrings ? " " : cur);
          i += 1;
          break;
        }
        out.push(blankStrings ? (cur === "\n" ? "\n" : " ") : cur);
        i += 1;
      }
      continue;
    }
    out.push(ch);
    i += 1;
  }
  return out.join("");
}

function isNamedListTypeOnly(clause: string): boolean {
  const trimmed = clause.trim();
  if (!trimmed.startsWith("{") || !trimmed.endsWith("}")) return false;
  const inner = trimmed.slice(1, -1).trim();
  if (inner === "") return true;
  const parts = inner
    .split(",")
    .map((part) => part.trim())
    .filter((part) => part.length > 0);
  return parts.length > 0 && parts.every((part) => /^type\s+/.test(part));
}

export function parseStaticImports(source: string): ParsedImport[] {
  const cleaned = stripCommentsAndStrings(source, false);
  const results: ParsedImport[] = [];
  const stmtRe = /(?:^|[;\n])\s*(import|export)\s+(type\s+)?([\s\S]*?)\s+from\s+["']([^"']+)["']/g;
  for (const match of cleaned.matchAll(stmtRe)) {
    const kind = match[1];
    const hasTopType = Boolean(match[2]);
    const clause = (match[3] ?? "").trim();
    const specifier = match[4] ?? "";
    if (!specifier) continue;
    // Only record `import` statements here; `export ... from` is handled by
    // parseReExportSpecifiers (and re-exporting a runtime module still counts as
    // a runtime dependency when checked on pure modules).
    const typeOnly = hasTopType || isNamedListTypeOnly(clause);
    if (kind === "import" || kind === "export") {
      results.push({ specifier, typeOnly });
    }
  }
  const sideEffectRe = /(?:^|[;\n])\s*import\s+["']([^"']+)["']/g;
  for (const match of cleaned.matchAll(sideEffectRe)) {
    const specifier = match[1];
    if (specifier) results.push({ specifier, typeOnly: false });
  }
  return results;
}

export function hasRuntimeFetchCall(source: string): boolean {
  const cleaned = stripCommentsAndStrings(source, true);
  // Match direct `fetch(`, `globalThis.fetch(`, or `window.fetch(`, while
  // ignoring method calls like `client.fetch(` or declarations `function fetch(`.
  const callRe = /(?:^|[^\w$.])(?:(?:globalThis|window)\.)?fetch\s*\(/g;
  for (const match of cleaned.matchAll(callRe)) {
    const idx = match.index ?? 0;
    const prefix = cleaned.slice(Math.max(0, idx - 24), idx + 1);
    if (/\bfunction\s+$/.test(prefix)) continue;
    return true;
  }
  return false;
}

export function resolveLocalModule(fromRelPath: string, specifier: string): string | null {
  if (!specifier.startsWith(".")) return null;
  const baseDir = posix.dirname(fromRelPath);
  const normalized = posix.normalize(posix.join(baseDir, specifier));
  return normalized.replace(/\.(?:ts|tsx|js|jsx|mts|mjs)$/, "");
}

export function isStoreModule(resolvedRel: string): boolean {
  return resolvedRel === "web/src/store" || resolvedRel.startsWith("web/src/store/");
}

export function isApiModule(resolvedRel: string): boolean {
  return resolvedRel === "web/src/api" || resolvedRel.startsWith("web/src/api/");
}

/** The semantic theme engine is part of L0, beside geometry tokens. Only
 * its explicitly pure modules/definition files are admitted; runtime.ts,
 * muiPalette.ts and the public barrel are NOT lower-layer dependencies. */
function isPureUiTokenModule(path: string): boolean {
  const module = path.replace(/\.(?:ts|tsx|js|jsx|mts|mjs)$/, "");
  return (
    module.startsWith("web/src/ui/tokens/") ||
    /^web\/src\/ui\/themes\/(?:types|color|resolve|registry|matrixTheme|lilacGarden|variables)$/.test(
      module,
    ) ||
    module === "web/src/ui/themes/community" ||
    module.startsWith("web/src/ui/themes/community/")
  );
}

function collectFiles(rootDir: string, relDir: string, out: string[]): void {
  const absDir = resolve(rootDir, relDir);
  if (!existsSync(absDir)) return;
  for (const entry of readdirSync(absDir, { withFileTypes: true })) {
    const childRel = posix.join(relDir, entry.name);
    if (entry.isDirectory()) {
      collectFiles(rootDir, childRel, out);
    } else if (entry.isFile() && /\.(?:ts|tsx)$/.test(entry.name)) {
      out.push(childRel);
    }
  }
}

function collectAnyFiles(rootDir: string, relDir: string, out: string[]): void {
  const absDir = resolve(rootDir, relDir);
  if (!existsSync(absDir)) return;
  for (const entry of readdirSync(absDir, { withFileTypes: true })) {
    const childRel = posix.join(relDir, entry.name);
    if (entry.isDirectory()) {
      collectAnyFiles(rootDir, childRel, out);
    } else if (entry.isFile() && entry.name !== ".gitkeep") {
      out.push(childRel);
    }
  }
}

function resolveExistingModuleFile(rootDir: string, moduleBase: string): string | null {
  const candidates = [
    `${moduleBase}.tsx`,
    `${moduleBase}.ts`,
    `${moduleBase}/index.tsx`,
    `${moduleBase}/index.ts`,
  ];
  for (const rel of candidates) {
    if (existsSync(resolve(rootDir, rel))) return rel;
  }
  return null;
}

function scanComponentsBarrel(rootDir: string): Array<{ file: string; reason: string }> {
  const barrelRel = "web/src/components/index.ts";
  const barrelAbs = resolve(rootDir, barrelRel);
  if (!existsSync(barrelAbs)) return [];
  const barrelSource = readFileSync(barrelAbs, "utf8");
  const imports = parseStaticImports(barrelSource);
  const seenFiles = new Set<string>();
  const violations: Array<{ file: string; reason: string }> = [];

  for (const imp of imports) {
    const resolved = resolveLocalModule(barrelRel, imp.specifier);
    if (!resolved) continue;
    const targetRel = resolveExistingModuleFile(rootDir, resolved);
    if (!targetRel || seenFiles.has(targetRel)) continue;
    seenFiles.add(targetRel);

    const targetSource = readFileSync(resolve(rootDir, targetRel), "utf8");
    if (hasRuntimeFetchCall(targetSource)) {
      violations.push({ file: targetRel, reason: "calls fetch()" });
    }
    for (const childImp of parseStaticImports(targetSource)) {
      if (childImp.typeOnly) continue;
      const childResolved = resolveLocalModule(targetRel, childImp.specifier);
      if (!childResolved) continue;
      if (isStoreModule(childResolved)) {
        violations.push({
          file: targetRel,
          reason: `imports runtime store module (${childImp.specifier})`,
        });
      } else if (isApiModule(childResolved)) {
        violations.push({
          file: targetRel,
          reason: `imports runtime api module (${childImp.specifier})`,
        });
      }
    }
  }
  return violations.sort((a, b) => a.file.localeCompare(b.file));
}

export function scanUiBoundaries(rootDir: string): UiBoundaryScan {
  const allFiles: string[] = [];
  collectFiles(rootDir, "web/src", allFiles);
  allFiles.sort();

  const uiFetchCalls: string[] = [];
  const impureApiModules: Array<{ file: string; reason: string }> = [];
  const impureServiceModules: Array<{ file: string; reason: string }> = [];
  const tsxStoreImports: string[] = [];
  const tsxApiImports: string[] = [];
  const uiLayerViolations: Array<{ file: string; reason: string }> = [];

  for (const rel of allFiles) {
    if (!isProductionWebFile(rel)) continue;
    const source = readFileSync(resolve(rootDir, rel), "utf8");
    const imports = parseStaticImports(source);

    if (rel.endsWith(".tsx")) {
      if (hasRuntimeFetchCall(source)) uiFetchCalls.push(rel);
      let importsStore = false;
      let importsApi = false;
      for (const imp of imports) {
        if (imp.typeOnly) continue;
        const resolved = resolveLocalModule(rel, imp.specifier);
        if (!resolved) continue;
        if (isStoreModule(resolved)) importsStore = true;
        if (isApiModule(resolved)) importsApi = true;
      }
      if (importsStore) tsxStoreImports.push(rel);
      if (importsApi) tsxApiImports.push(rel);
    }

    if (rel.startsWith("web/src/api/")) {
      for (const imp of imports) {
        if (imp.typeOnly) continue;
        if (
          imp.specifier === "react" ||
          imp.specifier === "react-dom" ||
          imp.specifier.startsWith("react-dom/") ||
          imp.specifier.startsWith("@mui/")
        ) {
          impureApiModules.push({ file: rel, reason: `imports UI package (${imp.specifier})` });
        }
        const resolved = resolveLocalModule(rel, imp.specifier);
        if (resolved && isStoreModule(resolved)) {
          impureApiModules.push({
            file: rel,
            reason: `imports runtime store module (${imp.specifier})`,
          });
        }
      }
    }

    if (rel.startsWith("web/src/services/")) {
      for (const imp of imports) {
        if (imp.typeOnly) continue;
        const resolved = resolveLocalModule(rel, imp.specifier);
        if (!resolved) continue;
        if (isStoreModule(resolved)) {
          impureServiceModules.push({
            file: rel,
            reason: `imports runtime store module (${imp.specifier})`,
          });
        } else if (isApiModule(resolved)) {
          impureServiceModules.push({
            file: rel,
            reason: `imports runtime api module (${imp.specifier})`,
          });
        }
      }
    }
    if (rel.startsWith("web/src/ui/")) {
      const inTokens = isPureUiTokenModule(rel);
      const inPrimitives = rel.startsWith("web/src/ui/primitives/");
      const inWorkbench = rel.startsWith("web/src/ui/workbench/");
      for (const imp of imports) {
        if (imp.typeOnly) continue;
        if (
          inTokens &&
          (imp.specifier === "react" ||
            imp.specifier === "react-dom" ||
            imp.specifier.startsWith("react/") ||
            imp.specifier.startsWith("@mui/") ||
            imp.specifier.startsWith("@cowboy/state-store"))
        ) {
          uiLayerViolations.push({
            file: rel,
            reason: `L0 ui tokens/themes must stay React/MUI/store-free (imports ${imp.specifier})`,
          });
        }
        const resolved = resolveLocalModule(rel, imp.specifier);
        if (!resolved) continue;
        if (isStoreModule(resolved) || isApiModule(resolved)) {
          uiLayerViolations.push({
            file: rel,
            reason: `ui design system must not import store/api (${imp.specifier})`,
          });
        } else if (inTokens && !isPureUiTokenModule(resolved)) {
          uiLayerViolations.push({
            file: rel,
            reason: `L0 ui tokens/themes may only import within the pure token/theme engine (${imp.specifier})`,
          });
        } else if (
          inPrimitives &&
          !isPureUiTokenModule(resolved) &&
          !resolved.startsWith("web/src/ui/primitives/")
        ) {
          uiLayerViolations.push({
            file: rel,
            reason: `L1 ui/primitives may only depend downward on pure tokens/themes or ui/primitives (${imp.specifier})`,
          });
        } else if (
          inWorkbench &&
          !isPureUiTokenModule(resolved) &&
          !resolved.startsWith("web/src/ui/primitives/") &&
          !resolved.startsWith("web/src/ui/workbench/")
        ) {
          uiLayerViolations.push({
            file: rel,
            reason: `L2 ui/workbench may only depend downward on pure tokens/themes, ui/primitives, or ui/workbench (${imp.specifier})`,
          });
        }
      }
    }
  }

  const draftFiles: string[] = [];
  collectAnyFiles(rootDir, "stories/src/stories/Drafts", draftFiles);
  draftFiles.sort();

  return {
    uiFetchCalls,
    impureComponentExports: scanComponentsBarrel(rootDir),
    impureApiModules,
    impureServiceModules,
    tsxStoreImports,
    tsxApiImports,
    draftFiles,
    uiLayerViolations,
  };
}

export function evaluateUiBoundaries(
  scan: UiBoundaryScan,
  baseline: UiBoundariesBaseline,
  opts: { noDrafts?: boolean } = {},
): UiBoundaryCheckResult {
  const errors: string[] = [];

  for (const file of scan.uiFetchCalls) {
    errors.push(`[no-ui-fetch] ${file} calls fetch(); move HTTP transport to web/src/api/*`);
  }
  for (const v of scan.impureComponentExports) {
    errors.push(
      `[pure-components-barrel] ${v.file} is exported from web/src/components/index.ts but ${v.reason}`,
    );
  }
  for (const v of scan.impureApiModules) {
    errors.push(`[pure-api-layer] ${v.file} ${v.reason}`);
  }
  for (const v of scan.impureServiceModules) {
    errors.push(`[pure-services-layer] ${v.file} ${v.reason}`);
  }
  for (const v of scan.uiLayerViolations ?? []) {
    errors.push(`[ui-layer-direction] ${v.file}: ${v.reason}`);
  }

  for (const file of scan.tsxStoreImports) {
    errors.push(
      `[no-tsx-store] ${file} imports runtime store/* directly; move store orchestration to a Layer 2 controller hook (.ts) or pass props to a pure *View.tsx`,
    );
  }

  for (const file of scan.tsxApiImports) {
    errors.push(
      `[no-tsx-api] ${file} imports runtime api/* directly; move HTTP calls to a Layer 2 controller hook (.ts) or store action`,
    );
  }

  if (opts.noDrafts) {
    for (const file of scan.draftFiles ?? []) {
      errors.push(
        `[no-drafts] temporary Pre-Plan draft file ${file} must be promoted or removed before merging to main`,
      );
    }
  }

  const currentStore = new Set(scan.tsxStoreImports);
  const currentApi = new Set(scan.tsxApiImports);
  const removableStoreCount = baseline.tsxStoreImports.filter((f) => !currentStore.has(f)).length;
  const removableApiCount = baseline.tsxApiImports.filter((f) => !currentApi.has(f)).length;

  return { errors, removableStoreCount, removableApiCount };
}

export function tightenBaseline(
  scan: UiBoundaryScan,
  existing: UiBoundariesBaseline | null,
): { next: UiBoundariesBaseline; errors: string[] } {
  const next: UiBoundariesBaseline = {
    version: 1,
    tsxStoreImports: [...scan.tsxStoreImports].sort(),
    tsxApiImports: [...scan.tsxApiImports].sort(),
  };
  if (existing === null) return { next, errors: [] };
  const result = evaluateUiBoundaries(scan, existing);
  return { next, errors: result.errors };
}

function main(): void {
  const rootDir = resolve(dirname(import.meta.path), "..");
  const baselinePath = resolve(rootDir, "tools/ui-boundaries-baseline.json");
  const update = process.argv.includes("--update");
  const scan = scanUiBoundaries(rootDir);
  const existing: UiBoundariesBaseline | null = existsSync(baselinePath)
    ? (JSON.parse(readFileSync(baselinePath, "utf8")) as UiBoundariesBaseline)
    : null;

  if (update) {
    const { next, errors } = tightenBaseline(scan, existing);
    if (errors.length > 0) {
      for (const err of errors) console.error(err);
      console.error("refusing --update while new UI boundary violations exist; fix them first");
      process.exit(1);
    }
    writeFileSync(baselinePath, `${JSON.stringify(next, null, 2)}\n`);
    console.log(
      `updated tools/ui-boundaries-baseline.json (tsxStoreImports=${next.tsxStoreImports.length}, tsxApiImports=${next.tsxApiImports.length})`,
    );
    return;
  }

  if (existing === null) {
    console.error(
      "missing tools/ui-boundaries-baseline.json; generate with: bun tools/check-ui-boundaries.ts --update",
    );
    process.exit(1);
  }

  const noDrafts = process.argv.includes("--no-drafts") || process.env.COWBOY_NO_DRAFTS === "1";
  const result = evaluateUiBoundaries(scan, existing, { noDrafts });
  const draftCount = scan.draftFiles?.length ?? 0;
  if (result.errors.length > 0) {
    for (const err of result.errors) console.error(err);
    process.exit(1);
  }
  const removable = result.removableStoreCount + result.removableApiCount;
  if (removable > 0) {
    console.log(`ui boundaries ok; ${removable} baseline entries can be removed with --update`);
  } else {
    const draftNote =
      draftCount > 0 ? `, drafts=${draftCount} (promote or remove before merging main)` : "";
    console.log(
      `ui boundaries ok (0 ui fetch, 0 impure barrel exports, tsxStore=${scan.tsxStoreImports.length}, tsxApi=${scan.tsxApiImports.length}${draftNote})`,
    );
  }
}

if (import.meta.main) {
  main();
}
