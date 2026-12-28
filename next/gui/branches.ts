import { status } from "./actions.ts";
import type { T_Summary } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

// Only edges visible in the signed-in session list. Children take precedence
// over siblings at the same 50-row limit as the lineage endpoint.
export function branches(rows: readonly T_Summary[], session: string): Json[] {
  const source = rows.find((row) => row.session === session);
  if (source === undefined) return [];
  const result: Json[] = [];
  for (const parent of new Set([session, source.forked?.session])) {
    if (parent === undefined) continue;
    for (const row of rows) {
      if (row.session === session || row.forked?.session !== parent) continue;
      result.push({
        session_id: row.session,
        parent_session_id: parent,
        relation: parent === session ? "child" : "sibling",
        kind: "native_fork",
        title: row.title,
        provider: row.provider,
        status: status(row),
        trashed: row.trashed_ms !== undefined,
        created_at_ms: row.created_ms,
      });
      if (result.length === 50) return result;
    }
  }
  return result;
}
