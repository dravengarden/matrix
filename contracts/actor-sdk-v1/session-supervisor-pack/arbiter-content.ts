export function isPlainObject(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function nonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.trim().length > 0;
}

export function extractMessageContent(
  rawBody: string,
): { readonly ok: true; readonly content: string } | { readonly ok: false; readonly code: string } {
  if (rawBody.trim().length === 0) return { ok: false, code: "empty_response_body" };
  let parsed: unknown;
  try {
    parsed = JSON.parse(rawBody);
  } catch {
    return { ok: false, code: "malformed_outer_json" };
  }
  if (!isPlainObject(parsed)) return { ok: false, code: "invalid_outer_shape" };
  if (Array.isArray(parsed["choices"])) {
    const first: unknown = parsed["choices"][0];
    if (!isPlainObject(first) || !isPlainObject(first["message"])) {
      return { ok: false, code: "missing_choice_message" };
    }
    const content = first["message"]["content"];
    if (typeof content !== "string" || content.trim().length === 0) {
      return { ok: false, code: "empty_message_content" };
    }
    return { ok: true, content };
  }
  return { ok: true, content: rawBody };
}
