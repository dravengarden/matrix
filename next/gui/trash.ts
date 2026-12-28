// Permanent deletion and the waiting time of the Trash. The page asks as it asks
// the old server. A session leaves the list only with the word of the service.
import {
  array,
  decodeTrashAsk,
  record,
  Refusal,
  type T_GoneItem,
  type T_TrashAsk,
  type T_TrashState,
} from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

export type Shelved =
  | { readonly tag: "ok"; readonly state: T_TrashState }
  | { readonly tag: "refused"; readonly reason: string }
  | { readonly tag: "unknown" };

/** The page waits fifteen seconds for its whole plan, so one lost answer must fit. */
const TOGETHER = 32;
const no = (error: string, status: number): Response => Response.json({ error }, { status });
const CANNOT = (what: string): string =>
  `Trash holds ${what} that cannot be deleted here. Nothing was deleted.`;
const CHANGED = "Trash metadata is still syncing; refresh and try again.";

function chunks<T>(list: readonly T[], size: number): T[][] {
  const parts: T[][] = [];
  for (let at = 0; at < list.length; at += size) parts.push(list.slice(at, at + size));
  return parts;
}
function decoded(raw: unknown): T_TrashAsk | undefined {
  const ask = decodeTrashAsk(raw);
  return ask instanceof Refusal ? undefined : ask;
}

/** Which of these the service deleted for good. Without a clear answer: none. */
export async function gone(service: Service, sessions: readonly string[]): Promise<T_GoneItem[]> {
  const found: T_GoneItem[] = [];
  for (const part of chunks(sessions, 1000)) {
    const ask = decoded({ tag: "gone", sessions: part });
    const answer = ask === undefined ? undefined : await service.trash(ask);
    if (answer?.tag !== "ok") continue;
    found.push(...answer.state.gone.filter((item) => part.includes(item.session)));
  }
  return found;
}

export interface Rows {
  readonly title: (session: string) => string;
  readonly removed: (items: readonly T_GoneItem[]) => void;
  /** Deletes drafts of the library, all or none. Undefined where there is none. */
  readonly drafts: (targets: readonly unknown[]) => Promise<Response | undefined>;
}

/** `POST /api/trash/purge-plan`. What could not go stays in Trash and is named. */
export async function purge(service: Service, body: unknown, rows: Rows): Promise<Response> {
  if (!record(body) || !array(body["sessions"])) return no("Invalid Trash change.", 400);
  // A folder of this service is removed at once and never in Trash.
  const [folders, drafts] = [body["folders"] ?? [], body["drafts"] ?? []];
  if (!array(folders) || folders.length > 0 || !array(drafts)) return no(CANNOT("folders"), 409);
  const wanted: { session: string; since: unknown }[] = [];
  for (const item of body["sessions"]) {
    if (!record(item) || typeof item["id"] !== "string") return no(CHANGED, 409);
    wanted.push({ session: item["id"], since: item["expected_trashed_at_ms"] });
  }
  const asks = chunks(wanted, TOGETHER).map((sessions) => decoded({ tag: "erase", sessions }));
  if (asks.some((ask) => ask === undefined)) return no(CHANGED, 409);

  // They go first: a refusal there leaves the whole Trash as it is.
  let purged: unknown[] = [];
  if (drafts.length > 0) {
    const reply = await rows.drafts(drafts);
    const said: unknown = await reply?.json().catch(() => undefined);
    if (reply === undefined || !record(said)) return no(CANNOT("drafts"), 409);
    if (!reply.ok)
      return no(typeof said["error"] === "string" ? said["error"] : CANNOT("drafts"), reply.status);
    if (array(said["entries"])) purged = said["entries"].filter((it) => record(it) && it["purged"] === true);
  }
  const deleted = new Set<string>();
  const kept: string[] = [];
  let unclear: string | undefined;
  for (const ask of asks) {
    if (ask === undefined || unclear !== undefined) continue;
    let answer = await service.trash(ask);
    // The first answer was lost. What is deleted already is only named again.
    if (answer.tag === "unknown") answer = await service.trash(ask);
    if (answer.tag !== "ok") {
      unclear =
        answer.tag === "refused" ? answer.reason : "Not confirmed. Look at the Trash before you try again.";
      continue;
    }
    for (const item of answer.state.gone) deleted.add(item.session);
    rows.removed(answer.state.gone);
    for (const { session, reason } of answer.state.kept)
      kept.push(`"${rows.title(session)}": ${reason}`);
  }
  if (unclear === undefined && kept.length === 0 && wanted.every((it) => deleted.has(it.session)))
    return Response.json({ purged_drafts: purged });
  const count = wanted.filter((it) => deleted.has(it.session)).length;
  const done =
    count > 0
      ? `${String(count)} of ${String(wanted.length)} deleted. `
      : unclear === undefined
        ? drafts.length > 0
          ? "The drafts are deleted. "
          : "Nothing was deleted. "
        : "";
  const more = kept.length > 3 ? ` ${String(kept.length - 3)} more stay in Trash.` : "";
  const reasons = [...kept.slice(0, 3), ...(unclear === undefined ? [] : [unclear])].join("; ");
  return no(`${done}${reasons}.${more}`.replace(/\.\.$/, "."), unclear === undefined ? 409 : 503);
}

const preferences = ({ retention }: T_TrashState, dataset: unknown): Response | undefined =>
  retention === undefined
    ? undefined
    : Response.json({
        preferences: {
          revision: retention.revision,
          values: { retention_days: retention.days },
        },
        dataset: { dataset_id: dataset },
      });

/** `GET /api/preferences/trash`, or undefined without a waiting time. */
export async function waits(service: Service, dataset: unknown): Promise<Response | undefined> {
  const answer = await service.trash();
  return answer.tag === "ok"
    ? preferences(answer.state, dataset)
    : no("Trash settings are unavailable.", 503);
}

/** `PUT /api/preferences` of the Trash. The service keeps the operation with the choice. */
export async function keepFor(
  service: Service,
  body: Json,
  dataset: unknown,
): Promise<Response | undefined> {
  const changes = body["changes"];
  const ask = decoded({
    tag: "keep_for",
    operation: body["operation"],
    revision: body["expected_revision"],
    days: record(changes) ? changes["retention_days"] : undefined,
  });
  if (ask === undefined) return no("Choose 1 to 365 days.", 400);
  let answer = await service.trash(ask);
  if (answer.tag === "unknown") answer = await service.trash(ask);
  if (answer.tag === "ok") return preferences(answer.state, dataset);
  return answer.tag === "refused"
    ? no(answer.reason, 409)
    : no("Not confirmed. Look at the setting before you try again.", 503);
}
