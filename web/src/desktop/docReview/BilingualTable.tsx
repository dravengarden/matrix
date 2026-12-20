import { Box } from "@mui/material";
import type { ReadingMode } from "./annotations";
import type { DocumentBlock } from "./blockSegmenter";
import { BlockMarkdown, TranslatedCell, type BlockRenderContext } from "./BlockMarkdown";
import { blockTranslation, cellId, type TranslationResults } from "./translationModel";

/** Shared column shares for both languages, from the longest source cell: a
 * one-word column must not take as much of a comparison as a sentence. */
export function columnShares(rows: NonNullable<DocumentBlock["table"]>): number[] {
  const columns = rows[0]?.cells.length ?? 0;
  const weights = Array.from({ length: columns }, (_, c) =>
    Math.min(48, Math.max(12, ...rows.map((row) => row.cells[c]?.enMarkdown.length ?? 0))),
  );
  const total = weights.reduce((sum, weight) => sum + weight, 0);
  return weights.map((weight) => weight / total);
}

/** One actual table in both layouts. Wide pairs EN/ZH in equal column
 * groups; narrow interleaves rows in the same column grid, including headers.
 * No detached pipe strings or independent auto-sized sibling tables. */
export function BilingualTable({
  block,
  mode,
  wide,
  results,
  context,
  retry,
}: {
  block: DocumentBlock;
  mode: ReadingMode;
  wide: boolean;
  results: TranslationResults;
  context: BlockRenderContext;
  retry: () => void;
}) {
  const rows = block.table ?? [];
  const columns = rows[0]?.cells.length ?? 0;
  if (!columns) return <BlockMarkdown text={block.enMarkdown} context={context} />;
  const paired = mode === "bilingual" && wide;
  const shares = paired ? columnShares(rows) : [];
  const rowCells = (row: NonNullable<DocumentBlock["table"]>[number], r: number, zh: boolean) =>
    row.cells.map((cell, c) => {
      const Cell = row.header ? "th" : "td";
      return (
        <Cell
          key={`${zh ? "zh" : "en"}-${c}`}
          lang={zh ? "zh-CN" : "en"}
          style={cell.align ? { textAlign: cell.align } : undefined}
          {...(row.header ? { scope: "col" } : {})}
        >
          {zh && cell.translatable ? (
            <TranslatedCell
              enMarkdown={cell.enMarkdown}
              state={blockTranslation(results, cellId(block.index, r, c))}
              context={context}
              retry={retry}
              englishVisible={mode === "bilingual"}
            />
          ) : (
            <BlockMarkdown text={cell.enMarkdown} context={context} />
          )}
        </Cell>
      );
    });
  const rowElements = (row: NonNullable<DocumentBlock["table"]>[number], r: number) =>
    paired ? (
      <tr key={r} data-doc-table-row={r}>
        {rowCells(row, r, false)}
        {rowCells(row, r, true)}
      </tr>
    ) : mode === "bilingual" ? (
      [
        <tr key={`${r}-en`} data-doc-table-row={r}>
          {rowCells(row, r, false)}
        </tr>,
        <tr key={`${r}-zh`} data-translation-row data-doc-table-row={r}>
          {rowCells(row, r, true)}
        </tr>,
      ]
    ) : (
      <tr key={r} data-doc-table-row={r}>
        {rowCells(row, r, mode === "zh")}
      </tr>
    );
  return (
    <Box
      sx={{
        minWidth: 0,
        overflowX: "auto",
        border: "1px solid",
        borderColor: "divider",
        borderRadius: 1,
        fontSize: "0.9em",
        lineHeight: 1.5,
        "& table": {
          // A comparison needs equal language columns; one language sizes each
          // column by its content and scrolls instead of splitting words.
          tableLayout: paired ? "fixed" : "auto",
          width: "100%",
          borderCollapse: "separate",
          borderSpacing: 0,
        },
        "& th, & td": {
          px: "0.9em",
          py: "0.55em",
          textAlign: "left",
          verticalAlign: "top",
          overflowWrap: paired ? "anywhere" : "break-word",
        },
        "& [data-md-root]": paired ? {} : { wordBreak: "normal", overflowWrap: "break-word" },
        "& tr > * + *": { borderLeft: "1px solid", borderLeftColor: "divider" },
        "& thead tr + tr > *, & tbody tr > *": {
          borderTop: "1px solid",
          borderTopColor: "divider",
        },
        "& th": { bgcolor: "action.hover", fontWeight: 620 },
        "& [data-translation-row] > *": { bgcolor: "action.hover", borderTopStyle: "dashed" },
      }}
    >
      <table aria-label="Document table">
        {paired && (
          <colgroup>
            {[...shares, ...shares].map((share, i) => (
              <col key={i} style={{ width: `${share * 50}%` }} />
            ))}
          </colgroup>
        )}
        <thead>
          {paired && (
            <tr>
              <th colSpan={columns} scope="colgroup">
                EN
              </th>
              <th colSpan={columns} scope="colgroup">
                ZH
              </th>
            </tr>
          )}
          {rows[0] && rowElements(rows[0], 0)}
        </thead>
        <tbody>{rows.slice(1).map((row, i) => rowElements(row, i + 1))}</tbody>
      </table>
    </Box>
  );
}
