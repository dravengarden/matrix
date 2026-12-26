import { EventEmitter } from "node:events";

export class Fake {
  history = [];
  sessions = [];
  frames = [];
  opens = [];
  stored = [];
  open = async ({ refresh }) => {
    this.opens.push(refresh);
    if (this.refuse) throw Object.assign(Error(), { status: 401 });
    const socket = (this.socket = new EventEmitter());
    socket.addEventListener = socket.on;
    socket.close = () => socket.emit("close", { code: 1000 });
    socket.send = (line) =>
      queueMicrotask(() => {
        const frame = JSON.parse(line);
        this.frames.push(frame);
        this.respond(frame, (result) =>
          socket.emit("message", {
            data: JSON.stringify({ jsonrpc: "2.0", id: frame.id, result }),
          }),
        );
      });
    return socket;
  };
  cut(code = 1011) {
    this.socket.emit("close", { code });
  }
  update(update, entry = this.history.length + 1) {
    const params = { sessionId: "remote", entry, update };
    this.history.push(params);
    this.emit(params);
  }
  emit(params) {
    this.socket.emit("message", {
      data: JSON.stringify({ jsonrpc: "2.0", method: "session/update", params }),
    });
  }
  state(state) {
    this.update({
      sessionUpdate: "state_update",
      state,
      stopReason: state === "idle" ? "end_turn" : undefined,
    });
  }
  text(text, full = false) {
    this.update({
      sessionUpdate: full ? "agent_message" : "agent_message_chunk",
      messageId: "m",
      content: { type: "text", text },
    });
  }
  respond({ method, params }, answer) {
    switch (method) {
      case "initialize":
        return answer({ protocolVersion: 2 });
      case "session/list":
        return answer({ sessions: this.sessions });
      case "session/new":
        this.sessions.push({ sessionId: "remote" });
        return answer({ sessionId: "remote" });
      case "session/resume":
        if (params.replayFrom) for (const item of this.history) this.emit(item);
        return answer({});
      case "session/prompt":
        if (this.drop === "before") return this.cut();
        this.stored.push(params);
        if (this.drop === "after") return this.cut();
        answer({ messageId: "stored" });
        this.onPrompt?.();
        return;
      case "session/cancel":
        if (!this.ignoreCancel) this.state("idle");
    }
  }
}
