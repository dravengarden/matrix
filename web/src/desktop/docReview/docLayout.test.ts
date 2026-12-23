import { test } from "bun:test";
import { assert, assertEquals } from "../../../../tools/test-assert";
import { blockGap } from "./BilingualDocRows";
import { columnShares } from "./BilingualTable";

const block = (kind: "heading" | "paragraph" | "listItem", enMarkdown = "text") => ({
  kind,
  enMarkdown,
});
const em = (value: string) => Number.parseFloat(value);

test("sections separate, headings hold their text and a list reads as one", () => {
  const section = em(blockGap(block("heading", "## Two"), block("paragraph")));
  const sub = em(blockGap(block("heading", "### Three"), block("paragraph")));
  const body = em(blockGap(block("paragraph"), block("paragraph")));
  const afterHeading = em(blockGap(block("paragraph"), block("heading")));
  assert(section > sub && sub > body && body > afterHeading);
  assertEquals(blockGap(block("listItem"), block("listItem")), "0");
  assertEquals(blockGap(block("heading", "# One"), undefined), "0");
});

test("comparison columns follow the longest source cell within bounds", () => {
  const cell = (enMarkdown: string) => ({ from: 0, enMarkdown, translatable: true, blockHash: "" });
  const shares = columnShares([
    { header: true, cells: [cell("Key"), cell("Meaning")] },
    { header: false, cells: [cell("a"), cell("word ".repeat(100))] },
  ]);
  assertEquals(shares, [0.2, 0.8]);
});
