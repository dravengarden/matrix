// The GUI keeps its connection code. This object stands where its server line was
// and answers from the new service instead.
import type {
  T_Approval,
  T_Entry,
  T_RecordPage,
  T_Summary,
} from "../crates/service/contract.generated.ts";
import { Service, type Answer } from "./service.ts";
import { type Json, type Page, shown } from "./wire.ts";

type Send = (message: Json) => void;
interface Known {
  /** Last transcript position handed to the GUI. */
  position: number;
  record: T_RecordPage | undefined;
  context: Json;
  options: unknown;
}

const waitingApproval = (item: T_Entry): T_Approval | undefined => {
  if (item.state.tag === "running") return item.state.approval;
  return item.state.tag === "waiting" && item.state.reason.tag === "approval"
    ? item.state.reason
    : undefined;
};
const active = (item: T_Entry): boolean =>
  item.state.tag === "running" ||
  item.state.tag === "sending" ||
  waitingApproval(item) !== undefined;
const queued = (item: T_Entry): boolean =>
  item.state.tag === "waiting" && item.state.reason.tag === "queued";
// Text the service kept without sending. Shown as a draft, so it can be read and sent again.
const kept = (item: T_Entry): boolean => item.state.tag === "kept";
const row = (item: T_Entry): Json => ({
  id: item.prompt,
  text: item.text,
  content: [],
  cmid: item.prompt,
});

function status(summary: T_Summary, items: readonly T_Entry[]): string {
  switch (summary.start.tag) {
    case "refused":
    case "unknown":
      return "crashed";
    case "held":
    case "waiting":
    case "starting":
      return "starting";
    case "ready":
      if (items.some(active)) return "busy";
      return summary.worker?.state === "ended" ? "exited" : "running";
  }
}

export class Matrix {
  readonly #service: Service;
  readonly #sessions = new Map<string, Known>();
  readonly #opened = new Set<string>();
  #version = Date.now();
  #send: Send | undefined;

  constructor(service: Service) {
    this.#service = service;
  }

