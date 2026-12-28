import {
  type T_Call, type T_CallPage, type T_CallText,
  decodeCall,
  decodeCallPage,
  decodeCallText,
  decodeReviewStart,
  decodeReviewRead,
  Refusal,
  fromService,
} from "../crates/service/contract.generated.ts";
import { choices } from "./placements.ts";
import type { Call } from "./service.ts";

export function reviews(call: Call) {
  async function post(path: string, body: unknown): Promise<unknown> {
    if (body instanceof Refusal) throw new Error("Invalid review request");
    const response = await call(path, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      signal: AbortSignal.timeout(15000),
    });
    if (!response.ok) throw new Error("Review unavailable");
    return response.json();
  }
  return {
    async accounts(project: string): Promise<{provider:string; account:string}[]> {
      const response = await call("/v1/projects", {
        signal: AbortSignal.timeout(15000),
      });
      const data: unknown = await response.json();
      return ["codex", "antigravity"].flatMap((provider) =>
        choices(data, provider)
          .filter((c) => c.project === project)
          .map((c) => ({ provider, account: c.account })),
      );
    },
    async start(raw: unknown): Promise<T_Call> {
      const data = await post("/v1/reviews", decodeReviewStart(raw));
      const row = fromService(() => decodeCall(data));
      if (row instanceof Refusal || row.purpose !== "review")
        throw new Error("Unconfirmed review");
      return row;
    },
    async list(session: string, before?: number): Promise<T_CallPage> {
      const data = await post(
        "/v1/reviews/read",
        decodeReviewRead({ session, ...(before ? { before } : {}) }),
      );
      const page = fromService(() => decodeCallPage(data));
      if (page instanceof Refusal) throw new Error("Invalid reviews");
      return page;
    },
    async result(session: string, id: string, offset: number): Promise<T_CallText> {
      const data = await post(
        "/v1/reviews/read",
        decodeReviewRead({ session, result: { call: id, offset } }),
      );
      const page = fromService(() => decodeCallText(data));
      if (page instanceof Refusal) throw new Error("Invalid result");
      return page;
    },
  };
}
