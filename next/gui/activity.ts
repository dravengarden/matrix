import { isTruthy } from "./truth.ts";
import {
  decodeWorkRead,
  decodeWorkStop,
  decodeWorkList,
  fromService,
  Refusal,
  type T_WorkList,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

type Assignments = (session: string, worker: string) => ReadonlySet<number> | undefined;

export function activity(call: Call, available: (session: string) => boolean = () => false, assignments?: Assignments) {
  async function post(
    path: string,
    body: unknown,
    signal: AbortSignal,
  ): Promise<Response> {
    if (body instanceof Refusal) throw new Error("Invalid activity request");
    return call(path, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        ...(path === "/v1/activity" ? { "matrix-reads": "activity_absent" } : {}),
      },
      signal,
      body: JSON.stringify(body),
    });
  }
  return {
    async list(session: string, signal: AbortSignal): Promise<T_WorkList> {
      if (!available(session)) throw new Error("No live worker");
      const response = await post(
        "/v1/activity",
        decodeWorkRead({ session }),
        signal,
      );
      // No current worker is different from a current report with zero rows.
      if (response.status === 204 || !response.ok) throw new Error("No live worker");
      const raw: unknown = await response.json();
      const answer = fromService(() => decodeWorkList(raw));
      if (answer instanceof Refusal) throw new Error("Invalid worker report");
      // A transcript child already has its own reader and stop target.
      // Keep every other worker row, including tasks without a transcript.
      const shown = assignments?.(session, answer.worker);
      if (!isTruthy(shown?.size)) return answer;
      return {
        ...answer,
        rows: answer.rows.filter(
          (r) => r.kind !== "subagent" || r.slot !== 0 || !shown.has(r.position),
        ),
      };
    },
    async stop(input: unknown): Promise<void> {
      const response = await post(
        "/v1/activity/stop",
        decodeWorkStop(input),
        AbortSignal.timeout(15000),
      );
      if (response.status !== 202)
        throw new Error("Stop unconfirmed. Check the current worker report.");
    },
  };
}
