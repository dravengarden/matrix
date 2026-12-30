import { strictJson } from "../contract/strict-json.ts";
import { decodeCallText, decodeReviewCompletion, decodeReviewRead, Refusal } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const PAGES = 8;

// Walk top-level containers once. Never restart inside a wrapper or try
// successively shorter suffixes of malformed JSON. Decode earlier keys so
// even a nested or escaped "verdict" makes the final answer ambiguous.
function finalObject(reply: string): string | undefined {
  const text = reply.trimEnd();
  const lines = text.split(/\r\n?|\n/u);
  const fences = lines.flatMap((line, i) => /^[\s>+-]*(?:```|~~~)/u.test(line) ? [i] : []);
  if (fences.length) {
    const [open, close] = fences;
    if (fences.length !== 2 || open === undefined || close !== lines.length - 1 ||
        lines[open]?.trim().toLowerCase() !== "```json" || lines[close]?.trim() !== "```") return;
    const body = lines.slice(open + 1, close).join("\n").trim();
    const prefix = lines.slice(0, open).join("\n");
    // The whole body must be the result. Scan the preface too, so an
    // earlier verdict cannot be hidden by wrapping the last one in a fence.
    return singleResult(prefix + "\n" + body) === body ? body : undefined;
  }
  return singleResult(text);
}

function singleResult(text: string): string | undefined {
  if (!text.endsWith("}")) return;
  const stack: string[] = [];
  let start = -1;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "{" || c === "[") {
      if (!stack.length) start = i;
      stack.push(c === "{" ? "}" : "]");
    } else if (c === "}" || c === "]") {
      if (stack.pop() !== c) return;
    } else if (c === '"' && stack.length) {
      while (++i < text.length && text[i] !== '"') {
        if (text[i] === "\\") i++;
      }
    }
  }
  if (stack.length || start < 0) return;
  // The preface is prose, so its quotation marks need not obey JSON.
  // Look for earlier keys independently of string boundaries, including
  // quoted examples. Every letter in "verdict" can be a Unicode escape.
  const prefix = text.slice(0, start);
  if (prefix.includes("{")) {
    for (const [key] of prefix.matchAll(/"(?:[a-z]|\\u[0-9a-fA-F]{4}){7}"(?=\s*:)/gu)) {
      if (JSON.parse(key) === "verdict") return;
    }
  }
  const lead = text.slice(text.lastIndexOf("\n", start) + 1, start);
  if (/^\s*[>+-]|["`'“‘]\s*$/u.test(lead)) return;
  return text.slice(start);
}

/** Only a complete, unambiguous answer for the captured file may annotate it. */
export function reviewResult(text: string, path: string): Json {
  try {
    if (text.length > 65536 || new TextEncoder().encode(text).length > 65536) return {text};
    const candidate = finalObject(text);
    if (!candidate) return {text};
    const result = decodeReviewCompletion(strictJson(candidate, 65536, 5));
    if (result instanceof Refusal || !result.review_complete ||
        result.verdict !== (result.findings.length ? "needs-attention" : "approve") ||
        result.findings.some((f) => f.file !== path || f.line_start < 1 || f.line_end < f.line_start ||
          !["critical","high","medium","low"].includes(f.severity) || !f.title.trim())) return {text};
    return {text, structured: result, truncated: false};
  } catch {
    return {text};
  }
}

/** Read the exact call's attempt. A later reply in the same child cannot replace it. */
export async function selectionResult(service: Service, session: string, call: string, path: string): Promise<Json> {
  let text = "", offset = 0, earlier = 0;
  for (let n = 0; n < PAGES; n++) {
    const ask = decodeReviewRead({session, result:{call, offset}});
    if (ask instanceof Refusal) throw new Error("Invalid review call");
    const page = await service.read("/v1/reviews/read", ask, decodeCallText);
    if (page.tag !== "ok") throw new Error("Review result unavailable");
    text += page.value.text;
    earlier = page.value.earlier ?? 0;
    const next = page.value.next ?? 0;
    if (next === 0) return {...reviewResult(text, path), ...(earlier > 0 ? {earlier} : {})};
    if (next <= offset) break;
    offset = next;
  }
  return {text, truncated:true};
}
