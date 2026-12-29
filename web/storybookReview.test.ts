// Storybook Review adoption contract: the Storybook preview keeps every
// safe-area and standalone-display geometry rule of the app document, with a
// review counterpart the emulated device can drive, and the review keyboard
// stays below the app's unreliable-visualViewport guard.
import { readFile } from "node:fs/promises";
import { test } from "bun:test";
import { Glob } from "bun";
import { assert, assertEquals } from "../tools/test-assert.ts";
import { COWBOY_REVIEW_OPTIONS } from "../storybook/.storybook/reviewOptions.ts";
import { isUnreliableVisualViewport, UNRELIABLE_VIEWPORT_OVERLAP_RATIO } from "./src/keyboardGeometry";

interface CssRule {
  /** Enclosing at-rule preludes, outermost first. */
  media: string[];
  selector: string;
  declarations: Map<string, string>;
}

function styleText(html: string): string {
  return [...html.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)]
    .map((m) => m[1] ?? "")
    .join("\n")
    .replace(/\/\*[\s\S]*?\*\//g, "");
}

/** Minimal CSS block parser: style rules, nested in any number of at-rules. */
function parseRules(css: string, media: string[] = []): CssRule[] {
  const rules: CssRule[] = [];
  let i = 0;
  while (i < css.length) {
    const open = css.indexOf("{", i);
    if (open < 0) break;
    const prelude = css.slice(i, open).trim();
    let depth = 1;
    let j = open + 1;
    while (j < css.length && depth > 0) {
      if (css[j] === "{") depth++;
      else if (css[j] === "}") depth--;
      j++;
    }
    const body = css.slice(open + 1, j - 1);
    if (prelude.startsWith("@")) {
      rules.push(...parseRules(body, [...media, prelude]));
    } else {
      const declarations = new Map<string, string>();
      for (const decl of body.split(";")) {
        const colon = decl.indexOf(":");
        if (colon < 0) continue;
        declarations.set(
          decl.slice(0, colon).trim(),
          decl
            .slice(colon + 1)
            .trim()
            .replace(/\s+/g, " "),
        );
      }
      rules.push({ media, selector: prelude.replace(/\s+/g, " "), declarations });
    }
    i = j;
  }
  return rules;
}

const SAFE_AREA = /env\(\s*safe-area-inset-(top|right|bottom|left)/;

/** The review form of a value: each env(safe-area-inset-X…) behind --sbr-safe-X. */
function reviewValue(value: string): string {
  return value.replace(
    /env\(\s*safe-area-inset-(top|right|bottom|left)\s*(,\s*[^()]*?)?\s*\)/g,
    (whole, side: string) => `var(--sbr-safe-${side}, ${whole})`,
  );
}

const isStandalone = (rule: CssRule): boolean =>
  rule.media.some((m) => /display-mode:\s*standalone/.test(m));
const isHover = (rule: CssRule): boolean => rule.media.some((m) => /\(\s*(any-)?hover\s*:/.test(m));
const isRoot = (rule: CssRule): boolean => /^(:root|html)$/.test(rule.selector);

async function sources(): Promise<{ app: CssRule[]; preview: CssRule[] }> {
  const index = await readFile(new URL("./index.html", import.meta.url), "utf8");
  const head = await readFile(
    new URL("../storybook/.storybook/preview-head.html", import.meta.url),
    "utf8",
  );
  return { app: parseRules(styleText(index)), preview: parseRules(styleText(head)) };
}

test("every safe-area custom property in index.html has a review counterpart", async () => {
  const { app, preview } = await sources();
  const properties = app
    .filter((rule) => isRoot(rule) && rule.media.length === 0)
    .flatMap((rule) =>
      [...rule.declarations].filter(
        ([name, value]) => name.startsWith("--") && SAFE_AREA.test(value),
      ),
    );
  assert(properties.length > 0, "index.html publishes safe-area custom properties");
  for (const [name, value] of properties) {
    const counterpart = preview.find(
      (rule) => isRoot(rule) && rule.media.length === 0 && rule.declarations.has(name),
    );
    assert(counterpart, `preview-head.html declares ${name}`);
    assertEquals(
      counterpart.declarations.get(name),
      reviewValue(value),
      `${name} reads --sbr-safe-*`,
    );
  }
});

test("every standalone rule in index.html has a review counterpart", async () => {
  const { app, preview } = await sources();
  const standalone = app
    .filter(isStandalone)
    .filter((rule) => [...rule.declarations.values()].some((value) => SAFE_AREA.test(value)));
  assert(standalone.length > 0, "index.html keeps its standalone safe-area rule");
  for (const rule of standalone) {
    const review = preview.filter(
      (candidate) =>
        !isStandalone(candidate) &&
        /:root\[data-sbr-display-mode="?standalone"?\]/.test(candidate.selector),
    );
    for (const [name, value] of rule.declarations) {
      const expected = reviewValue(value);
      assert(
        preview.some((p) => isStandalone(p) && p.declarations.get(name) === expected),
        `preview-head.html keeps the standalone media rule for ${name}`,
      );
      assert(
        review.some((p) => p.declarations.get(name) === expected),
        `preview-head.html mirrors the standalone rule for ${name} on :root[data-sbr-display-mode=standalone]`,
      );
    }
  }
});

test("preview standalone and hover media rules are mirrored for review", async () => {
  const { preview } = await sources();
  for (const rule of preview.filter((r) => isStandalone(r) || isHover(r))) {
    const attribute = isStandalone(rule) ? "data-sbr-display-mode" : "data-sbr-surface";
    for (const [name, value] of rule.declarations) {
      assert(
        preview.some(
          (p) => p.selector.includes(`[${attribute}=`) && p.declarations.get(name) === value,
        ),
        `${rule.media.join(" ")} ${name} has a :root[${attribute}=…] counterpart`,
      );
    }
  }
});

test("the review keyboard detect ratio is the app's unreliable-viewport ratio", () => {
  assertEquals(COWBOY_REVIEW_OPTIONS.keyboardDetectRatio, 0.55);
  assertEquals(COWBOY_REVIEW_OPTIONS.keyboardDetectRatio, UNRELIABLE_VIEWPORT_OVERLAP_RATIO);
  // The boundary itself: the addon caps its overlap just below it.
  assertEquals(isUnreliableVisualViewport(1000, 1000 - 550), false);
  assertEquals(isUnreliableVisualViewport(1000, 1000 - 551), true);
});

test("the review options name Matrix's native shell flag and a valid leader", () => {
  assertEquals(COWBOY_REVIEW_OPTIONS.nativeShellFlag, "__cowboyNativeShell");
  assert(/^(?:(?:Control|Alt|Shift|Meta)\+)+[A-Za-z0-9]+$/.test(COWBOY_REVIEW_OPTIONS.leader));
});

// Main now checks for /stories/ imports. This branch still has the older preview too.
test("the page does not import Storybook code", async () => {
  const root = new URL("./src/", import.meta.url);
  const importsPreview = /\b(?:from|import)\s*\(?\s*["'][^"']*storybook/i;
  for (const file of new Glob("**/*.{ts,tsx,js,jsx}").scanSync(root.pathname)) {
    if (/\.(test|isolated)\.[^.]+$/.test(file)) continue;
    const source = await readFile(new URL(file, root), "utf8");
    const code = source.replace(/\/\*[\s\S]*?\*\/|^\s*\/\/[^\n]*/gm, " ");
    assert(!importsPreview.test(code), `web/src/${file} imports Storybook code`);
  }
});
