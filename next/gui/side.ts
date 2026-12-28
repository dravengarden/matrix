import {
  decodeSideAsk,
  decodeSideRead,
  decodeSideReply,
  fromService,
  Refusal,
  type T_SideReply,
} from "../crates/service/contract.generated.ts";
import type { Call } from "./service.ts";

export function side(call: Call, supports: (session: string) => boolean) {
  async function post(path: string, body: unknown): Promise<Response> {
    if (body instanceof Refusal) throw new Error("Invalid question");
    return call(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      signal: AbortSignal.timeout(15000),
      body: JSON.stringify(body),
    });
  }
  return {
    async read(session: string, operation?: string): Promise<T_SideReply> {
      // The global offer enables polling even while viewing another provider.
      // A prior operation still needs its authoritative receipt.
      if (!operation && !supports(session)) throw new Error("No side question provider");
      const response = await post(
        "/v1/side/read",
        decodeSideRead({ session, ...(operation ? { operation } : {}) }),
      );
      if (!response.ok) throw new Error("No live worker");
      const raw: unknown = await response.json();
      const answer = fromService(() => decodeSideReply(raw));
      if (answer instanceof Refusal) throw new Error("Invalid side answer");
      return answer;
    },
    async ask(input: unknown): Promise<boolean> {
      const response = await post("/v1/side", decodeSideAsk(input));
      if (response.status === 202) return true;
      if (response.status === 409 || response.status === 403) return false;
      throw new Error("Question unconfirmed");
    },
  };
}
