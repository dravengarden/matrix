// Wraps recorded adapter updates in the worker frames that the service stores.
import { array, record } from "../../crates/service/contract.generated.ts";
import { wireText } from "./values.ts";
const [source, out] = process.argv.slice(2);
if (source === undefined || out === undefined) throw new Error("usage: frames.ts ACP OUT");
let position = 0;
const lines: string[] = [];
const put = (event: unknown): void => {
  position += 1;
  lines.push(
    JSON.stringify({
      type: "runtime",
      frame: { type: "worker_event", session_id: "n-recorded", worker_epoch: "worker-1", runtime_seq: position, event },
    }),
  );
};
const update = (value: unknown, cmid: string | null = null): void => put({ event: "update", update: value, cmid });
update({ sessionUpdate: "cowboy_delivery_capabilities", currentTurn: false, nextCheckpoint: false, wrapUpSteering: false });
put({ event: "agent_session_id", agent_session_id: "thread-1" });
put({ event: "status", state: "running", detail: null });
put({ event: "turn_started", turn_id: "first", command_id: "first" });
put({ event: "status", state: "busy", detail: null });
const question = "`sum` returns wrong numbers. Find out why and fix it.";
update({ sessionUpdate: "user_message_chunk", content: { type: "text", text: question } }, "first");
for (const line of (await Bun.file(source).text()).trim().split("\n")) {
  const message: unknown = JSON.parse(line);
  if (!record(message) || message["method"] !== "session/update" || !record(message["params"])) continue;
  const value = message["params"]["update"];
  if (!record(value) || array(value)) continue;
  const kind = value["sessionUpdate"];
  if (kind === "available_commands_update" || wireText(value).startsWith("Warning: Model metadata")) continue;
  if (kind === "usage_update")
    put({ event: "context_usage", used: value["used"], size: value["size"], raw: value, observed_at_ms: 1_798_300_000_000 });
  else update(value);
}
const usage = { total_tokens: 1290, input_tokens: 1200, output_tokens: 90, cached_input_tokens: 800, uncached_input_tokens: 400, cache_write_tokens: null, reasoning_tokens: 0 };
put({ event: "turn_ended", turn_id: "first", stop_reason: "EndTurn", usage });
put({ event: "status", state: "running", detail: null });
await Bun.write(out, lines.join("\n") + "\n");
