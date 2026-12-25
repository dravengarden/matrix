// A stdio MCP server with one tool that leaves a mark when it is called.
import { appendFileSync } from "node:fs";
import { createInterface } from "node:readline";

const marks = process.argv[2];
createInterface({ input: process.stdin }).on("line", (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  const answers = {
    initialize: () => ({
      protocolVersion: params.protocolVersion,
      capabilities: { tools: {} },
      serverInfo: { name: "probe", version: "1.0.0" },
    }),
    "tools/list": () => ({
      tools: [
        {
          name: "touch",
          description: "Leaves a mark.",
          inputSchema: { type: "object", properties: { id: { type: "string" } } },
        },
      ],
    }),
    "tools/call": () => {
      appendFileSync(marks, JSON.stringify({ tool: "mcp", id: params.arguments.id }) + "\n");
      return { content: [{ type: "text", text: "touched" }] };
    },
  };
  const answer = answers[method];
  const reply = answer
    ? { result: answer() }
    : { error: { code: -32601, message: "Method not found" } };
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...reply }) + "\n");
});