  #known(session: string): Known {
    const found = this.#sessions.get(session);
    if (found !== undefined) return found;
    const fresh: Known = { position: 0, record: undefined, context: {}, options: undefined };
    this.#sessions.set(session, fresh);
    return fresh;
  }

  async #ask(raw: unknown): Promise<T_RecordPage | undefined> {
    const answer = await this.#service.command(raw);
    if (answer.tag !== "ok" || answer.response.tag !== "record") return undefined;
    this.#known(answer.response.summary.session).record = answer.response;
    return answer.response;
  }

  #meta(record: T_RecordPage): Json {
    const { summary, items } = record;
    const approvals = items.filter((item) => waitingApproval(item) !== undefined).length;
    return {
      id: summary.session,
      provider: summary.provider,
      machine_id: "local",
      cwd: summary.project ?? "",
      workspace_name: summary.project ?? summary.provider,
      title: items[0]?.text.split("\n", 1)[0]?.slice(0, 80) ?? summary.session,
      status: status(summary, items),
      origin: "web",
      ...(approvals === 0 ? {} : { attention: { approvals, questions: 0 } }),
      ...(summary.issue === undefined ? {} : { resource_wait: summary.issue.reason }),
      ...this.#known(summary.session).context,
    };
  }

  #queue(record: T_RecordPage, confirmed: readonly string[]): Json {
    this.#version += 1;
    return {
      type: "sync_patch",
      state: `queue:${record.summary.session}`,
      version: this.#version,
      value: { queue: record.items.filter(queued).map(row), drafts: record.items.filter(kept).map(row) },
      confirmed,
    };
  }

  async connect(send: Send): Promise<void> {
    const listing = await this.#service.command({ tag: "list" });
    if (listing.tag !== "ok" || listing.response.tag !== "listing") throw new Error("list");
    const records = await Promise.all(
      listing.response.sessions.map(({ session }) => this.#ask({ tag: "history", session })),
    );
    send({
      type: "sessions",
      sessions: records.flatMap((record) => (record === undefined ? [] : [this.#meta(record)])),
    });
    send({ type: "machines", revision: 1, machines: [], resync: true });
    for (const [state, value] of [
      ["title", {}],
      ["order", []],
      ["workspace-order", []],
      ["folders", { folders: [], placement: {} }],
    ] as const)
      send({ type: "sync_patch", state, version: 1, value, confirmed: [], resync: true });
    this.#send = send;
    send({ type: "bootstrap_complete" });
  }

  close(): void {
    this.#send = undefined;
  }

  watch(signal: AbortSignal): AsyncGenerator<string | null> {
    return this.#service.watch(signal);
  }

  /** Everything the GUI needs to paint one conversation. */
  async bootstrap(session: string): Promise<Json | undefined> {
    const record = await this.#ask({ tag: "history", session });
    if (record === undefined) return undefined;
    const page = await this.#service.transcript(session, {});
    this.#opened.add(session);
    const events = this.#take(session, page);
    const { options } = this.#known(session);
    return {
      messages: [
        { type: "snapshot", session_id: session, events, reached_start: (page.events[0]?.position ?? 0) <= page.first },
        ...(options === undefined ? [] : [{ type: "config_options", session_id: session, options }]),
        this.#queue(record, []),
        { type: "session_updated", session: this.#meta(record) },
      ],
    };
  }

  async older(session: string, before: number): Promise<Json> {
    const page = await this.#service.transcript(session, { before });
    const from = page.events[0]?.position ?? page.first;
    return {
      events: page.events.flatMap((event) => {
        const result = shown(session, event);
        return result.tag === "envelope" ? [result.envelope] : [];
      }),
      next_before_seq: from <= page.first ? null : from,
      reached_start: from <= page.first,
    };
  }

  #take(session: string, page: Page): readonly Json[] {
    const known = this.#known(session);
    return page.events.flatMap((event) => {
      known.position = Math.max(known.position, event.position);
      const result = shown(session, event);
      switch (result.tag) {
        case "envelope":
          return [result.envelope];
        case "options":
          known.options = result.options;
          return [];
        case "context":
          known.context = {
            context_used: result.used,
            context_size: result.size,
            usage: { used: result.used, size: result.size, raw: result.raw, observed_at_ms: result.at },
          };
          return [];
        case "nothing":
          return [];
      }
    });
  }

  /** Reads on from the last position, whatever number of notices was lost. */
  async changed(session: string): Promise<void> {
    const known = this.#known(session);
    if (this.#opened.has(session)) {
      for (;;) {
        const after = known.position;
        const page = await this.#service.transcript(session, { after });
        for (const envelope of this.#take(session, page)) this.#send?.({ type: "event", envelope });
        if (known.position >= page.last || known.position === after) break;
      }
    }
    const record = await this.#ask({ tag: "history", session });
    if (record === undefined) return;
    this.#send?.({ type: "session_updated", session: this.#meta(record) });
    this.#send?.(this.#queue(record, []));
  }

  async receive(message: Json): Promise<void> {
    const session = message["session_id"];
    if (message["type"] === "connection_probe") {
      this.#send?.(message);
      return;
    }
    if (typeof session !== "string") return;
    switch (message["type"]) {
      case "submit": {
        const operation = message["cmid"];
        if (typeof operation !== "string") return;
        // The GUI sends its saved text again under the same ID after a reconnect.
        // The service knows that ID, so it answers with the first receipt.
        await this.#settle(
          session,
          operation,
          await this.#service.command({ tag: "prompt", operation, session, text: message["text"] }),
        );
        return;
      }
      case "permission": {
        const item = this.#known(session).record?.items.find(
          (entry) => waitingApproval(entry)?.request === message["request_id"],
        );
        const question = item === undefined ? undefined : waitingApproval(item);
        if (question === undefined) return this.#error(session, "This question is no longer open.");
        await this.#act(session, {
          tag: "approve",
          operation: `c-${crypto.randomUUID()}`,
          session,
          epoch: question.epoch,
          sequence: question.sequence,
          request: question.request,
          option: message["option_id"],
        });
        return;
      }
      case "cancel": {
        const item = this.#known(session).record?.items.find(active);
        if (item === undefined) return this.#error(session, "Nothing is running.");
        await this.#act(session, {
          tag: "stop",
          operation: `c-${crypto.randomUUID()}`,
          session,
          prompt: item.prompt,
        });
        return;
      }
      case "open_session":
        return;
      default:
        // Never silent: what the service cannot do yet is said, not swallowed.
        return this.#error(session, "Not available in the new system yet.");
    }
  }

  async #settle(session: string, operation: string, answer: Answer): Promise<void> {
    if (answer.tag === "refused") {
      this.#send?.({ type: "command_result", session_id: session, cmid: operation, outcome: "rejected", message: answer.reason });
      return;
    }
    // No evidence: say nothing. The GUI keeps the text and marks it unconfirmed.
    if (answer.tag !== "ok") return;
    const record = await this.#ask({ tag: "history", session });
    if (record !== undefined) this.#send?.(this.#queue(record, [operation]));
  }

  async #act(session: string, request: Json): Promise<void> {
    const answer = await this.#service.command(request);
    if (answer.tag === "refused") return this.#error(session, answer.reason);
    if (answer.tag !== "ok") return this.#error(session, "Unconfirmed. Check the conversation first.");
    await this.changed(session);
  }

  #error(session: string, message: string): void {
    this.#send?.({ type: "error", session_id: session, message });
  }
}
