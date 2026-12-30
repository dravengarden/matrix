import { strictJson } from "../contract/strict-json.ts";
import { decodeCallText, decodeReviewCompletion, decodeReviewRead, Refusal } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

const PAGES = 8;

/** Only a complete, unambiguous answer for the captured file may annotate it. */
export function reviewResult(text: string, path: string): Json {
  try {
    // Keep the bound on the entire answer. Parse the widest possible object
    // once, so two objects, a broken wrapper or a nested verdict cannot be
    // mistaken for a single review. Braces inside JSON strings are harmless.
    if (text.length > 65536 || new TextEncoder().encode(text).length > 65536) return {text};
    const start = text.indexOf("{");
    const end = text.lastIndexOf("}");
    if (start < 0 || end < start ||
        /[{}[\]]/u.test(text.slice(0,start)) || /[{}[\]]/u.test(text.slice(end+1))) return {text};
    const result = decodeReviewCompletion(strictJson(text.slice(start,end+1), 65536, 5));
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
