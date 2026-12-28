import { array, record } from "../crates/service/contract.generated.ts";

export const ANSWER_LIMIT = 8192;

// Match join/form.rs. Never expose a password input to a page whose answers
// would enter the ledger. Keep the original decline option and request ID.
export function questionFields(tool: unknown, options: unknown): { tool_call: unknown; options: unknown } {
  const unchanged = { tool_call: tool, options };
  if (!record(tool) || !record(tool["_cowboy"])) return unchanged;
  const form = tool["_cowboy"]["elicitation"];
  if (!record(form) || form["mode"] !== "form") return unchanged;
  const schema = form["requestedSchema"];
  if (!record(schema) || !record(schema["properties"])) return unchanged;
  const properties = schema["properties"];
  for (const field of Object.values(properties)) {
    if (!record(field)) continue;
    const meta = field["_meta"];
    const codex = record(meta) ? meta["codex"] : undefined;
    if (field["format"] === "password" || (record(codex) && codex["isSecret"] === true)) {
      return {
        tool_call: { title: "Secret input is not supported here.", toolCallId: tool["toolCallId"] },
        options: array(options) ? options.filter((o) => record(o) && o["optionId"] === "decline") : [],
      };
    }
  }
  // The old form understands a schema bound. The exact JSON size, including
  // escaped characters and other answers, is still checked before submission.
  const fields = Object.entries(properties).map(([key, field]) => {
    if (!record(field) || field["type"] !== "string" || field["enum"] || field["oneOf"] ||
        field["maxLength"] !== undefined) return [key, field];
    const limit = ANSWER_LIMIT - Array.from(JSON.stringify({ [key]: "" })).length;
    return [key, { ...field, maxLength: Math.max(0, limit) }];
  });
  const elicitation = { ...form, requestedSchema: { ...schema, properties: Object.fromEntries(fields) } };
  return { tool_call: { ...tool, _cowboy: { ...tool["_cowboy"], elicitation } }, options };
}
