import {
  decodeInput,
  Refusal,
  type T_Proposal,
} from "../../../contract/contract.generated.ts";
import {
  decodeCommand,
  type T_Question,
  decodeWorker,
  decodeNotifyPayload,
  type T_NotifyPayload,
  decodeWritePayload,
  Refusal as Bad,
  type T_Status,
} from "../contract.generated.ts";

// Stand-in for the native accepted rows and attempt table. It never reads Pack state.
export class Native {
  session = "s";
  readonly replies: Map<string, string> = new Map<string, string>();
  readonly ended: Map<string, string> = new Map<string, string>();
  readonly notices: (T_NotifyPayload & { id: string })[] = [];
  readonly questions: { source: object; request: string; text: string }[] = [];
  readonly answered: { question: T_Question; answer_id: string }[] = [];
  private readonly open: Map<string, T_Question> = new Map();
  private readonly pending: Map<string, T_Question> = new Map();
  question(source: object, body: object): object {
    if (
      "tag" in body &&
      body.tag === "question" &&
      "text" in body &&
      typeof body.text === "string" &&
      "request" in body &&
      typeof body.request === "string"
    ) {
      const { text, ...ref } = body;
      this.questions.push({ source, request: body.request, text });
      return ref;
    }
    return body;
  }
  start: string | undefined;
  readonly texts: Map<string, string> = new Map<string, string>();
  readonly writes: Map<string, string> = new Map<string, string>();
  readonly attempts: Map<string, T_Status> = new Map<string, T_Status>();
  snapshot(): unknown {
    const initial =
      this.start === undefined ? "held" : this.attempts.get(this.start);
    const status =
      initial === "held"
        ? "held"
        : initial === "written"
          ? "ready"
          : initial === "pending"
            ? "starting"
            : initial === "not_written"
              ? "refused"
              : "unknown";
    return {
      session: this.session,
      questions: this.questions.slice(-128),
      answers: this.answered.slice(-128),
      start: {
        ...(this.start === undefined ? {} : { id: this.start }),
        status,
        reason: status === "unknown" ? "Start unknown." : status,
      },
      notices: this.notices.map(({ session: _session, ...notice }) => notice),
      items: [...this.texts].map(([id, text]) => {
        const attempt = this.writes.get(id);
        const result =
          attempt === undefined ? "waiting" : this.attempts.get(attempt);
        const location =
          this.ended.get(id) ??
          (result === "waiting"
            ? "waiting"
            : result === "written"
              ? "running"
              : result === "not_written"
                ? "not_sent"
                : result === "pending"
                  ? "being_sent"
                  : "unknown");
        return {
          id,
          text,
          status: location,
          reason: location === "unknown" ? "Delivery unknown." : location,
          ...(attempt === undefined ? {} : { attempt_id: attempt }),
        };
      }),
      attempts: [...this.attempts].map(([attempt_id, status]) => ({
        attempt_id,
        status,
      })),
    };
  }
  commit(raw: unknown, proposal: T_Proposal): void {
    const input = decodeInput(raw);
    if (input instanceof Refusal) throw new Error("invalid fixture");
    if (input.tag === "message") {
      if (proposal.answer?.tag !== "accepted") return;
      const c = decodeCommand(JSON.parse(input.payload));
      if (c instanceof Bad) throw new Error("invalid command");
      if (c.tag === "approve") {
        const q = this.open.get(c.request);
        const id = proposal.effects.find(
          (e) => e.kind === "answer_permission",
        )?.effect_id;
        if (q !== undefined && id !== undefined) this.pending.set(id, q);
      }
      if (c.tag === "create") this.session = c.session;
      if (c.tag === "restart" && c.restored) {
        for (const [id, status] of this.attempts)
          if (status === "pending") this.attempts.set(id, "unknown");
      }
      const p =
        c.tag === "create"
          ? c.first
          : c.tag === "submit"
            ? c.prompt
            : undefined;
      if (p !== undefined && p.text.trim() !== "" && !this.texts.has(p.id))
        this.texts.set(p.id, p.text);
    }
    if (
      input.tag === "timer" &&
      this.attempts.get(input.timer_id) === "pending"
    )
      this.attempts.set(input.timer_id, "unknown");
    if (input.tag === "effect_result") {
      const old = this.attempts.get(input.attempt_id);
      if (old === "pending" || old === "unknown") {
        const o = input.outcome;
        const q = this.pending.get(input.attempt_id);
        if (q !== undefined && o.tag === "written") {
          this.answered.push({ question: q, answer_id: input.attempt_id });
          this.pending.delete(input.attempt_id);
          this.open.delete(q.request);
        }
        this.attempts.set(
          input.attempt_id,
          o.tag === "not_written" && o.proof === "held_as_draft"
            ? "held_as_draft"
            : o.tag,
        );
      }
    }
    if (input.tag === "worker_event") {
      const w = decodeWorker(JSON.parse(input.payload));
      if (!(w instanceof Bad) && w.tag === "question")
        this.open.set(w.request, w);
      if (
        !(w instanceof Bad) &&
        w.source.session === this.session &&
        (w.tag === "finished" || w.tag === "exit")
      ) {
        for (const [id, attempt] of this.writes)
          if (attempt === w.source.attempt_id)
            this.ended.set(
              id,
              w.tag === "finished" && w.reply !== undefined
                ? "answered"
                : "ended_without_reply",
            );
      }
    }
    for (const e of proposal.effects) {
      if (this.attempts.has(e.effect_id)) throw new Error("repeated effect");
      this.attempts.set(e.effect_id, "pending");
      if (e.kind === "start_worker") this.start = e.effect_id;
      if (e.kind === "notify") {
        const n = decodeNotifyPayload(JSON.parse(e.payload));
        if (n instanceof Bad) throw new Error("bad notice");
        this.notices.push({ ...n, id: e.effect_id });
      }
      if (e.kind === "write_prompt") {
        const w = decodeWritePayload(JSON.parse(e.payload));
        if (w instanceof Bad) throw new Error("bad write");
        if (this.writes.has(w.prompt.prompt)) throw new Error("second write");
        this.writes.set(w.prompt.prompt, e.effect_id);
      }
    }
  }
}
