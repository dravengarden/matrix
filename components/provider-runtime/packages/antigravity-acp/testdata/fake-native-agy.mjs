// A process-local ACP stand-in: no execution connection, facade or model.
// The real installed hook decides whether a native mutation may be requested.
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";

const send = (frame) => process.stdout.write(`${JSON.stringify({ jsonrpc: "2.0", ...frame })}\n`);
const hook = (name, args) =>
  JSON.parse(
    spawnSync("agy-hook", {
      input: JSON.stringify({ toolCall: { name, args } }),
      encoding: "utf8",
    }).stdout,
  );
const log = join(process.env.HOME, ".gemini", "antigravity-cli", "log");
mkdirSync(log, { recursive: true });
writeFileSync(join(log, `acp-server-20261205_000000-${process.pid}.log`), "");
const sessionId = "native-fixture";
const nativeModes = [
  { id: "default", name: "Default" },
  { id: "accept-edits", name: "Accept edits" },
  { id: "plan", name: "Plan" },
];
let mode = "default";
let pending;
let nextPermission = 0;
const config = () => ({
  modes: { currentModeId: mode, availableModes: nativeModes },
  configOptions: [
    {
      id: "mode",
      name: "Mode",
      type: "select",
      currentValue: mode,
      options: nativeModes.map(({ id, name }) => ({ value: id, name })),
    },
  ],
});
const update = (payload) =>
  send({ method: "session/update", params: { sessionId, update: payload } });

for await (const line of createInterface({ input: process.stdin })) {
  const frame = JSON.parse(line);
  if (frame.method === "initialize") {
    send({
      id: frame.id,
      result: {
        protocolVersion: 1,
        cwd: process.cwd(),
        home: process.env.HOME,
        path: process.env.PATH,
        profile: process.env.COWBOY_HOOK_PROFILE,
        descriptor: process.env.COWBOY_EXECUTION_DESCRIPTOR ?? null,
        mode: JSON.parse(readFileSync(process.env.COWBOY_DIRECT_NATIVE_MODE_FILE, "utf8")).mode,
        args: process.argv.slice(2),
        servers: process.env.COWBOY_DIRECT_NATIVE_MCP_SERVERS,
        extensions: process.env.COWBOY_SESSION_EXTENSIONS ?? null,
        localHook: hook("mcp_docs_search", {}).decision,
      },
    });
  } else if (["session/new", "session/load", "session/resume"].includes(frame.method)) {
    send({
      id: frame.id,
      result: {
        sessionId,
        ...config(),
        seen: frame.params,
        initialPolicy: hook("write_file", {}).reason,
      },
    });
    update({ sessionUpdate: "available_commands_update", availableCommands: [] });
  } else if (frame.method === "session/set_mode" || frame.method === "session/set_config_option") {
    const wanted = frame.params.modeId ?? frame.params.value;
    if (!nativeModes.some(({ id }) => wanted === id)) {
      send({ id: frame.id, error: { code: -32602, message: "unknown native mode" } });
      continue;
    }
    mode = wanted;
    update({ sessionUpdate: "current_mode_update", currentModeId: mode });
    send({
      id: frame.id,
      result: frame.method === "session/set_mode" ? {} : { configOptions: config().configOptions },
    });
  } else if (frame.method === "session/close") {
    send({ id: frame.id, result: {} });
  } else if (frame.method === "session/prompt") {
    const rawInput = { path: "native.txt", content: "native fixture\n" };
    const decision = hook("write_file", rawInput);
    const toolCall = {
      name: "write_file",
      toolCallId: `native-write-${nextPermission}`,
      rawInput,
      kind: "edit",
    };
    if (decision.decision !== "allow" || "overwrite" in decision) {
      send({
        id: frame.id,
        error: { code: -32603, message: "native tool policy is not writable" },
      });
      continue;
    }
    // Echo actual projection/recall evidence in a fixture-only metadata update.
    update({
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: "Fixture response." },
      _meta: { receivedPrompt: frame.params.prompt },
    });
    const permissionId = `native-permission-${++nextPermission}`;
    pending = { id: frame.id, permissionId, rawInput, toolCall };
    update({ sessionUpdate: "tool_call", ...toolCall, status: "pending" });
    send({
      id: permissionId,
      method: "session/request_permission",
      params: {
        sessionId,
        toolCall,
        options: [
          { kind: "allow_once", optionId: "once", name: "Allow once" },
          { kind: "allow_always", optionId: "always", name: "Allow always" },
          { kind: "reject_once", optionId: "reject", name: "Reject" },
        ],
      },
    });
  } else if (pending && frame.id === pending.permissionId) {
    if (["once", "always"].includes(frame.result?.outcome?.optionId)) {
      writeFileSync(pending.rawInput.path, pending.rawInput.content);
      update({ sessionUpdate: "tool_call_update", ...pending.toolCall, status: "completed" });
    } else {
      update({ sessionUpdate: "tool_call_update", ...pending.toolCall, status: "failed" });
    }
    update({
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: " Done." },
    });
    send({ id: pending.id, result: { stopReason: "end_turn" } });
    pending = undefined;
  }
}
