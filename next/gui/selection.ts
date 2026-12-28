import { strictJson } from "../contract/strict-json.ts";
import { decodeCallText, decodeReviewCompletion, decodeReviewRead, Refusal } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

/** Only a complete, unambiguous answer for the captured file may annotate it. */
export function reviewResult(text: string, path: string): Json {
  try {
    const result = decodeReviewCompletion(strictJson(text, 8192, 5));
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
  const ask = decodeReviewRead({session, result:{call, offset:0}});
  if (ask instanceof Refusal) throw new Error("Invalid review call");
  const page = await service.read("/v1/reviews/read", ask, decodeCallText);
  if (page.tag !== "ok") throw new Error("Review result unavailable");
  return page.value.next ? {text:page.value.text, truncated:true} : reviewResult(page.value.text,path);
}
