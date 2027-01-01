import { fieldAt, readObject, textBody, objectValue, objects, required } from "./inspect.ts";
import { isTruthy } from "../truth.ts";
// Records what the real codex-acp adapter and Codex program emit for one scripted
// model. Loopback only: the model is this file, no account, no provider.
import { spawn } from "node:child_process";
import { mkdtempSync, writeFileSync, appendFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
const [adapter, codex, out] = process.argv.slice(2);
const root = mkdtempSync(join(required(process.env["TMPDIR"]), "rec-"));
const home = join(root, "home"), work = join(root, "work");
mkdirSync(home); mkdirSync(work);
writeFileSync(join(work, "sum.ts"), "export function sum(a: number, b: number) {\n  return a - b;\n}\n");
spawn("git", ["init", "-q", work]);
let step = 0;
const answer = `**\`sum\` is fixed.** It subtracted its second argument, now it adds.

| Case | Before | After |
| --- | ---: | ---: |
| \`sum(2, 3)\` | -1 | 5 |
| \`sum(0, 7)\` | -7 | 7 |

\`\`\`ts
export function sum(a: number, b: number) {
  return a + b;
}
\`\`\`

- one file changed
- no other caller in this folder
`;
const patch = "*** Begin Patch\n*** Update File: sum.ts\n@@\n export function sum(a: number, b: number) {\n-  return a - b;\n+  return a + b;\n }\n*** End Patch\n";
const items = (names: unknown[]) => {
  const shell = names.includes("exec_command") ? "exec_command" : names.includes("shell_command") ? "shell_command" : "shell";
  const cmd = (c: string) => ({ type: "function_call", id: "fc" + step, call_id: "call" + step, name: shell,
    arguments: JSON.stringify(shell === "exec_command" ? { cmd: c } : shell === "shell" ? { command: ["bash", "-lc", c] } : { command: c }) });
  switch (step++) {
    case 0: return [msg("I read the file first."), cmd("cat sum.ts")];
    case 1: return [names.includes("apply_patch") ? { type: "custom_tool_call", id: "ct1", call_id: "patch1", name: "apply_patch", input: patch } : cmd("apply_patch <<'P'\n" + patch + "P")];
    case 2: return [cmd("git status --short; grep -n return sum.ts")];
    default: return [msg(answer)];
  }
};
const msg = (text: string) => ({ type: "message", id: "m" + step + text.length, role: "assistant", content: [{ type: "output_text", text }] });
const server = Bun.serve({ hostname: "127.0.0.1", port: 0, async fetch(req) {
  const url = new URL(req.url);
  if (!url.pathname.endsWith("/responses")) return Response.json({ data: [], models: [] });
  const body = objectValue(await req.json());
  const names = objects(body["tools"] ?? []).map(t => t["name"] ?? t["type"]);
  writeFileSync(join(root, "tools.json"), JSON.stringify(names));
  const ev: string[] = [];
  const push = (type: string, x: object) => ev.push(`event: ${type}\ndata: ${JSON.stringify({ type, ...x })}\n\n`);
  push("response.created", { response: { id: "r" + step } });
  items(names).forEach((item, i) => {
    push("response.output_item.added", { output_index: i, item: "content" in item ? { ...item, content: [] } : item });
    if ("content" in item) for (const part of required(item.content[0]).text.match(/[\s\S]{1,24}/g) ?? [])
      push("response.output_text.delta", { item_id: item["id"], output_index: i, content_index: 0, delta: part });
    push("response.output_item.done", { output_index: i, item });
  });
  push("response.completed", { response: { id: "r" + step, usage: { input_tokens: 1200, input_tokens_details: { cached_tokens: 800 }, output_tokens: 90, output_tokens_details: { reasoning_tokens: 0 }, total_tokens: 1290 } } });
  return new Response(ev.join(""), { headers: { "content-type": "text/event-stream" } });
} });
writeFileSync(join(home, "config.toml"), `model="fixture"\nmodel_provider="local"\napproval_policy="never"\nsandbox_mode="danger-full-access"\n[model_providers.local]\nname="local"\nbase_url="http://127.0.0.1:${server.port}/v1"\nwire_api="responses"\nrequires_openai_auth=false\n[analytics]\nenabled=false\n`);
const p = spawn(required(adapter), [], { env: { PATH: required(process.env["PATH"]), HOME: home, CODEX_HOME: home, CODEX_PATH: required(codex), TMPDIR: root, NO_BROWSER: "1" }, stdio: ["pipe", "pipe", "inherit"] });
let id = 0; const wait = new Map<number, (v: unknown) => void>();
const call = (method: string, params: unknown) => new Promise<unknown>((ok) => { wait.set(++id, ok); p.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n"); });
writeFileSync(required(out), "");
let buf = "";
p.stdout.on("data", (d: Buffer) => { buf += d.toString(); for (let n; (n = buf.indexOf("\n")) >= 0;) { const line = buf.slice(0, n); buf = buf.slice(n + 1); if (line.trim() === "") continue;
  const m = readObject(line);
  if (isTruthy(m["method"])) { appendFileSync(required(out), line.replaceAll(work, "/work") + "\n");
    if (m["id"] !== undefined) p.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: m["id"], result: m["method"] === "session/request_permission" ? { outcome: { outcome: "selected", optionId: fieldAt(m,"params","options",0,"optionId") } } : {} }) + "\n"); }
  else { wait.get(Number(m["id"]))?.(m); } } });
const say = (x: unknown) => console.log(JSON.stringify(x).slice(0, 700));
setTimeout(() => { console.log("timeout"); process.exit(1); }, 60000);
say(await call("initialize", { protocolVersion: 1, clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false } }));
const s = await call("session/new", { cwd: work, mcpServers: [] }); say(s);
say(await call("session/prompt", { sessionId: textBody(fieldAt(s,"result","sessionId")), prompt: [{ type: "text", text: "`sum` returns wrong numbers. Find out why and fix it." }] }));
p.kill(); await server.stop(true); process.exit(0);
