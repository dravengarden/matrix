import type { SyntaxNode } from "@lezer/common";
import { GFM, parser, type MarkdownConfig } from "@lezer/markdown";

export type BlockKind =
  | "heading"
  | "paragraph"
  | "listItem"
  | "blockquote"
  | "table"
  | "code"
  | "math"
  | "html"
  | "thematicBreak"
  | "frontmatter"
  | "definition";

export interface TableCellSource {
  /** UTF-16 offset of `enMarkdown` in the document. */
  from: number;
  enMarkdown: string;
  align?: "left" | "center" | "right";
  translatable: boolean;
}

export interface TableSource {
  header: boolean;
  cells: TableCellSource[];
}

interface BlockSource {
  index: number;
  section: string;
  kind: BlockKind;
  /** UTF-16 offset of `enMarkdown` in the document. */
  from: number;
  enMarkdown: string;
  lineStart: number;
  lineEnd: number;
  translatable: boolean;
  table?: TableSource[];
}

export interface DocumentCell extends TableCellSource {
  blockHash: string;
}

export interface DocumentBlock extends Omit<BlockSource, "table"> {
  blockHash: string;
  occurrence: number;
  table?: { header: boolean; cells: DocumentCell[] }[];
}

export interface DocumentDefinition {
  markdown: string;
  footnote?: string;
  index: number;
}

export interface ParsedDocument {
  blocks: BlockSource[];
  definitions: DocumentDefinition[];
}

export interface SegmentedDocument {
  blocks: DocumentBlock[];
  definitions: DocumentDefinition[];
}

function children(node: SyntaxNode): SyntaxNode[] {
  const nodes: SyntaxNode[] = [];
  for (let child = node.firstChild; child; child = child.nextSibling) nodes.push(child);
  return nodes;
}

// Use the existing CommonMark/GFM AST dependency (also used by CodeMirror).
// Extend only block grammars that GFM's Lezer parser doesn't implement.
function documentExtensions(text: string, frontmatter: boolean): MarkdownConfig {
  const front = frontmatter && /^(?:\uFEFF)?---[ \t]*\r?\n[\s\S]*?^---[ \t]*(?=\r?$)/m.exec(text);
  return {
    defineNodes: ["DocFrontmatter", "DisplayMath", "FootnoteDefinition"].map((name) => ({
      name,
      block: true,
    })),
    parseBlock: [
      {
        name: "DocFrontmatter",
        before: "HorizontalRule",
        parse(cx) {
          if (!front || front.index !== 0 || cx.lineStart !== 0) return false;
          const end = front[0].length;
          while (cx.lineStart < end && cx.nextLine()) {
            /* advance */
          }
          cx.addElement(cx.elt("DocFrontmatter", 0, end));
          return true;
        },
      },
      {
        name: "DisplayMath",
        before: "FencedCode",
        parse(cx, line) {
          const match = /^\$\$(?!\$)/.exec(line.text.slice(line.pos));
          if (!match || line.indent - line.baseIndent >= 4) return false;
          const start = cx.lineStart + line.pos;
          const inlineEnd = line.text
            .slice(line.pos + 2)
            .trimEnd()
            .endsWith("$$");
          if (!inlineEnd) {
            while (cx.nextLine()) {
              if (/^\s*\$\$\s*$/.test(line.text)) break;
            }
          }
          if (inlineEnd || /^\s*\$\$\s*$/.test(line.text)) cx.nextLine();
          cx.addElement(cx.elt("DisplayMath", start, cx.prevLineEnd()));
          return true;
        },
        endLeaf(_cx, line) {
          return /^\s*\$\$(?!\$)/.test(line.text);
        },
      },
      {
        name: "FootnoteDefinition",
        before: "LinkReference",
        parse(cx, line) {
          if (!/^\[\^[^\]\n]+\]:/.test(line.text.slice(line.pos))) return false;
          const start = cx.lineStart + line.pos;
          while (cx.nextLine()) {
            if (line.indent - line.baseIndent >= 4 && line.text.trim()) continue;
            if (!line.text.trim() && /^ {4}|^\t/.test(cx.peekLine())) continue;
            break;
          }
          cx.addElement(cx.elt("FootnoteDefinition", start, cx.prevLineEnd()));
          return true;
        },
      },
    ],
  };
}

function descendants(node: SyntaxNode, predicate: (child: SyntaxNode) => boolean): boolean {
  return predicate(node) || children(node).some((child) => descendants(child, predicate));
}

