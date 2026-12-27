import {
  decodeInput,
  Refusal,
  type T_Proposal,
} from "../../../contract/contract.generated.ts";
import {
  decodeCommand,
  decodeWritePayload,
  Refusal as Bad,
  type T_Status,
} from "../contract.generated.ts";

// Stand-in for the native accepted rows and attempt table. It never reads Pack state.
export class Native {
  session = "s";
  original = "s";
  start: string | undefined;
  readonly texts: Map<string, string> = new Map<string, string>();
  readonly writes: Map<string, string> = new Map<string, string>();
  readonly attempts: Map<string, T_Status> = new Map<string, T_Status>();
  snapshot(): unknown {
    return {
      session: this.session,
      original_session: this.original,
      ...(this.start === undefined ? {} : { start_id: this.start }),
      items: [...this.texts].map(([id, text]) => ({
        id,
        text,
        ...(this.writes.has(id) ? { attempt_id: this.writes.get(id) } : {}),
      })),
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
      const c = decodeCommand(JSON.parse(input.payload));
      if (c instanceof Bad) throw new Error("invalid command");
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
        this.attempts.set(
          input.attempt_id,
          o.tag === "not_written" && o.proof === "held_as_draft"
            ? "held_as_draft"
            : o.tag,
        );
      }
    }
    for (const e of proposal.effects) {
      if (this.attempts.has(e.effect_id)) throw new Error("repeated effect");
      this.attempts.set(e.effect_id, "pending");
      if (e.kind === "start_worker") this.start = e.effect_id;
      if (e.kind === "write_prompt") {
        const w = decodeWritePayload(JSON.parse(e.payload));
        if (w instanceof Bad) throw new Error("bad write");
        if (this.writes.has(w.prompt.id)) throw new Error("second write");
        this.writes.set(w.prompt.id, e.effect_id);
      }
    }
  }
}
