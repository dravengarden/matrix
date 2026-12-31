import { isTruthy } from "./truth.ts";
import {
  record, type T_Summary, type T_Call, type T_CallPage, type T_CallText,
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

export function reviews(call: Call, sessions: () => readonly T_Summary[] = () => []) {
  // The page uses the checkout directory for Review and Worktrees. Placement
  // and review requests need the project name belonging to this session.
  function projectOf(directory: string, session?: string): string {
    if (!directory.startsWith("/")) return directory;
    const projects = new Set(sessions()
      .filter((row) => row.worktree === directory && (session === undefined || row.session === session))
      .map((row) => row.project));
    const [project] = projects;
    if (projects.size !== 1 || (project == null || project === "")) throw new Error("Review project unavailable");
    return project;
  }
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
    async accounts(directory: string): Promise<{provider:string; account:string}[]> {
      const project = projectOf(directory);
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
      if (!record(raw) || typeof raw["session"] !== "string") throw new Error("Invalid review source");
      const request = raw["request"];
      const body = record(request) && typeof request["project"] === "string"
        ? { ...raw, request: { ...request, project: projectOf(request["project"], raw["session"]) } }
        : raw;
      const data = await post("/v1/reviews", decodeReviewStart(body));
      const row = fromService(() => decodeCall(data));
      if (row instanceof Refusal || row.purpose !== "review")
        throw new Error("Unconfirmed review");
      return row;
    },
    async list(session: string, before?: number): Promise<T_CallPage> {
      const data = await post(
        "/v1/reviews/read",
        decodeReviewRead({ session, ...(isTruthy(before) ? { before } : {}) }),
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
