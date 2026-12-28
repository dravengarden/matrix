import { Typography } from "@mui/material";
import type { Envelope, TurnUsage } from "../protocol";
import { useSessionById } from "../useSessionMetaStore";
import { newServiceOnly } from "./serviceFunctions";

export function piUsage(usage: TurnUsage | undefined, raw: unknown): string {
  const fields: string[] = [];
  if (usage) {
    for (const [label, count] of [
      ["total", usage.total_tokens],
      ["in", usage.input_tokens],
      ["out", usage.output_tokens],
      ["cached", usage.cached_input_tokens],
      ["cache write", usage.cache_write_tokens],
      ["reasoning", usage.reasoning_tokens],
    ] as const) {
      if (typeof count === "number" && Number.isSafeInteger(count) && count >= 0) {
        fields.push(`${count.toLocaleString("en-US")} ${label}`);
      }
    }
  }
  const cost = raw && typeof raw === "object" && "cost" in raw ? raw.cost : null;
  const money = cost && typeof cost === "object" &&
    "amount" in cost && typeof cost.amount === "number" && Number.isFinite(cost.amount) && cost.amount >= 0 &&
    "currency" in cost && typeof cost.currency === "string" && /^[A-Z]{3}$/.test(cost.currency)
    ? `Reported cost ${cost.currency} ${cost.amount}`
    : "Cost not reported";
  return [fields.length ? `Last turn tokens · ${fields.join(" · ")}` : "Tokens not reported", money].join(" · ");
}

function Reading({ sessionId, timeline }: { sessionId: string; timeline: Envelope[] }) {
  const session = useSessionById(sessionId);
  const last = timeline.findLast((event) => event.kind === "turn_end");
  if (!last) return null;
  return (
    <Typography component="div" variant="caption" color="text.secondary" sx={{ px: 2, py: 0.5 }}>
      {piUsage(last.usage, session?.usage?.raw)}
    </Typography>
  );
}

export function PiUsage(props: { provider: string; sessionId: string; timeline: Envelope[] }) {
  if (!newServiceOnly() || (props.provider !== "matrix-pi-openai" && props.provider !== "matrix-pi-anthropic")) return null;
  return <Reading {...props} />;
}
