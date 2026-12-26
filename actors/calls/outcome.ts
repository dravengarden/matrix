import { decodeResult, type T_Outcome } from "./contract.generated.ts";

function stopCode(stop: string) {
  switch (stop.toLowerCase().replaceAll("_", "")) {
    case "endturn":
    case "done":
      return "completed";
    case "cancelled":
    case "canceled":
      return "cancelled";
    case "refusal":
      return "refusal";
    case "maxtokens":
      return "max_tokens";
    case "maxturnrequests":
      return "max_turn_requests";
    default:
      return "provider_error";
  }
}

function fault(input: T_Outcome) {
  if (input.refusal !== undefined) return { code: "refusal", detail: input.refusal };
  if (input.truncated) return { code: "review_output_truncated" };
  if (input.image_error !== undefined) return { code: input.image_error };
  if (input.invalid) return { code: "structured_output_invalid" };
  if (input.incomplete) return { code: "review_incomplete" };
  return null;
}

// Describe a reported turn end. This cannot advance a record or stop a child.
export function outcome(input: T_Outcome): ReturnType<typeof decodeResult> {
  const code = stopCode(input.stop);
  if (code === "completed") {
    const error = fault(input);
    return decodeResult({ tag: input.tag, state: error !== null ? "failed" : "completed", error });
  }
  if (code === "cancelled" && (input.stopping || input.cancel_requested)) {
    return decodeResult({
      tag: input.tag,
      state: input.stopping ? "cancelled" : "stopping",
      error: null,
    });
  }
  return decodeResult({ tag: input.tag, state: "failed", error: { code } });
}
