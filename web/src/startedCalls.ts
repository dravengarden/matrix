// A transcript normally holds an anchor for each accepted Call. Sessions from
// before the service wrote them have only the tool card that started the Call.
// Its structured reply names the Call, so the row can stand behind that card.
// The row's state still comes from the Call list, never from this text.
import type { RenderItem } from "./deriveChunks";
import { record, resultText } from "./tools/result";

const STARTS: ReadonlySet<unknown> = new Set(["calls.start", "review.start", "calls.continue"]);
const EXECUTE = /(?:^|[._])(?:matrix|cowboy)_execute$/u;
const CALL = /"call(?:_id)?"\s*:\s*"(c-[0-9a-f]{64})"/u;

type Started = Extract<RenderItem, { kind: "call" }>;

function inputOf(raw: unknown): Record<string, unknown> | undefined {
  const input = record(raw);
  if (!input) return undefined;
  const own = input["arguments"] ?? input["Arguments"];
  if (typeof own !== "string") return typeof input["action"] === "string" ? input : record(own);
  if (own.length > 65536 || !own.includes("calls.") && !own.includes("review.")) return undefined;
  try {
    return record(JSON.parse(own));
  } catch {
    return undefined;
  }
}

function startedBy(item: RenderItem): Started | undefined {
  if (item.kind !== "tool" || item.content == null) return undefined;
  const input = inputOf(item.rawInput);
  const action = input?.["action"];
  if (!STARTS.has(action)) return undefined;
  const raw = record(item.rawInput);
  const named = [item.toolName, item.title, raw?.["tool"], raw?.["ToolName"]]
    .some((name) => typeof name === "string" && EXECUTE.test(name));
  const callId = named ? CALL.exec(resultText(item.content).slice(0, 16384))?.[1] : undefined;
  if (callId === undefined) return undefined;
  const operation = input?.["operation"];
  return {
    kind: "call",
    // Unique and in order between this card and the next event.
    key: `${item.key}.5`,
    callId,
    requestId: callId,
    origin: {
      kind: "mcp",
      action: String(action),
      operation: typeof operation === "string" ? operation : null,
    },
    approvalRequestId: null,
  };
}

/** Adds the row of a started Call that has no anchor. Each Call has one row. */
export function placeStartedCalls(items: RenderItem[]): RenderItem[] {
  const placed = new Map<RenderItem, Started>();
  const seen = new Set<string>();
  for (const item of items) {
    const started = startedBy(item);
    if (started === undefined || seen.has(started.callId)) continue;
    seen.add(started.callId);
    placed.set(item, started);
  }
  if (placed.size === 0) return items;
  const anchored = new Set(items.flatMap((item) => item.kind === "call" ? [item.callId] : []));
  return items.flatMap((item) => {
    const started = placed.get(item);
    return started === undefined || anchored.has(started.callId) ? [item] : [item, started];
  });
}