const KINDS: Record<string, BlockKind> = {
  Paragraph: "paragraph",
  ListItem: "listItem",
  Blockquote: "blockquote",
  Table: "table",
  FencedCode: "code",
  CodeBlock: "code",
  DisplayMath: "math",
  HTMLBlock: "html",
  CommentBlock: "html",
  ProcessingInstructionBlock: "html",
  HorizontalRule: "thematicBreak",
  DocFrontmatter: "frontmatter",
  LinkReference: "definition",
  FootnoteDefinition: "definition",
};
const isHeading = (node: SyntaxNode) => /^(ATX|Setext)Heading[1-6]$/.test(node.name);
const kindOf = (node: SyntaxNode): BlockKind =>
  isHeading(node) ? "heading" : (KINDS[node.name] ?? "paragraph");
function opaque(node: SyntaxNode): boolean {
  return ["code", "math", "html", "thematicBreak", "frontmatter", "definition"].includes(
    kindOf(node),
  );
}

/** Whether anything outside code, addresses and verification anchors is
 * written in words. A unit without any has nothing to translate. */
export function hasProse(markdown: string): boolean {
  return /\p{L}/u.test(
    markdown
      .replace(/(`+)(?!`)[\s\S]*?(?<!`)\1(?!`)/g, " ")
      .replace(/\]\([^)\s]*\)/g, "]")
      .replace(/<?https?:\/\/[^\s>)]+>?/g, " ")
      .replace(/^\s*[-*+]?\s*Verified-by:/gm, " "),
  );
}

function tableRows(text: string, node: SyntaxNode): TableSource[] {
  const rows = children(node).filter((n) => n.name === "TableHeader" || n.name === "TableRow");
  const width = rows[0]?.getChildren("TableCell").length ?? 0;
  const delimiter = children(node).find((n) => n.name === "TableDelimiter");
  const alignments = delimiter
    ? text
        .slice(delimiter.from, delimiter.to)
        .trim()
        .replace(/^\|/, "")
        .replace(/\|$/, "")
        .split("|")
        .map((part) => {
          const marker = part.trim();
          return marker.startsWith(":") && marker.endsWith(":")
            ? ("center" as const)
            : marker.endsWith(":")
              ? ("right" as const)
              : ("left" as const);
        })
    : [];

  return rows.map((row) => {
    const cells = row.getChildren("TableCell");
    return {
      header: row.name === "TableHeader",
      // GFM ignores surplus cells and fills missing cells.
      cells: Array.from({ length: width }, (_, i) => {
        const cell = cells[i];
        const enMarkdown = cell ? text.slice(cell.from, cell.to) : "";
        const align = alignments[i];
        return {
          from: cell?.from ?? row.to,
          enMarkdown,
          translatable: hasProse(enMarkdown),
          ...(align ? { align } : {}),
        };
      }),
    };
  });
}

/** References are document-scoped even when defined inside a list or quote.
 * Lezer positions retain the original container prefixes on continuation lines.
 * The top-level renderer gets the definition without quote/list indentation. */
function collectDefinitions(text: string, node: SyntaxNode, index: number): DocumentDefinition[] {
  if (kindOf(node) === "definition") {
    const markdown = text.slice(node.from, node.to).replace(/\r?\n[ \t]*(?:>[ \t]?)+/g, "\n");
    const footnote = /^\s*\[\^([^\]]+)\]:/.exec(markdown)?.[1];
    return [{ index, markdown, ...(footnote ? { footnote } : {}) }];
  }
  return children(node).flatMap((child) => collectDefinitions(text, child, index));
}

const encoder = new TextEncoder();
/** A conservative, deterministic UTF-8 token estimate; not a model tokenizer. */
export const estimatedTokens = (text: string) => Math.ceil(encoder.encode(text).length / 3);
const MAX_TOKENS = 1500;

/** Split only at sentence/whitespace boundaries outside inline syntax. A
 * protected oversize span is kept intact rather than corrupting Markdown. */
function proseRanges(text: string, node: SyntaxNode, start: number): [number, number][] {
  const source = text.slice(start, node.to);
  if (estimatedTokens(source) <= MAX_TOKENS) return [[start, node.to]];
  const protectedRanges: [number, number][] = [];
  function collect(parent: SyntaxNode) {
    for (const child of children(parent)) {
      if (
        [
          "Link",
          "Image",
          "InlineCode",
          "Emphasis",
          "StrongEmphasis",
          "Strikethrough",
          "HTMLTag",
          "Escape",
          "Autolink",
        ].includes(child.name)
      ) {
        protectedRanges.push([child.from, child.to]);
      } else collect(child);
    }
  }
  collect(node);
  const safe = (position: number) =>
    !protectedRanges.some(([a, b]) => a < position && position < b);
  let offset = 0,
    bytes = 0;
  const boundaries = [...source.matchAll(/\s+/g)].flatMap((m) => {
    const position = m.index!;
    bytes += encoder.encode(source.slice(offset, position)).length;
    const before = bytes;
    bytes += encoder.encode(m[0]).length;
    offset = position + m[0].length;
    const at = start + position,
      after = start + offset;
    return safe(at) && safe(after)
      ? [{ at, after, before, bytes, sentence: /[.!?。！？]/.test(source[position - 1] ?? "") }]
      : [];
  });
  const totalBytes = bytes + encoder.encode(source.slice(offset)).length;
  const ranges: [number, number][] = [];
  let from = start,
    fromBytes = 0,
    candidate = 0;
  while (Math.ceil((totalBytes - fromBytes) / 3) > MAX_TOKENS) {
    while (candidate < boundaries.length && boundaries[candidate]!.at <= from) candidate++;
    let end = candidate;
    while (end < boundaries.length && boundaries[end]!.before - fromBytes <= MAX_TOKENS * 3) end++;
    const cut =
      boundaries.slice(candidate, end).findLast((b) => b.sentence) ??
      boundaries[end - 1] ??
      boundaries[candidate];
    if (!cut || cut.at <= from) break;
    ranges.push([from, cut.at]);
    from = cut.after;
    fromBytes = cut.bytes;
  }
  if (from < node.to) ranges.push([from, node.to]);
  return ranges;
}

