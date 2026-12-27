import { array, record, type T_Summary } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

type Receipts = Pick<Storage, "getItem" | "setItem">;
export interface Outcome {
  readonly state: string;
  readonly reason?: string;
}

export class Actions {
  #options = false;
  uploads = false;
  readonly #rows = new Map<string, T_Summary>();
  readonly service: Service;
  constructor(service: Service) {
    this.service = service;
  }
  reset(offers: unknown): void {
    this.#rows.clear();
    this.#options = record(offers) && offers["session_options"] === true;
    this.uploads = record(offers) && offers["uploads"] === true;
  }
  show(row: T_Summary): Json {
    this.#rows.set(row.session, row);
    return {
      ...(this.#options &&
      array(row.options) &&
      row.options.some((o) => record(o) && supported(o["id"]))
        ? { next_options: true }
        : {}),
      ...(this.uploads ? { next_uploads: true } : {}),
      ...(row.steer === undefined ? {} : { next_steer_prompt: row.steer.prompt }),
    };
  }
  async set(session: string, message: Json): Promise<string | undefined> {
    const option = message["config_id"];
    const value = message["value"];
    const options = this.#rows.get(session)?.options;
    if (
      !this.#options ||
      !supported(option) ||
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
    if (
      result.tag === "ok" &&
      result.response.tag === "stored" &&
      result.response.operation === operation &&
      result.response.session === session
    )
      return undefined;
    return "Setting unconfirmed. Check the conversation.";
  }
  async steer(
    session: string,
    prompt: string,
    text: string,
    operation: string,
    storage: Receipts,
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
