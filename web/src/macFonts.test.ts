import { expect, test } from "bun:test";
import { chromiumOnMac, installMacFonts, macFontRules } from "./macFonts";

test("only Chromium on macOS gets the rules", () => {
  expect(chromiumOnMac({ userAgentData: { platform: "macOS" } })).toBe(true);
  for (const of of [{}, { userAgentData: { platform: "Windows" } }, { userAgentData: { platform: "Android" } }]) {
    expect(chromiumOnMac(of)).toBe(false);
  }
  // No document here: it must return before it touches one.
  installMacFonts();
});

test("medium Chinese labels have a face of their own in every stack", () => {
  const rules = macFontRules(false, "data:,").split("\n");
  for (const family of ["Segoe UI", "ui-monospace", "SF Mono", "SFMono-Regular"]) {
    expect(rules.filter((rule) => rule.includes(`"${family}"`) && rule.includes("PingFangSC-Medium") && rule.includes("font-weight:451 589"))).toHaveLength(1);
  }
});

test("the parts of one family share their weights", () => {
  for (const sfMono of [false, true]) {
    const sets = new Map<string, Set<string>>();
    for (const rule of macFontRules(sfMono, "data:,").split("\n")) {
      const [, family = "", weight = "", source = ""] = /family:"([^"]+)";font-weight:([^;]+);src:(.{12})/.exec(rule) ?? [];
      const key = `${family} ${source}`;
      sets.set(key, (sets.get(key) ?? new Set()).add(weight));
    }
    expect([...new Set([...sets.values()].map((weights) => [...weights].join()))]).toHaveLength(1);
  }
});

test("an installed SF Mono is used instead of the font that stands in for it", () => {
  expect(macFontRules(false, "data:,")).toContain("data:,");
  const own = macFontRules(true, "data:,");
  expect(own).toContain('local("SFMono-Medium")');
  expect(own).not.toContain("data:,");
});
