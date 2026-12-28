import {
  decodeWorkRead,
  decodeWorkStop,
  decodeWorkList,
  fromService,
  Refusal,
  type T_WorkList,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export function activity(call: Call, available: (session: string) => boolean = () => false) {
  async function post(
    path: string,
    body: unknown,
    signal: AbortSignal,
  ): Promise<Response> {
    if (body instanceof Refusal) throw new Error("Invalid activity request");
    return call(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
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
      if (!response.ok) throw new Error("No live worker");
      const raw: unknown = await response.json();
      const answer = fromService(() => decodeWorkList(raw));
      if (answer instanceof Refusal) throw new Error("Invalid worker report");
      return answer;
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
