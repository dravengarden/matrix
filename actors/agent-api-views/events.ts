import type { T_Event, T_Transcript, T_Tool } from "./contract.generated";

const kinds = ["user", "agent", "tool", "plan", "permission", "turn_end", "lifecycle"];
function normalize(kind: string): string {
  const name = kind.replace(/_message$/, "");
  if (name === "assistant") return "agent";
  if (name === "tool_call" || name === "tool_use") return "tool";
  return name;
}

function content(e: T_Event): string {
  switch (e.kind) {
    case "plan":
      return (e.entries ?? [])
        .map((x) => "[" + (x.status ?? "?") + "] " + (x.content ?? ""))
        .join("\n");
    case "lifecycle":
      return (e.text ?? "") + (e.detail === undefined ? "" : ": " + e.detail);
    case "user":
    case "agent":
      return e.block === undefined || e.block === "text" ? (e.text ?? "") : "[" + e.block + "]";
    default:
      return e.text ?? "";
  }
}

type Group = {
  readonly seq: number;
  readonly to: number;
  readonly kind: string;
  readonly text: string;
  readonly tool?: T_Tool;
};
function coalesce(window: readonly T_Event[], fold: boolean): readonly Group[] {
  const groups = new Array<Group>();
  const tools = new Map<string, number>();
  for (const e of window) {
    const kind = e.kind === "tool_call_update" ? "tool" : normalize(e.kind);
    if (!kinds.includes(kind)) continue;
    const last = groups.at(-1);
    if ((kind === "user" || kind === "agent") && last?.kind === kind) {
      groups[groups.length - 1] = { ...last, to: e.seq, text: last.text + content(e) };
      continue;
    }
    if (kind === "tool") {
      if (e.tool === undefined) continue;
      const i = tools.get(e.tool.id);
      const prior = i === undefined ? undefined : groups[i];
      if (fold && i !== undefined && prior !== undefined) {
        groups[i] = { ...prior, to: e.seq, tool: { ...prior.tool, ...e.tool } };
        continue;
      }
      if (e.kind === "tool_call_update" && e.tool.id === "") continue;
      tools.set(e.tool.id, groups.length);
      groups.push({ kind, seq: e.seq, to: e.seq, text: "", tool: e.tool });
    } else groups.push({ kind, seq: e.seq, to: e.seq, text: content(e) });
  }
  return groups;
}
function view(g: Group, chars: number) {
  const { text, ...rest } = g;
  if (text === "") return rest;
  const short = Array.from(text).slice(0, chars).join("");
  return { ...rest, text: short, ...(short.length < text.length ? { truncated: true } : {}) };
}

export function transcript(q: T_Transcript): unknown {
  const include = new Set<string>();
  for (const raw of q.kinds ?? kinds.slice(0, -1)) {
    const kind = normalize(raw);
    if (!kinds.includes(kind))
      return {
        error:
          "invalid_argument: kinds must be an array of " +
          kinds.join(", ") +
          "; " +
          JSON.stringify(raw) +
          " is not one",
      };
    include.add(kind);
  }
  const limit = q.limit ?? 20;
  if (limit > 100) return { error: "invalid_argument: limit must be an integer 0..=100" };
  if (limit === 0) return { error: "invalid_argument: limit must be 1..=100" };
  const chars = Math.min(q.chars ?? 400, 4000);
  if (chars === 0) return { error: "invalid_argument: chars must be an integer 1..=4000" };
  const visible = (x: Group): boolean => include.has(x.kind);
  const window = q.window;
  // Determine raw boundaries first. An update on a later page must not be
  // swallowed by a tool start outside the selected range.
  const groups = coalesce(window, false).filter(visible);
  let next = null;
  let selected: readonly T_Event[] = window;
  if (q.after !== undefined) {
    const extra = groups[limit];
    const cursor = extra === undefined ? window.at(-1)?.seq : Math.max(0, extra.seq - 1);
    if (cursor !== undefined) {
      selected = window.filter((x) => x.seq <= cursor);
      if (extra !== undefined || window.length === 2000) next = { after: cursor };
    }
  } else {
    const trimmed = groups.length > limit;
    const cursor = trimmed ? groups[groups.length - limit]?.seq : window[0]?.seq;
    if (cursor !== undefined) {
      selected = window.filter((x) => x.seq >= cursor);
      if (trimmed || !q.reachedStart) next = { before: cursor };
    }
  }
  const items = coalesce(selected, true)
    .filter(visible)
    .map((g) => view(g, chars));
  return {
    transcript: {
      items,
      more: next !== null,
      next,
      reached_start: q.reachedStart && next === null,
    },
  };
}
