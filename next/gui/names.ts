import { array, decodeId, record, Refusal } from "../crates/service/contract.generated.ts";
import type { Json } from "./wire.ts";

// The page prints the ID of a Machine and the label of an account. A setting of
// the service can name both for a person. The label is only text. The Machine
// name takes the place of the ID inside the page, so it changes at this border,
// and every request leaves with the ID the service knows.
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

/** Rows for the page. Inside the adapter the label stays the scope. */
export const labelled = (raw: unknown, rows: readonly Json[]): Json[] =>
  rows.map((row) => {
    const scope = row["account_label"];
    return typeof scope === "string" ? { ...row, account_label: accountName(raw, scope) } : row;
  });

export class Names {
  #shown: ReadonlyMap<string, string> = new Map();
  #real: ReadonlyMap<string, string> = new Map();

  learn(raw: unknown): void {
    const names = table(raw, "machines");
    const real = new Map([...names].map(([id, name]) => [name, id]));
    // One unclear name could send a command to another Machine.
    const taken = new Set<unknown>(
      record(raw)
        ? ["accounts", "projects"].flatMap((key) => {
            const rows = raw[key];
            return array(rows) ? rows.filter(record).map((row) => row["machine"]) : [];
          })
        : [],
    );
    const clear =
      real.size === names.size &&
      [...names].every(
        ([id, name]) =>
          name === id ||
          (!(decodeId(name) instanceof Refusal) && !taken.has(name) && !names.has(name)),
      );
    this.#shown = clear ? names : new Map();
    this.#real = clear ? real : new Map();
  }

  #swap(value: unknown, names: ReadonlyMap<string, string>): unknown {
    return typeof value === "string" ? (names.get(value) ?? value) : value;
  }
  #rows(rows: unknown, names: ReadonlyMap<string, string>): unknown {
    return array(rows)
      ? rows.map((row) =>
          record(row) && "machine" in row
            ? { ...row, machine: this.#swap(row["machine"], names) }
            : row,
        )
      : rows;
  }
  #list(rows: unknown, names: ReadonlyMap<string, string>): unknown {
    return array(rows) ? rows.map((row) => this.#swap(row, names)) : rows;
  }
  #settings(rows: unknown, names: ReadonlyMap<string, string>): unknown {
    return array(rows)
      ? rows.map((row) =>
          record(row) && (row["field"] === "machine" || row["field"] === "runtime_machine")
            ? { ...row, value: this.#swap(row["value"], names) }
            : row,
        )
      : rows;
  }

  #layout(row: Json, key: string, names: ReadonlyMap<string, string>): Json {
    const values = row[key];
    return record(values) && "machine_order" in values
      ? { ...row, [key]: { ...values, machine_order: this.#list(values["machine_order"], names) } }
      : row;
  }

  /** The answer of the service in the names of the page. */
  shown(path: string, raw: unknown): unknown {
    if (path === "/v1/projects") this.learn(raw);
    const names = this.#shown;
    if (names.size === 0 || !record(raw)) return raw;
    switch (path) {
      case "/v1/projects":
        return {
          ...raw,
          accounts: this.#rows(raw["accounts"], names),
          projects: this.#rows(raw["projects"], names),
          ...("selection_review" in raw
            ? { selection_review: this.#list(raw["selection_review"], names) }
            : {}),
        };
      case "/v1/settings/machines":
        return { ...raw, machines: this.#rows(raw["machines"], names) };
      case "/v1/settings/capacity":
        return { ...raw, capacity: this.#rows(raw["capacity"], names) };
      case "/v1/settings/layout": {
        const key = record(raw["preferences"]) ? "preferences" : "current";
        const saved = raw[key];
        return record(saved) ? { ...raw, [key]: this.#layout(saved, "values", names) } : raw;
      }
      case "/v1/extension-management": {
        const machines = raw["machines"];
        return record(machines)
          ? {
              ...raw,
              machines: Object.fromEntries(
                Object.entries(machines).map(([id, row]) => [names.get(id) ?? id, row]),
              ),
            }
          : raw;
      }
      case "/v1/folders":
        return array(raw["folders"])
          ? {
              ...raw,
              folders: raw["folders"].map((row) =>
                record(row) && "defaults" in row
                  ? { ...row, defaults: this.#settings(row["defaults"], names) }
                  : row,
              ),
            }
          : raw;
      case "/v1/handoff":
      case "/v1/commands":
      case "/v1/commands/retry":
        return "machine" in raw ? { ...raw, machine: this.#swap(raw["machine"], names) } : raw;
      default:
        return raw;
    }
  }

  #address(path: string): string {
    const [, root, kind, machine, ...rest] = path.split("/");
    return root === "v1" && kind === "extension-management" && machine !== undefined
      ? ["", root, kind, this.#real.get(machine) ?? machine, ...rest].join("/")
      : path;
  }
  #body(path: string, text: string): string {
    if (path !== "/v1/handoff" && path !== "/v1/folders" && path !== "/v1/settings/layout")
      return text;
    const raw: unknown = JSON.parse(text);
    if (!record(raw)) return text;
    if (path === "/v1/handoff")
      return "machine" in raw
        ? JSON.stringify({ ...raw, machine: this.#swap(raw["machine"], this.#real) })
        : text;
    if (path === "/v1/settings/layout")
      return JSON.stringify(this.#layout(raw, "changes", this.#real));
    const change = raw["change"];
    if (!record(change)) return text;
    const key = "values" in change ? "values" : "defaults";
    return key in change
      ? JSON.stringify({
          ...raw,
          change: { ...change, [key]: this.#settings(change[key], this.#real) },
        })
      : text;
  }

  /** `fetch` for the page. Requests of another kind pass as they are. */
  wrap(fetch: Fetch): Fetch {
    return async (input, init) => {
      if (typeof input !== "string" || !input.startsWith("/v1/")) return fetch(input, init);
      if (this.#real.size === 0 && input !== "/v1/projects") return fetch(input, init);
      const body = init?.body;
      const reply = await fetch(
        this.#address(input),
        typeof body === "string" ? { ...init, body: this.#body(input, body) } : init,
      );
      if (!TRANSLATED.has(input)) return reply;
      // An info answer is the only command which names a Machine.
      if (input.startsWith("/v1/commands") && !(typeof body === "string" && INFO.test(body)))
        return reply;
      if (!reply.headers.get("content-type")?.includes("json")) return reply;
      const raw: unknown = await reply
        .clone()
        .json()
        .catch(() => undefined);
      if (raw === undefined) return reply;
      const shown = this.shown(input, raw);
      if (shown === raw) return reply;
      const headers = new Headers(reply.headers);
      headers.delete("content-length");
      headers.delete("content-encoding");
      return new Response(JSON.stringify(shown), { status: reply.status, headers });
    };
  }
}

type Fetch = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
const INFO = /"tag":"info"/;
const TRANSLATED: ReadonlySet<string> = new Set([
  "/v1/projects",
  "/v1/settings/machines",
  "/v1/settings/capacity",
  "/v1/settings/layout",
  "/v1/extension-management",
  "/v1/folders",
  "/v1/handoff",
  "/v1/commands",
  "/v1/commands/retry",
]);
