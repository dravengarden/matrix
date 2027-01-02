import { array, record } from "../crates/service/contract.generated.ts";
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

const rows = (raw: unknown): readonly Json[] =>
  record(raw) && array(raw["accounts"]) ? raw["accounts"].filter(record) : [];

/** Where one sign-in serves several Machines, each has a scope of its own. A
 *  person reads and chooses only the account that they all belong to. */
export function accountOf(raw: unknown, scope: string): string {
  const name = rows(raw).find((a) => a["scope"] === scope)?.["account"];
  return typeof name === "string" ? name : scope;
}

/** The scope of an account on one Machine. The service checks what is sent. */
export function placeOf(raw: unknown, account: string, machine: unknown): string {
  const own = rows(raw).filter((a) => (a["account"] ?? a["scope"]) === account);
  const place = (own.find((a) => a["machine"] === machine) ??
    own.find((a) => array(a["hands"]) && a["hands"].includes(machine)))?.["scope"];
  return typeof place === "string" ? place : account;
}

export function accountName(raw: unknown, scope: string): string {
  const account = accountOf(raw, scope);
  return table(raw, "accounts").get(account) ?? account;
}

export function machineName(raw: unknown, id: string): string {
  const name = table(raw, "machines").get(id);
  if (name !== undefined && name !== id) return name;
  // Older inventories name the browser on the account, without publishing
  // its host. Only prettify the label. Never infer permissions from an ID.
  const browser = /(?:^|[-_])browser(?:[-_](\d+))?$/i.exec(id);
  if (browser !== null && rows(raw).some(a => a["machine_browser"] === true) &&
      !rows(raw).some(a => a["machine"] === id)) {
    const label = /^zh/i.test(globalThis.navigator?.language ?? "") ? "登录浏览器" : "Sign-in browser";
    return browser[1] === undefined ? label : label + " " + browser[1];
  }
  return id;
}

/** Rows for the page. Inside the adapter the label stays the scope. */
export const labelled = (raw: unknown, rows: readonly Json[]): Json[] =>
  rows.map((row) => {
    const scope = row["account_label"];
    return typeof scope === "string" ? { ...row, account_label: accountName(raw, scope) } : row;
  });
