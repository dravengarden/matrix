import { createHash, randomUUID } from "node:crypto";
import { readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const hash = (text) => createHash("sha256").update(text).digest("hex");

function clean(value) {
  if (Array.isArray(value)) return value.map(clean);
  if (!value || typeof value !== "object") return value;
  return Object.fromEntries(
    Object.entries(value)
      .filter(([key]) => !["_meta", "name", "delaySeconds"].includes(key))
      .map(([key, child]) => [key, clean(child)]),
  );
}

// The fake uses increasing entry numbers and cumulative text on replay.
// Keep the digest state for live chunks, never write the text to disk.
export class Output {
  running = false;
  entry = 0;
  constructor(home, id, resume, emit, clock) {
    this.emit = emit;
    this.clock = clock;
    this.path = join(home, hash(id) + ".json");
    if (!resume) return;
    try {
      const { format, entry, message } = JSON.parse(readFileSync(this.path, "utf8"));
      if (format !== 1 || !Number.isSafeInteger(entry) || entry < 0) throw Error();
      this.entry = entry;
      this.message = message;
    } catch {
      this.missing = true;
    }
  }

  state(state, stopReason) {
    this.running = state === "running";
    this.emit({ sessionUpdate: "state_update", state, background: [], stopReason });
  }
  start() {
    if (!this.running) this.state("running");
  }
  notice(text) {
    this.start();
    this.emit({
      sessionUpdate: "agent_message_chunk",
      messageId: randomUUID(),
      content: { type: "text", text },
    });
  }
  end(stopReason) {
    this.start();
    this.state("idle", stopReason);
    this.message = this.digest = undefined;
  }
  accept({ entry, update }) {
    if (entry != null) {
      if (!Number.isSafeInteger(entry) || entry <= this.entry) return;
      this.entry = entry;
      this.flush ??= this.clock.setTimeout(() => {
        this.flush = undefined;
        try {
          const data = JSON.stringify({ format: 1, entry: this.entry, message: this.message });
          const tmp = this.path + "." + randomUUID();
          writeFileSync(tmp, data, { mode: 0o600 });
          renameSync(tmp, this.path);
        } catch {
          /* Best effort. A restart may repeat output. */
        }
      }, 5000);
    }
    switch (update.sessionUpdate) {
      case "state_update":
        if (update.state === "running") this.start();
        if (update.state === "idle" && (this.running || entry != null)) this.end(update.stopReason);
        break;
      case "agent_message_chunk":
      case "agent_message":
        this.text(update);
        break;
      case "tool_call":
      case "tool_call_update":
      case "tool_call_content_chunk":
      case "agent_thought_chunk":
        this.start();
        this.emit(clean(update));
        break;
    }
  }
  text({ messageId: id, content, sessionUpdate }) {
    if (content?.type !== "text" || typeof content.text !== "string") return;
    const full = sessionUpdate === "agent_message";
    const old = this.message?.id === id ? this.message : undefined;
    let text = content.text;
    if (full || !old) this.digest = createHash("sha256");
    // After restart the first replay for an open message is a full snapshot.
    if (full && old) {
      if (hash(text.slice(0, old.length)) === old.hash) text = text.slice(old.length);
      else this.notice("The previous message was replaced.\n");
    }
    if (this.digest) {
      this.digest.update(content.text);
      this.message = {
        id,
        length: (full ? 0 : (old?.length ?? 0)) + content.text.length,
        hash: this.digest.copy().digest("hex"),
      };
    }
    if (text) {
      this.start();
      this.emit({
        sessionUpdate: "agent_message_chunk",
        messageId: id,
        content: { type: "text", text },
      });
    }
  }
}
