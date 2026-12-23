import { test } from "bun:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { estimatedTokens, parseDocument, segmentDocument } from "./blockSegmenter";

test("AST segmentation preserves headings, list items, GFM cells and opaque blocks", async () => {
  const source = [
    "---",
    "title: Review",
    "---",
    "",
    "# Main",
    "",
    "Opening [ref][link].[^foot]",
    "",
    "## Second",
    "",
    "- one",
    "  - nested",
    "- two",
    "",
    "| A | B |",
    "| --- | :---: |",
    "| a | b \\| c |",
    "",
    "```mermaid",
    "graph TD",
    "```",
    "",
    "    code",
    "",
    "$$",
    "x+y",
    "$$",
    "",
    "<div>raw</div>",
    "",
    "---",
    "",
    "[link]: https://example.test",
    "",
    "[^foot]: note",
    "    continuation",
  ].join("\n");
  const { blocks, definitions } = await segmentDocument(source);
  assert.deepEqual(
    blocks.map((b) => b.kind),
    [
      "frontmatter",
      "heading",
      "paragraph",
      "heading",
      "listItem",
      "listItem",
      "table",
      "code",
      "code",
      "math",
      "html",
      "thematicBreak",
      "definition",
      "definition",
    ],
  );
  const [first, , prose, , list, , table, , code, math] = blocks;
  assert.equal(first?.translatable, false);
  assert.equal(prose?.section, "Main");
  assert.equal(list?.section, "Main / Second");
  assert.equal(list?.enMarkdown, "- one\n  - nested");
  assert.equal(code?.enMarkdown, "    code");
  assert.equal(math?.enMarkdown, "$$\nx+y\n$$");
  assert.equal(math?.translatable, false);
  assert.deepEqual(
    table?.table?.map((row) => row.cells.map((c) => c.enMarkdown)),
    [
      ["A", "B"],
      ["a", "b \\| c"],
    ],
  );
  assert.equal(definitions[1]?.markdown, "[^foot]: note\n    continuation");
  for (const b of blocks) {
    assert.equal(b.blockHash, createHash("sha256").update(b.enMarkdown).digest("hex"));
    assert.ok(b.lineStart <= b.lineEnd);
  }
});

test("identical blocks receive source-order occurrences; fenced examples cannot become headings", async () => {
  const { blocks } = await segmentDocument("# A\n\nSame.\n\n```md\n# not a section\n```\n\nSame.");
  assert.equal(blocks[1]?.blockHash, blocks[3]?.blockHash);
  assert.equal(blocks[1]?.occurrence, 0);
  assert.equal(blocks[3]?.occurrence, 1);
  assert.equal(blocks[3]?.section, "A");
});

test("long prose splits deterministically at sentence boundaries without breaking inline code", () => {
  const sentence = "A normative requirement with `code.with.dots` remains readable. ";
  const text = sentence.repeat(300).trim();
  const a = parseDocument(text).blocks;
  assert.ok(a.length > 1);
  assert.deepEqual(a, parseDocument(text).blocks);
  assert.ok(a.every((b) => b.enMarkdown.endsWith(".") && estimatedTokens(b.enMarkdown) <= 1500));
  assert.equal(a.map((b) => b.enMarkdown).join(" "), text);
});

test("opaque nested code is not sent for translation and math doesn't swallow prose", () => {
  const { blocks } = parseDocument("- prose\n\n  ```js\n  code\n  ```\n\n$$x^2$$\n\nAfter.");
  assert.deepEqual(
    blocks.map((b) => [b.kind, b.translatable]),
    [
      ["listItem", false],
      ["math", false],
      ["paragraph", true],
    ],
  );
});

test("definitions inside list containers remain document-scoped", () => {
  const source = "- [dest]: https://example.test\n\nSee [destination][dest].";
  const parsed = parseDocument(source);
  assert.equal(parsed.blocks[0]?.translatable, false);
  assert.equal(parsed.definitions[0]?.markdown, "[dest]: https://example.test");
  assert.equal(parsed.definitions[0]?.index, 0);
});

test("units without words outside code, addresses and anchors are not translated", () => {
  const { blocks } = parseDocument(
    [
      "- Verified-by: `test:a.test.ts::a name`",
      "- <https://example.com/a>",
      "- `just verify` first",
      "- [guide](https://example.com/b)",
      "",
      "| Key | 12.5% |",
      "| --- | --- |",
      "| `id` | 3 |",
    ].join("\n"),
  );
  assert.deepEqual(
    blocks.slice(0, 4).map((b) => b.translatable),
    [false, false, true, true],
  );
  assert.deepEqual(
    blocks[4]?.table?.map((row) => row.cells.map((cell) => cell.translatable)),
    [
      [true, false],
      [false, false],
    ],
  );
});
