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
  if (text.endsWith("```")) {
    const lines = text.split(/\r?\n/u);
    const open = lines.findIndex(line => line.trimEnd().toLowerCase() === "```json");
    if (open < 0 || lines.at(-1) !== "```") return;
    const body = lines.slice(open + 1, -1).join("\n").trim();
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
      if (stack.length === 0) start = i;
      stack.push(c === "{" ? "}" : "]");
    } else if (c === "}" || c === "]") {
      if (stack.pop() !== c) return;
    } else if (c === '"' && stack.length > 0) {
      while (++i < text.length && text[i] !== '"') {
        if (text[i] === "\\") i++;
      }
    }
  }
  // Only a column-zero result can follow prose. Never trim a line's lead.
  if (stack.length > 0 || start < 0 || (start > 0 && text[start - 1] !== "\n")) return;
  // The preface is prose, so its quotation marks need not obey JSON.
  // Look for earlier keys independently of string boundaries, including
  // quoted examples. Every letter in "verdict" can be a Unicode escape.
  const prefix = text.slice(0, start);
  if (prefix.includes("```") || prefix.includes("~~~")) return;
  if (prefix.includes("{")) {
    if (/[{,]\s*(?:verdict|'verdict')\s*:/u.test(prefix)) return;
    for (const [key] of prefix.matchAll(/"(?:[a-z]|\\u[0-9a-fA-F]{4}){7}"(?=\s*:)/gu)) {
      if (JSON.parse(key) === "verdict") return;
    }
  }
  return text.slice(start);
}

/** Only a complete, unambiguous answer for the captured file may annotate it. */
export function reviewResult(text: string, path: string): Json {
  try {
    if (text.length > 65536 || new TextEncoder().encode(text).length > 65536) return {text};
    const candidate = finalObject(text);
    if ((candidate == null || candidate === "")) return {text};
    const result = decodeReviewCompletion(strictJson(candidate, 65536, 5));
    if (result instanceof Refusal || !result.review_complete ||
        result.verdict !== (result.findings.length > 0 ? "needs-attention" : "approve") ||
        result.findings.some((f) => f.file !== path || f.line_start < 1 || f.line_end < f.line_start ||
          !["critical","high","medium","low"].includes(f.severity) || f.title.trim() === "")) return {text};
    return {text, structured: result, truncated: false};
  } catch {
    return {text};
  }
}

/** Read the exact call's attempt. A later reply in the same child cannot replace it. */
export async function exactResult(service: Service, session: string, call: string): Promise<{ text: string; earlier?: number; truncated?: true }> {
  let text = "", offset = 0, earlier = 0;
  for (let n = 0; n < PAGES; n++) {
    const ask = decodeReviewRead({session, result:{call, offset}});
    if (ask instanceof Refusal) throw new Error("Invalid review call");
    const page = await service.read("/v1/reviews/read", ask, decodeCallText);
    if (page.tag !== "ok") throw new Error("Review result unavailable");
    text += page.value.text;
    earlier = page.value.earlier ?? 0;
    const next = page.value.next ?? 0;
    if (next === 0) return {text, ...(earlier > 0 ? {earlier} : {})};
    if (next <= offset) break;
    offset = next;
  }
  return {text, truncated:true};
}

export async function selectionResult(service: Service, session: string, call: string, path: string): Promise<Json> {
  const result = await exactResult(service, session, call);
  return result.truncated === true ? {...result} : {...result, ...reviewResult(result.text, path)};
}
