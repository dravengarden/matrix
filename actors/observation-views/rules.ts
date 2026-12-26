import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Binding,
  type T_Listing,
  type T_Read,
  type T_Observation,
} from "./contract.generated.ts";
import { limitError, select } from "./selection.ts";

function problem(error: string): T_Answer | Refusal {
  return decodeAnswer({ tag: "error", error });
}

function validId(value: unknown): value is string {
  return typeof value === "string" && /^[A-Za-z0-9._-]{1,128}$/.test(value);
}

function present(value: string | null | undefined): boolean {
  return value !== null && value !== undefined && value !== "null";
}

function header(
  binding: T_Binding,
  usage: T_Observation | undefined,
  refreshing: boolean,
): Readonly<Record<string, unknown>> {
  return {
    account: binding.account,
    label: binding.label,
    status: usage?.status ?? "unavailable",
    source: usage?.source ?? null,
    observed_at_ms: usage !== undefined && usage.observed > 0 ? usage.observed : null,
    refresh: usage?.refresh ?? null,
    refreshing,
    error: usage?.error ?? null,
  };
}

function usage(input: T_Listing | T_Read): T_Answer | Refusal {
  const observations = new Map<string, T_Observation>();
  for (const item of input.observations) {
    if (!observations.has(item.account)) observations.set(item.account, item);
  }
  const refreshing = new Set<string>(input.refreshing);
  const bindings = new Map<string, T_Binding>();
  for (const b of input.bindings) {
    if (!validId(b.account)) return new Refusal();
    if (!bindings.has(b.account)) bindings.set(b.account, b);
  }
  if (input.tag === "list") {
    const { after } = input.args;
    const limit = input.args.limit ?? 20;
    const error = limitError(limit, 100);
    if (error !== undefined) return problem(error);
    if (after !== undefined && !validId(after))
      return problem("invalid_argument: after must be an id string");
    const rows = [...bindings.values()]
      .filter((row) => after === undefined || row.account > after)
      .sort((a, b) => (a.account < b.account ? -1 : a.account > b.account ? 1 : 0));
    const accounts = rows.slice(0, limit).map((binding) => {
      const item = observations.get(binding.account);
      return {
        ...header(binding, item, refreshing.has(binding.account)),
        sections: {
          account: present(item?.profile),
          quota: present(item?.quota),
          activity: present(item?.activity),
        },
      };
    });
    return decodeAnswer({
      tag: "list",
      value: {
        accounts,
        next: rows.length > limit ? rows[limit - 1]?.account : null,
        next_refresh_at_ms: input.nextRefresh,
        refresh_interval_ms: input.interval,
      },
    });
  }
  const { account } = input.args;
  if (!validId(account)) return problem("invalid_argument: account must be an id string");
  const binding = bindings.get(account);
  if (binding === undefined) return problem("not_found");
  const section = input.args.section ?? "quota";
  if (section !== "quota" && section !== "account" && section !== "activity")
    return problem("invalid_argument: section must be quota, account or activity");
  const item = observations.get(account);
  const data =
    section === "account" ? item?.profile : section === "quota" ? item?.quota : item?.activity;
  const page = select(data ?? "null", input.args, false);
  if (page instanceof Refusal) return page;
  if (typeof page === "string") return problem(page);
  return decodeAnswer({
    tag: "read",
    value: {
      ...header(binding, item, refreshing.has(account)),
      section,
      available: present(data),
      page,
    },
  });
}

export function view(command: T_Command): T_Answer | Refusal {
  const [input] = command.facts;
  if (input === undefined) return new Refusal();
  switch (input.tag) {
    case "list":
    case "read":
      return usage(input);
    case "select":
    case "page": {
      const value = select(input.data, input.args, input.tag === "select");
      if (value instanceof Refusal) return value;
      return typeof value === "string" ? problem(value) : decodeAnswer({ tag: "page", value });
    }
  }
}
