import {
  decodeAnswer,
  Refusal,
  type T_Answer,
  type T_Command,
  type T_Describe,
} from "./contract.generated.ts";

const visible = new Set([
  "command",
  "cmd",
  "description",
  "path",
  "file_path",
  "filePath",
  "cwd",
  "directory",
  "query",
  "pattern",
  "question",
  "action",
  "operation",
]);

function truncate(text: string, limit: number): string {
  return Array.from(text).slice(0, limit).join("");
}

function first(text: string): string {
  const line = text.split(/[\r\n\u0085\u2028\u2029]/u, 1)[0] ?? "";
  const chars = Array.from(line);
  const visibleChar = (char: string) => /\P{White_Space}/u.test(char);
  const start = chars.findIndex(visibleChar);
  return start < 0
    ? ""
    : chars.slice(start, Math.min(start + 120, chars.findLastIndex(visibleChar) + 1)).join("");
}

function describe(fact: T_Describe) {
  const title = first(fact.title ?? (fact.question ? "Question" : "Permission requested"));
  const field = fact.first;
  let summary = title;
  if (field !== undefined) {
    const name = first(field.name);
    const line =
      visible.has(field.name) && field.value !== undefined
        ? name + ": " + first(field.value)
        : name;
    if (line !== "") summary = truncate(title + "\n" + line, 240);
  }
  const options = fact.options.flatMap((o) =>
    o.optionId !== undefined && o.name !== undefined && o.kind !== undefined
      ? [{ id: o.optionId, label: o.name, kind: o.kind }]
      : [],
  );
  return { title, summary, options };
}

export function view(command: T_Command): T_Answer | Refusal {
  const fact = command.facts[0];
  if (fact === undefined) return new Refusal();
  switch (fact.tag) {
    case "describe":
      return decodeAnswer({ tag: fact.tag, input: describe(fact) });
    case "counts": {
      const live = new Map(fact.requests.map((row) => [row.id, row.question]));
      let approvals = 0;
      let questions = 0;
      let other = 0;
      for (const question of live.values()) {
        if (question === null) other++;
        else if (question) questions++;
        else approvals++;
      }
      return decodeAnswer({ tag: fact.tag, summary: { approvals, questions, other } });
    }
  }
}
