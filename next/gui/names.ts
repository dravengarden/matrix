import { record } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

// What a person reads instead of an account scope or a Machine ID. A name is only
// a label beside the ID: selections, requests and replies carry the ID.
function table(raw: unknown, kind: "accounts" | "machines"): ReadonlyMap<string, string> {
  const names = record(raw) && record(raw["display_names"]) ? raw["display_names"][kind] : undefined;
  return new Map(
    record(names)
      ? Object.entries(names).filter(
          (row): row is [string, string] => typeof row[1] === "string" && row[1] !== "",
        )
      : [],
  );
}

export const accountName = (raw: unknown, scope: string): string =>
  table(raw, "accounts").get(scope) ?? scope;

export const machineName = (raw: unknown, id: string): string =>
  table(raw, "machines").get(id) ?? id;

/** Rows for the page. Inside the adapter the label stays the scope. */
export const labelled = (raw: unknown, rows: readonly Json[]): Json[] =>
  rows.map((row) => {
    const scope = row["account_label"];
    return typeof scope === "string" ? { ...row, account_label: accountName(raw, scope) } : row;
  });
