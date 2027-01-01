import type { RenderItem } from "../derive";

// A backwards cursor does not say whether the first chunk starts a
// message. Keep it in the canonical timeline (and the device tail), but
// wait for its predecessor before mounting Markdown and message actions.
export function readableRows(rows: RenderItem[], complete: boolean): RenderItem[] {
  const first = rows[0];
  return !complete && first?.kind === "message" && first.role === "assistant"
    ? rows.slice(1)
    : rows;
}
