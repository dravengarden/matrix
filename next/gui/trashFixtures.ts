import { readObject, objectValue, objects } from "./fixture/inspect.ts";
import { Matrix } from "./line.ts";
import { question } from "./question.ts";
import { Service } from "./service.ts";
import { learnDrafts } from "./trash.ts";
import type { Json } from "./wire.ts";

export const row = (session: string, more: Json = {}): Json => ({
  session,
  provider: "codex",
  title: `Work ${session}`,
  created_ms: 1,
  changed_ms: 2,
  last: 0,
  activity: "idle",
  approvals: 0,
  questions: 0,
  queued: 0,
  start: { tag: "ready" },
  ...more,
});
export const cut = (): Response => new Response("", { status: 502 });
export const state = (more: Json): Response => Response.json({ gone: [], kept: [], ...more });
export const gone = (...sessions: string[]): Json[] =>
  sessions.map((session) => ({ session, archived: false }));

export const ON = { trash: true, delete_permanently: true, empty_trash: true, draft_library: true };
/** A service with these rows, where these answers follow each other. */
export function world(rows: Json[], replies: ((ask: Json) => Response)[] = [], offers: Json = ON, kept: [string, string][] = [], folders?: () => Json): {
    line: Matrix;
    asked: unknown[];
    told: Json[];
    connect: (shelf?: string[]) => Promise<void>;
    removed: () => unknown[];
    shown: (id: string) => Json | undefined;
    plan: (...ids: string[]) => Json;
    saved: Map<string, string>;
    commands: Json[];
    purge: (body: Json) => Promise<Response>;
    opens: (kind?: "item" | "all") => void;
    yes: (body: unknown) => Promise<Response>;
} {
  const asked: unknown[] = [];
  const told: Json[] = [];
  const commands: Json[] = [];
  const service = new Service((path, init) => {
    const body = init.method === "POST" ? readObject(init.body) : undefined;
  
    if (path === "/v1/folders" && folders != null) return Promise.resolve(Response.json(folders()));
    if (path === "/v1/trash") {
      asked.push(body);
      return Promise.resolve(replies.shift()?.(body ?? {}) ?? cut());
    }
    if (path === "/v1/transcript")
      return Promise.resolve(Response.json({ events: [], first: 0, last: 0 }));
      if (body === undefined) throw Error("Missing command");
    const found = rows.find((it) => it["session"] === body["session"]);
    if (body["tag"] === "trash" || String(body["tag"]).startsWith("restore")) {
      commands.push(body);
      const { operation, session, tag } = body;
      const version = found?.["trash_version"];
      return Promise.resolve(
        Response.json({ tag: "stored", operation, session, ...(tag === "trash" && version !== undefined ? { trash_version: version } : {}) }),
      );
    }
    if (body["tag"] === "list")
      return Promise.resolve(Response.json({ tag: "listing", sessions: rows }));
    return Promise.resolve(
      found === undefined ? cut() : Response.json({ tag: "record", summary: found, items: [] }),
    );
  });
  const saved = new Map<string, string>(kept);
  const store = {
    getItem: (key: string) => saved.get(key) ?? null,
    setItem: (key: string, value: string) => void saved.set(key, value),
  };
  const line = new Matrix(service, store);
  const connect = (shelf: string[] = []) =>
    line.connect((message) => told.push(message), offers, shelf);
  const removed = () =>
    told.filter((it) => it["type"] === "session_removed").map((it) => it["session_id"]);
  /** The last row of this session as the page has it. */
  const shown = (id: string): Json | undefined =>
    told
      .flatMap((it) => (it["type"] === "sessions" ? (objects(it["sessions"])) : it["type"] === "session_updated" ? [objectValue(it["session"])] : []))
      .findLast((it) => it["id"] === id);
  const plan = (...ids: string[]): Json => ({
    folders: [],
    drafts: [],
    sessions: ids.map((id) => ({ id, expected_trashed_at_ms: shown(id)?.["trashed_at_ms"] ?? 0 })),
  });
  /** The person opens the confirmation and says yes to it. */
  const opens = (kind: "item" | "all" = "item") => question.opens(kind);
  const yes = (body: unknown) => {
    question.confirms();
    return line.purge(body);
  };
  const purge = (body: Json) => {
    const count = [body["sessions"], body["drafts"]].flat().length;
    opens(count === 1 ? "item" : "all");
    return yes(body);
  };
  return { line, asked, told, connect, removed, shown, plan, saved, commands, purge, opens, yes };
}
export const trashed = (session: string, version: number, more: Json = {}): Json =>
  row(session, { trashed_ms: 5, trash_version: version, trash_content: version + 100, ...more });
export const said = async (reply: Response): Promise<[number,unknown]> => [reply.status, await reply.json()];
export const DRAFT = { id: "d", expected_revision: 1, expected_trashed_at_ms: 5 };
export const drafts = (...revisions: number[]): void =>
  learnDrafts({ entries: revisions.map((revision) => ({ id: "d", revision, deleted: true, trashed_at_ms: 5 })), purged: [] });

