import type { ElicitationField, ElicitationValues } from "./elicitation";
import { joinedSession } from "./joinedSession";
import { readDualStorage, safeSessionStorage, writeDualStorage } from "./storageCompat";

// Tab-local, so answers in two windows cannot replace each other. Worker
// request IDs can restart at one. The transcript position never does.
export function questionKey(
  session: string,
  request: string,
  seq: number | undefined,
  fields: readonly ElicitationField[],
) {
  if (!joinedSession(session) || !seq || seq < 1 || !fields.length || fields.some((f) => f.secret))
    return undefined;
  return "matrix:question:" + JSON.stringify([session, request, seq]);
}

export function saveQuestion(key: string | undefined, values: ElicitationValues) {
  if (key) writeDualStorage(key, JSON.stringify(values), safeSessionStorage() ?? null);
}

export function restoreQuestion(
  key: string | undefined,
  fields: readonly ElicitationField[],
): ElicitationValues {
  if (!key) return {};
  try {
    const raw: unknown = JSON.parse(
      readDualStorage(key, key, safeSessionStorage() ?? null) ?? "null",
    );
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return {};
    const result: ElicitationValues = {};
    for (const [id, value] of Object.entries(raw)) {
      const field = fields.find((f) => f.id === id);
      if (!field || field.secret) continue;
      const valid =
        field.kind === "boolean"
          ? typeof value === "boolean"
          : field.kind === "multi"
            ? Array.isArray(value) && value.every((v) => typeof v === "string")
            : typeof value === "string";
      if (valid) Object.defineProperty(result, id, { value, enumerable: true });
    }
    return result;
  } catch {
    return {};
  }
}

// Display the exact values, including line breaks, as text. Titles come
// from this request, not from a later form with the same field IDs.
export function answerLines(answer: string, titles: ReadonlyMap<string, string>): string {
  try {
    const values: unknown = JSON.parse(answer);
    if (!values || typeof values !== "object" || Array.isArray(values)) return "";
    return Object.entries(values)
      .map(([id, value]) => {
        const text = typeof value === "string" ? value : JSON.stringify(value);
        return (titles.get(id) || id) + "\n" + text;
      })
      .join("\n\n");
  } catch {
    return "";
  }
}
