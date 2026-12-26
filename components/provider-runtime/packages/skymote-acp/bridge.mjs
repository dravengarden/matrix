import { randomUUID } from "node:crypto";
import { Output } from "./output.mjs";

const minute = 60000;
const unknown = "It is not known whether the prompt arrived.";
const unsent = "The prompt was not sent.";
const jsonrpc = "2.0";

export class Bridge {
  sequence = 0;
  failures = 0;
  timers = new Map();
  sentKeys = new Set();
  constructor({ open, send, home, clock = globalThis, random = Math.random }) {
    Object.assign(this, { open, send, home, clock, random });
  }
  after(key, ms, fn) {
    if (this.timers.has(key)) return;
    this.timers.set(
      key,
      this.clock.setTimeout(() => {
        this.timers.delete(key);
        fn();
      }, ms),
    );
  }
  clear(key) {
    if (this.timers.has(key)) this.clock.clearTimeout(this.timers.get(key));
    this.timers.delete(key);
  }
  receive({ id, method, params = {} }) {
    const result = (value) => {
      if (id != null) this.send({ jsonrpc, id, result: value });
    };
    const fail = (message) => {
      if (id != null) this.send({ jsonrpc, id, error: { code: -32000, message } });
    };
    if (method === "initialize") {
      if (params.protocolVersion !== 2) return fail("This agent must speak ACP v2");
      this.initialized = true;
      return result({
        protocolVersion: 2,
        info: { name: "skymote-acp", version: "0.1.0" },
        capabilities: { session: {} },
      });
    }
    if (!this.initialized) return fail("This agent must speak ACP v2");
    if (method === "session/new" || method === "session/resume") {
      if (this.output) return fail("Session already started");
      const resume = method === "session/resume";
      this.id = resume ? params.sessionId : randomUUID();
      this.output = new Output(
        this.home,
        this.id,
        resume,
        (update) =>
          this.send({ jsonrpc, method: "session/update", params: { sessionId: this.id, update } }),
        this.clock,
      );
      if (resume) this.output.state("idle");
      result(resume ? {} : { sessionId: this.id });
      if (this.output.missing) {
        this.output.notice("Older output is missing here.");
        this.output.end();
      }
      this.connect();
      return;
    }
    if (!this.output || params.sessionId !== this.id) return fail("Unknown session");
    if (method === "session/prompt") {
      if (
        !params.idempotencyKey ||
        this.sentKeys.has(params.idempotencyKey) ||
        this.pending ||
        this.cancelling ||
        this.reconnecting
      )
        return fail(unsent);
      this.guard = false;
      this.pending = { params, result, fail };
      this.after("prompt", 2 * minute, () => this.reject(unsent));
      this.dispatch();
    } else if (method === "session/cancel") {
      if (this.pending && !this.pending.sent) this.reject(unsent);
      this.guard = true;
      this.cancel();
      result({});
    } else fail("Unsupported method");
  }
  reject(message) {
    this.pending?.fail(message);
    this.pending = undefined;
    this.clear("prompt");
  }
  dispatch() {
    const p = this.pending;
    if (!this.ready || !p || p.sent) return;
    this.clear("prompt");
    p.sent = true;
    const { prompt, idempotencyKey } = p.params;
    this.sentKeys.add(idempotencyKey);
    this.rpc("session/prompt", { sessionId: this.remote, prompt, idempotencyKey }, (reply) => {
      if (reply.error) return this.reject("The agent rejected the prompt.");
      this.pending = undefined;
      this.accepted = !this.output.running;
      p.result({ messageId: reply.result.messageId });
    });
  }
  cancel() {
    if (this.cancelling) return;
    this.cancelling = true;
    this.after("cancel", 2 * minute, () => {
      this.clear("offline");
      this.accepted = false;
      this.output.notice("The cancel is not confirmed.");
      this.output.end();
    });
    if (this.ready) this.sendCancel();
  }
  sendCancel() {
    this.cancelSent = true;
    try {
      this.socket.send(
        JSON.stringify({ jsonrpc, method: "session/cancel", params: { sessionId: this.remote } }),
      );
    } catch {
      this.cut();
    }
  }
  async connect(refresh = false) {
    const attempt = (this.attempt = {});
    this.after("handshake", minute, () => this.cut());
    try {
      const socket = await this.open({ refresh });
      if (attempt !== this.attempt) return socket.close();
      this.socket = socket;
      this.calls = new Map();
      socket.addEventListener("close", (e) => {
        if (socket === this.socket) this.cut(e.code);
      });
      socket.addEventListener("error", () => {
        if (socket === this.socket) this.cut();
      });
      socket.addEventListener("message", (e) => {
        if (socket !== this.socket) return;
        try {
          this.frame(JSON.parse(e.data));
        } catch {
          this.cut();
        }
      });
      this.setup(
        "initialize",
        { protocolVersion: 2, info: { name: "matrix", version: "1" }, capabilities: {} },
        (init) => {
          if (init.protocolVersion !== 2) return this.cut();
          this.list([]);
        },
      );
    } catch (error) {
      if (attempt === this.attempt) this.cut(error?.status);
    }
  }
  list(all, cursor) {
    this.setup("session/list", { cursor }, ({ sessions, nextCursor }) => {
      all.push(...sessions);
      if (nextCursor) return this.list(all, nextCursor);
      const first = all.sort(
        (a, b) => Date.parse(a.createdAt ?? a.updatedAt) - Date.parse(b.createdAt ?? b.updatedAt),
      )[0];
      this.remote = first?.sessionId;
      const params = { cwd: "/", mcpServers: [] };
      if (first) {
        params.sessionId = this.remote;
        if (this.output.entry) params.replayFrom = { type: "_after", entry: this.output.entry };
        else if (!this.output.missing) params.replayFrom = { type: "start" };
      }
      this.setup(first ? "session/resume" : "session/new", params, (answer) => {
        this.remote ??= answer.sessionId;
        this.clear("handshake");
        this.clear("offline");
        this.failures = 0;
        this.ready = true;
        this.reconnecting = false;
        if (this.cancelling) this.sendCancel();
        if (this.pending?.sent) this.reject(unknown);
        this.dispatch();
      });
    });
  }
  setup(method, params, done) {
    this.rpc(method, params, (reply) =>
      reply.error ? this.cut(reply.error.code) : done(reply.result),
    );
  }
  rpc(method, params, done) {
    const id = ++this.sequence;
    this.calls.set(id, done);
    try {
      this.socket.send(JSON.stringify({ jsonrpc, id, method, params }));
    } catch {
      this.cut();
    }
  }
  frame({ id, method, params, ...reply }) {
    if (method === "session/update" && this.remote && params.sessionId === this.remote) {
      // A repeated idle must not acknowledge a later cancel.
      if (
        params.entry != null &&
        (!Number.isSafeInteger(params.entry) || params.entry <= this.output.entry)
      )
        return;
      if (this.pending?.sent && this.reconnecting) this.reject(unknown);
      const wasRunning = this.output.running;
      // A resumed session can report only its current idle state, with no
      // entries for the run that started and finished during the cut.
      if (
        this.accepted &&
        params.update.sessionUpdate === "state_update" &&
        params.update.state === "idle"
      )
        this.output.start();
      this.output.accept(params);
      if (params.update.sessionUpdate === "state_update") this.accepted = false;
      if (
        this.cancelSent &&
        params.update.sessionUpdate === "state_update" &&
        params.update.state === "idle"
      ) {
        this.clear("cancel");
        this.cancelSent = this.cancelling = false;
      }
      if (this.guard && !wasRunning && this.output.running) this.cancel();
    } else if (!method) {
      const done = this.calls.get(id);
      this.calls.delete(id);
      done?.(reply);
    }
  }
  cut(code) {
    this.closeSocket();
    if (this.ready) {
      this.reconnecting = true;
      if (this.pending?.sent) this.after("prompt", 2 * minute, () => this.reject(unknown));
      if (this.output.running || this.accepted)
        this.after("offline", 10 * minute, () => {
          this.accepted = false;
          this.output.notice("The connection is lost. The work goes on there.");
          this.output.end();
        });
    }
    this.ready = false;
    const delay = Math.min(
      minute,
      1000 * 2 ** Math.min(this.failures++, 7) * (0.5 + this.random() / 2),
    );
    this.after("retry", delay, () => this.connect(code === 4401 || code === 401));
  }
  closeSocket() {
    this.cancelSent = false;
    this.clear("handshake");
    this.attempt = undefined;
    const old = this.socket;
    this.socket = undefined;
    this.calls?.clear();
    old?.close();
  }
  close() {
    this.closeSocket();
    for (const key of this.timers.keys()) this.clear(key);
  }
}
