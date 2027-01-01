import type { RenderItem } from "../derive";

// A backward cursor can split the oldest answer. Hide that fragment if a
// newer answer is readable. Otherwise show the latest text immediately and
// mark the uncertain edge without changing the Markdown or the saved text.
export function readableRows(rows: RenderItem[], complete: boolean): RenderItem[] {
  const first = rows[0];
  if (complete || first?.kind !== "message" || first.role !== "assistant") return rows;
  if (rows.some((row, i) => i > 0 && row.kind === "message" && row.role === "assistant"))
    return rows.slice(1);
  return [{ ...first, partialStart: true }, ...rows.slice(1)];
}
