// The Messages API of this proof, on loopback only. It records every request as
// received and answers by the last marker after the latest answer:
// `ASIDE:<kind>:<id>` in a side question, `MAIN:<kind>:<id>` in a prompt.
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";

const MARK = /\b(ASIDE|MAIN):([a-z0-9]+):([a-z0-9-]+)/g;

// The CLI may put messages of its own after a prompt, but never after the
// answer to it.
function lastMark(messages) {
  const from = (messages ?? []).findLastIndex((message) => message.role === "assistant");
  const text = JSON.stringify((messages ?? []).slice(from + 1));
  return [...text.matchAll(MARK)].at(-1);
}

export class FakeApi {
  requests = [];

  /** `calls(id)` lists the tool calls an answer of the kind `tools` asks for. */
  constructor(calls) {
    this.calls = calls;
  }

  async start() {
    this.server = createServer((request, response) => this.receive(request, response));
    this.server.keepAliveTimeout = 1000;
    await new Promise((resolve) => this.server.listen(0, "127.0.0.1", resolve));
    this.url = `http://127.0.0.1:${this.server.address().port}`;
  }

  async receive(request, response) {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const raw = Buffer.concat(chunks).toString("utf8");
    let body;
    try {
      body = JSON.parse(raw);
    } catch {
      body = undefined;
    }
    const path = request.url.split("?")[0];
    const model = path === "/v1/messages";
    const mark = model ? lastMark(body?.messages) : undefined;
    const record = {
      at: Date.now(),
      method: request.method,
      url: request.url,
      headers: request.rawHeaders,
      raw,
      body,
      model,
      side: mark?.[1] === "ASIDE",
      kind: mark?.[2],
      id: mark?.[3],
      open: true,
    };
    this.requests.push(record);
    response.on("close", () => {
      record.open = false;
      record.finished = response.writableFinished;
    });
    response.on("error", () => {});
    if (!model) {
      if (path.endsWith("/count_tokens")) return json(response, 200, { input_tokens: 10 });
      return json(response, 404, failure("not_found_error", "unknown path"));
    }
    this.reply(record, response);
  }

  reply(record, response) {
    const { kind, id, body } = record;
    record.release = () => {};
    const status = { s400: 400, s401: 401, s429: 429, s500: 500, s529: 529 }[kind];
    if (status) {
      const type = { 400: "invalid_request_error", 401: "authentication_error" };
      return json(
        response,
        status,
        failure(
          { ...type, 429: "rate_limit_error", 500: "api_error", 529: "overloaded_error" }[status],
          `scripted ${status}`,
        ),
      );
    }
    if (kind === "hang") return;
    if (kind === "drop") return response.destroy();
    const stream = new Stream(response, body);
    const text = `ANSWER-${id ?? "plain"}`;
    if (kind === "midhang" || kind === "middrop") {
      stream.begin();
      stream.text(0, text, false);
      if (kind === "middrop") setTimeout(() => response.destroy(), 200);
      return;
    }
    if (kind === "held") {
      stream.begin();
      stream.text(0, "", false);
      record.release = () => {
        stream.delta(0, text);
        stream.stop(0);
        stream.end("end_turn");
      };
      return;
    }
    const calls = ["tools", "toolsonly", "wait"].includes(kind) ? this.calls(kind, id) : [];
    stream.begin();
    let index = 0;
    if (kind !== "toolsonly") stream.text(index++, text);
    for (const [name, input] of calls) stream.call(index++, `toolu_${id}_${index}`, name, input);
    stream.end(calls.length ? "tool_use" : "end_turn");
  }

  asides(id) {
    return this.requests.filter((request) => request.side && (id === undefined || request.id === id));
  }

  async until(found, what, ms = 30000) {
    const deadline = Date.now() + ms;
    for (;;) {
      const value = this.requests.find(found);
      if (value) return value;
      if (Date.now() > deadline) throw new Error(`the fake API never saw ${what}`);
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
  }

  stop() {
    this.server?.close();
    this.server?.closeAllConnections();
  }
}

function failure(type, message) {
  return { type: "error", error: { type, message } };
}

function json(response, status, value) {
  response.writeHead(status, { "content-type": "application/json", "request-id": "req_fake" });
  response.end(JSON.stringify(value));
}

class Stream {
  constructor(response, body) {
    this.response = response;
    this.model = body?.model;
    response.writeHead(200, { "content-type": "text/event-stream", "request-id": "req_fake" });
  }

  event(value) {
    this.response.write(`event: ${value.type}\ndata: ${JSON.stringify(value)}\n\n`);
  }

  begin() {
    this.event({
      type: "message_start",
      message: {
        id: `msg_${randomUUID()}`,
        type: "message",
        role: "assistant",
        model: this.model,
        content: [],
        stop_reason: null,
        stop_sequence: null,
        usage: { input_tokens: 10, output_tokens: 1 },
      },
    });
  }

  delta(index, text) {
    this.event({ type: "content_block_delta", index, delta: { type: "text_delta", text } });
  }

  stop(index) {
    this.event({ type: "content_block_stop", index });
  }

  text(index, text, whole = true) {
    const content_block = { type: "text", text: "" };
    this.event({ type: "content_block_start", index, content_block });
    if (text) this.delta(index, text);
    if (whole) this.stop(index);
  }

  call(index, id, name, input) {
    const content_block = { type: "tool_use", id, name, input: {} };
    this.event({ type: "content_block_start", index, content_block });
    const delta = { type: "input_json_delta", partial_json: JSON.stringify(input) };
    this.event({ type: "content_block_delta", index, delta });
    this.stop(index);
  }

  end(stop_reason) {
    this.event({
      type: "message_delta",
      delta: { stop_reason, stop_sequence: null },
      usage: { output_tokens: 5 },
    });
    this.event({ type: "message_stop" });
    this.response.end();
  }
}