function lineLookup(text: string) {
  const starts = [0, ...Array.from(text.matchAll(/\r\n|\r|\n/g), (m) => m.index! + m[0].length)];
  return (offset: number) => {
    let lo = 0,
      hi = starts.length;
    while (lo + 1 < hi) {
      const mid = (lo + hi) >>> 1;
      if (starts[mid]! <= offset) lo = mid;
      else hi = mid;
    }
    return { line: lo + 1, start: starts[lo]! };
  };
}

export function parseDocument(text: string, frontmatter = true): ParsedDocument {
  const tree = parser.configure([GFM, documentExtensions(text, frontmatter)]).parse(text);
  const locate = lineLookup(text);
  const sections: string[] = [];
  const blocks: BlockSource[] = [];
  const definitions: DocumentDefinition[] = [];
  function emit(node: SyntaxNode) {
    const kind = kindOf(node);
    const start = locate(node.from).start;
    // Preserve indentation, especially for indented code and list markers.
    const from = /^\s*$/.test(text.slice(start, node.from)) ? start : node.from;
    const markdown = text.slice(from, node.to);
    if (kind === "heading") {
      const depth = Number(node.name.at(-1));
      const title = markdown
        .replace(/^\s*#{1,6}\s*/, "")
        .replace(/\s+#+\s*$/, "")
        .replace(/\r?\n[=-]+\s*$/, "")
        .trim();
      sections.length = depth - 1;
      sections.push(title);
    }
    // Mixed list/quote containers holding opaque descendants stay intact.
    const translatable =
      !descendants(node, (child) => opaque(child) || (child !== node && child.name === "Table")) &&
      hasProse(markdown);
    const ranges =
      translatable && kind !== "table"
        ? proseRanges(text, node, from)
        : [[from, node.to] as [number, number]];
    for (const [a, b] of ranges) {
      const index = blocks.length;
      const enMarkdown = text.slice(a, b);
      blocks.push({
        index,
        section: sections.filter(Boolean).join(" / ") || "Document",
        kind,
        from: a,
        enMarkdown,
        lineStart: locate(a).line,
        lineEnd: locate(Math.max(a, b - 1)).line,
        translatable,
        ...(kind === "table" ? { table: tableRows(text, node) } : {}),
      });
      if (!translatable && a === from) definitions.push(...collectDefinitions(text, node, index));
    }
  }
  for (const node of children(tree.topNode)) {
    if (node.name === "BulletList" || node.name === "OrderedList") {
      for (const item of node.getChildren("ListItem")) emit(item);
    } else emit(node);
  }
  return { blocks, definitions };
}

export async function blockDigest(markdown: string): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", encoder.encode(markdown)));
  return [...digest].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export async function hashDocument(parsed: ParsedDocument): Promise<SegmentedDocument> {
  const occurrences = new Map<string, number>();
  // Sequence occurrences in source order, not crypto completion order.
  const hashed = await Promise.all(
    parsed.blocks.map(async ({ table, ...block }) => ({
      ...block,
      blockHash: await blockDigest(block.enMarkdown),
      ...(table
        ? {
            table: await Promise.all(
              table.map(async (row) => ({
                header: row.header,
                cells: await Promise.all(
                  row.cells.map(async (cell) => ({
                    ...cell,
                    blockHash: await blockDigest(cell.enMarkdown),
                  })),
                ),
              })),
            ),
          }
        : {}),
    })),
  );
  const blocks = hashed.map((block) => {
    const occurrence = occurrences.get(block.blockHash) ?? 0;
    occurrences.set(block.blockHash, occurrence + 1);
    return { ...block, occurrence };
  });
  return { blocks, definitions: parsed.definitions };
}

export const segmentDocument = (text: string, frontmatter = true) =>
  hashDocument(parseDocument(text, frontmatter));
