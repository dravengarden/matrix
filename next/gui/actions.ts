import { array, record, type T_Summary } from "../crates/service/contract.generated.ts";
import type { Offered } from "./checkout.ts";
import { announceBack, replaced, type Replaced } from "./configRevert.ts";
import { notForkable } from "./fork.ts";
import { acknowledged, type Service } from "./service.ts";
import { accountOf } from "./names.ts";
import { agentId, type Told } from "./placements.ts";
import { Retry } from "../install/claude-guard.ts";
import type { Json } from "./wire.ts";

type Receipts = Pick<Storage, "getItem" | "setItem">;
export interface Outcome {
  readonly state: string;
  readonly reason?: string;
}

export class Actions {
  #options = false;
  uploads = false;
  deliveryPolicy = false;
  draftOrder = false;
  drafts = false;
  queueControl = false;
  sendFirst = false;
  /** A text which waits already can ask the agent to come to an end. */
  wrapWaiting = false;
  moveDraft = false;
  scheduleDraft = false;
  #compact = false;
  readonly selection: Set<string> = new Set();
  explain = false;
  /** An answer names the place of its question, and the service compares it. */
  answerPosition = false;
  #fork = false;
  #offers: unknown;
  readonly #rows = new Map<string, T_Summary>();
  readonly service: Service;
  readonly #retry: Retry;
  constructor(service: Service) {
    this.service = service;
    this.#retry = new Retry(service);
  }
  reset(offers: unknown): void {
    this.#rows.clear();
    this.#offers = offers;
    this.selection.clear();
    if (record(offers) && array(offers["selection_review"])) {
      for (const machine of offers["selection_review"]) if (typeof machine === "string") this.selection.add(machine);
    }
    this.#retry.reset(offers);
    this.#options = record(offers) && offers["session_options"] === true;
    this.#fork = record(offers) && offers["fork"] === true;
    this.answerPosition = record(offers) && offers["answer_position"] === true;
    this.explain = this.#fork && record(offers) && offers["review_explain"] === true;
    this.uploads = record(offers) && offers["uploads"] === true;
    this.queueControl = record(offers) && offers["queue_control"] === true;
    this.sendFirst = record(offers) && offers["send_first"] === true;
    this.wrapWaiting = this.sendFirst && this.queueControl && record(offers) && offers["wrap_waiting"] === true;
    this.deliveryPolicy = record(offers) && offers["delivery_policy"] === true;
    this.drafts = record(offers) && offers["drafts"] === true;
    this.draftOrder = this.drafts && record(offers) && offers["draft_order"] === true;
    this.moveDraft = this.drafts && record(offers) && offers["move_draft"] === true;
    this.scheduleDraft = this.drafts && record(offers) && offers["schedule_draft"] === true;
    this.#compact = record(offers) && offers["compact"] === true;
  }
  row(session: string): T_Summary | undefined {
    return this.#rows.get(session);
  }
  close(): void {
    this.#retry.reset();
  }
  forget(session: string): void {
    this.#retry.forget(session);
    this.#rows.delete(session);
  }
  show(row: T_Summary): Json {
    const prior = this.#rows.get(row.session);
    const back = prior === undefined ? undefined : JSON.stringify(this.replaced(row.session));
    this.#rows.set(row.session, row);
    if (back !== undefined && back !== JSON.stringify(this.replaced(row.session))) announceBack(row);
    if (this.deliveryPolicy && prior !== undefined && row.policy_revision !== prior.policy_revision &&
        typeof window !== "undefined") window.dispatchEvent(new Event("cowboy:delivery-policy"));
    this.#retry.see(row);
    return {
      ...(this.#options &&
      array(row.options) &&
      row.options.some((o) => record(o) && supported(o["id"]))
        ? { next_options: true }
        : {}),
      ...this.#mode(row),
      ...this.#copies(row),
      ...(row.files === true ? { next_files: true } : {}),
      ...(row.start.tag === "refused" && row.trashed_ms === undefined ? { next_resume: true } : {}),
      ...(row.again === undefined ? {} : { next_again: row.again }),
      ...(row.holds === undefined ? {} : { next_holds: row.holds }),
      ...(row.tree === true ? { next_tree: true } : {}),
      ...(row.folder === undefined ? {} : { next_folder: row.folder }),
      ...(row.changes === true ? { next_changes: true } : {}),
      ...(row.calls === true ? { next_calls: true } : {}),
      ...(this.uploads ? { next_uploads: true } : {}),
      ...(row.wrap !== undefined ? { wrap_up_steering: true } : {}),
      ...(row.steer?.target !== undefined ? { supports_current_turn: true } : {}),
      ...(row.steer === undefined ? {} : { next_steer_prompt: row.steer.prompt }),
    };
  }
  #copies(row: T_Summary): Json {
    const reason = this.#fork ? notForkable(row) : undefined;
    const account = row.fork_account === undefined ? undefined : accountOf(this.#offers, row.fork_account);
    return {
      ...(reason === undefined ? {} : { next_fork: reason }),
      ...(account !== undefined ? {provider_account_id:account,agent_id:agentId(row.provider,account)} : {}),
      ...(row.agent !== undefined ? { agent_id: row.agent.id, agent_revision: row.agent.revision } : {}),
      ...(row.continued_from !== undefined ? { continued_from: row.continued_from } : {}),
      ...(row.handoff_resumed === true ? { handoff_resumed: true } : {}),
      ...(row.forked === undefined ? {} : { forked_from: row.forked.session }),
    };
  }
  /** What the workers of the listed sessions can be set to, the newest session first. */
  told(): Told[] {
    return [...this.#rows.values()]
      .toSorted((a, b) => b.created_ms - a.created_ms)
      .map((row) => ({ provider: row.provider, options: row.options }));
  }

  /** Compact and Clear: true, or why not now. Missing without the offer. */
  conversation({ clear, activity }: T_Summary, commands: unknown): Json {
    const compact = !array(commands)
      ? commands
      : commands.some((c) => record(c) && c["name"] === "compact" && c["held"] === undefined) ||
        "This agent has no compact command";
    return {
      ...(this.#compact && compact !== undefined ? { next_compact: compact } : {}),
      ...(clear === true
        ? { next_clear: activity === "idle" || "Wait until the turn ends, or stop it first" }
        : {}),
    };
  }
  /** Whether the service searches files for this session. An older one never does. */
  files(session: string): boolean {
    return this.#rows.get(session)?.files === true;
  }
  get rows(): readonly T_Summary[] {
    return [...this.#rows.values()];
  }
  /** What of its checkout the service shows for this session. */
  checkout(session: string): Offered {
    const row = this.#rows.get(session);
    return { ...(row?.pulls === true ? { pulls: true } : {}), ...(row?.extensions === true ? { extensions: true } : {}), ...(row?.worktree !== undefined ? { worktree: row.worktree } : {}), ...(row?.repository === true ? { repository: true } : {}), tree: row?.tree === true, changes: row?.changes === true };
  }
  // The service names the mode of the next turn, the worker the one it has now.
  #mode({ mode, options }: T_Summary): Json {
    let now: unknown;
    for (const option of array(options) ? options : [])
      if (record(option) && option["id"] === MODE) now = option["currentValue"];
    if (mode === undefined || typeof now !== "string") return {};
    return { next_mode: true, ...(now === mode ? {} : { next_mode_now: now }) };
  }
  /** What the page shows as chosen. The worker takes a mode over only before its next prompt. */
  shown(session: string, options: unknown): unknown {
    const mode = this.#rows.get(session)?.mode;
    if (!array(options)) return options;
    return options.map((option) => {
      if (!record(option)) return option;
      const { nextValue, ...reported } = option;
      if (option["id"] === MODE && mode !== undefined) return { ...reported, currentValue: mode };
      if (this.#options && this.#rows.get(session)?.options === options &&
          supported(option["id"]) && typeof nextValue === "string" && offered(option, nextValue))
        return { ...reported, currentValue: nextValue };
      return reported;
    });
  }
  /** What the next prompt would change, with the values that the worker has now. */
  replaced(session: string): Replaced {
    const options = this.#rows.get(session)?.options;
    return replaced(options, this.shown(session, options));
  }
  async set(session: string, message: Json): Promise<string | undefined> {
    const option = message["config_id"];
    const value = message["value"];
    const row = this.#rows.get(session);
    const options = row?.options;
    if (
      !(option === MODE ? row?.mode !== undefined : this.#options && supported(option)) ||
      !array(options) ||
      !options.some((o) => record(o) && o["id"] === option && offered(o, value))
    )
      return "This setting is not available.";
    const operation = "c-" + crypto.randomUUID();
    const result = await this.service.command({
      tag: "set_option",
      session,
      operation,
      option,
      value,
    });
    if (result.tag === "refused") return result.reason;
    return acknowledged(result, "stored", session, operation) ? undefined : "Setting unconfirmed. Check the conversation.";
  }
  async steer(
    session: string,
    prompt: string,
    text: string,
    operation: string,
    storage: Receipts,
    canSubmit?: (session: string) => boolean,
  ): Promise<Outcome> {
    const key = "matrix.steer." + JSON.stringify([session, operation]);
    const unclear = {
      state: "unclear",
      reason: "Steer unconfirmed. Check the conversation before acting.",
    };
    const seen = storage.getItem(key) !== null;
    if (!seen) {
      if (
        !session.startsWith("n-") ||
        canSubmit?.(session) === false ||
        this.#rows.get(session)?.steer?.prompt !== prompt ||
        text.trim() === "" ||
        text.trimStart().startsWith("/")
      )
        return { state: "not_delivered", reason: "Steer is unavailable for this turn or text." };
      storage.setItem(key, "1");
    }
    const answer = await this.service.command(
      seen
        ? { tag: "lookup", operation, session }
        : { tag: "steer", session, prompt, operation, text },
    );
    if (!seen && answer.tag === "refused") return { state: "not_delivered", reason: answer.reason };
    if (answer.tag !== "ok") return unclear;
    const result = answer.response;
    if (
      !seen &&
      result.tag === "accepted" &&
      result.session === session &&
      result.operation === operation
    )
      return { state: "waiting" };
    if (
      result.tag !== "lookup_result" ||
      result.operation !== operation ||
      result.record.summary.session !== session
    )
      return unclear;
    const found = result.record.items
      .find((i) => i.prompt === prompt)
      ?.steers?.find((s) => s.operation === operation && s.text === text);
    return found ?? unclear;
  }
}
const MODE = "mode";
function supported(id: unknown): boolean {
  return id === "model" || id === "effort" || id === "reasoning_effort" || id === "thought_level";
}
function offered(option: Json, value: unknown): boolean {
  if (option["type"] === "boolean") return typeof value === "boolean";
  const values = option["options"];
  return (
    typeof value === "string" &&
    array(values) &&
    values.some(
      (v) =>
        record(v) &&
        (v["value"] === value ||
          (array(v["options"]) && v["options"].some((c) => record(c) && c["value"] === value))),
    )
  );
}

export function queuedEnd(summary: T_Summary): boolean {
  return summary.issue?.input_id.startsWith("end:" + summary.session + ":") === true;
}

export function status(summary: T_Summary): string {
  // The old worker of a release switch ends on purpose.
  if (summary.updating !== undefined) return "starting";
  if (summary.broken === "failed_start") return "crashed";
  switch (summary.start.tag) {
    case "refused":
    case "unknown":
      return "crashed";
    case "held":
    case "waiting":
    case "starting":
      return "starting";
    case "ready":
      // The turn, if one ran, ended with its worker.
      if (summary.cut !== undefined) return summary.again === "going" ? "starting" : summary.cut;
      if (summary.activity === "busy" || (summary.activity === "stopping" && !queuedEnd(summary))) return "busy";
      if (summary.activity === "starting") return "starting";
      if (summary.broken === "interrupted") return "interrupted";
      return summary.worker?.state === "ended" ? "exited" : "running";
  }
}
