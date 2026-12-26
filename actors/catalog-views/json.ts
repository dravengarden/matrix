import { Refusal } from "./contract.generated.ts";

export type ObjectValue = Readonly<Record<string, unknown>>;
export function object(value: unknown): value is ObjectValue {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function list(value: unknown): value is readonly unknown[] {
  return Array.isArray(value);
}

export function text(value: string): boolean {
  return (
    value.isWellFormed() &&
    value.normalize("NFC") === value &&
    !value.includes("\ufeff") &&
    !/\p{Cc}/u.test(value.replaceAll("\t", "").replaceAll("\n", ""))
  );
}

export function sensitive(value: string): boolean {
  return /-----BEGIN [A-Z ]*PRIVATE KEY|\$\{|\{\{|<placeholder>|change[_-]?me|bearer\s+\S+|sk-[A-Za-z0-9_-]{8,}|gh[pousr]_|github_pat_|AKIA[A-Z0-9]{16}|(?:password|secret|api[_-]?key|token)\s*[:=]|:\/\/[^/\s]+:[^/\s]+@/iu.test(
    value,
  );
}

// JSON.parse validates the grammar but drops duplicate members and integer spelling.
// Scan the original tokens, including escaped keys, before using the parsed object.
export function parse(source: string, portable = true): unknown {
  try {
    const value: unknown = JSON.parse(source);
    const scopes = [new Set<string>()];
    const tokens = /"(?:[^"\\]|\\.)*"\s*:?|[{}[\]]|-?\d+(?:\.\d+)?(?:[Ee][+-]?\d+)?/gu;
    for (const [token] of source.matchAll(tokens)) {
      if (token === "{" || token === "[") {
        if (scopes.length > 96) return new Refusal();
        scopes.push(new Set());
      } else if (token === "}" || token === "]") {
        scopes.pop();
      } else if (token.startsWith('"')) {
        const key = token.endsWith(":");
        const field: unknown = JSON.parse(key ? token.slice(0, -1) : token);
        if (
          typeof field !== "string" ||
          !field.isWellFormed() ||
          (portable && (!text(field) || sensitive(field)))
        )
          return new Refusal();
        const names = scopes.at(-1);
        if (key && names !== undefined) {
          if (names.has(field)) return new Refusal();
          names.add(field);
        }
      } else if (!/^-?\d+$/.test(token) || token === "-0" || !Number.isSafeInteger(Number(token))) {
        return new Refusal();
      }
    }
    return value;
  } catch {
    return new Refusal();
  }
}

// Keys follow UTF-16 code units, including supplementary characters. Sorting
// before Object.fromEntries would let JS reorder numeric-looking keys again.
export function canonical(value: unknown): string {
  if (list(value)) return "[" + value.map(canonical).join(",") + "]";
  if (object(value))
    return (
      "{" +
      Object.keys(value)
        .sort()
        .map((key) => JSON.stringify(key) + ":" + canonical(value[key]))
        .join(",") +
      "}"
    );
  return JSON.stringify(value ?? null);
}
