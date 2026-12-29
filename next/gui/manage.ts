// What a person does with a session as a whole. The service keeps the receipt with
// the change, so asking again under the same operation never changes it twice.
import { record, type T_SessionInfo } from "../crates/service/contract.generated.ts";
import type { Service } from "./service.ts";
import type { Json } from "./wire.ts";

export interface Rename {
  readonly kind: "rename";
  readonly title: string;
}
/** Neither ends a turn, and Trash keeps the conversation and its worktree. */
export interface Trash {
  readonly kind: "hibernate" | "trash" | "restore" | "restore_shown";
  /** The move that Restore takes back. A later one stays. */
  readonly version?: number;
  readonly children?: boolean;
}
/** Starts the worker again after a refused start. The kept prompt then goes first. */
export interface Resume {
  readonly kind: "resume";
  readonly pause_mark?: string;
}
/** For every device, unlike the choices of one browser. */
export interface Mute {
  readonly kind: "mute";
  readonly muted: boolean;
}
/** The next message starts a new conversation in the same place. */
export interface Clear {
  readonly kind: "clear_conversation";
}
export type Change = Rename | Trash | Mute | Resume | Clear;
export interface Changed {
  readonly state: "done" | "refused" | "unclear";
  readonly reason?: string;
  /** Which move to the Trash it was. */
  readonly trashed?: number;
}
const NAMES = ["info", "mute", "hibernate", "rename", "trash", "queue_control", "send_first", "drafts", "context"] as const;

/** Published for the page before the first list. An older service names nothing. */
export function offered(offers: unknown, alone = true): Json {
  const on = (name: string): boolean => record(offers) && offers[name] === true;
  return {
    ...Object.fromEntries(NAMES.map((name) => [name, on(name)])),
    ...Object.fromEntries(["message_pins", "activity", "side_questions", "reviews", "undo"].filter(on).map((name) => [name, true])),
    ...(alone && on("draft_library") ? { draft_library: true } : {}),
    ...(on("message_document") ? { message_document: true } : {}),
    ...(on("conversation_pages") ? { conversation_pages: true } : {}),
    ...(on("conversation_branches") ? { conversation_branches: true } : {}),
    ...(on("work_tabs") ? { work_tabs: true } : {}),
    ...(on("worker_subagents") ? { worker_subagents: true } : {}),
    ...(alone && on("documents") ? { documents: true } : {}),
    ...(on("call_stop") ? { call_stop: true } : {}),
    ...(on("call_clear") ? { call_clear: true } : {}),
    ...(alone && on("session_login") ? { session_login: true } : {}),
    ...(alone && on("session_tools") ? { session_tools: true } : {}),
    ...(alone && on("session_provider_update") && on("session_reload") ? { session_provider_update:true } : {}),
    ...(alone && on("create_context") ? { create_context: true } : {}),
    fork: alone && on("fork"),
    ...(alone && on("trash") && on("trash_children") ? { trash_children: true } : {}),
    ...(alone && on("trash") && on("folders") && on("folder_trash") ? { folder_trash: true } : {}),
    folder_defaults: alone && on("folders") && on("folder_defaults"),
    sidebar_detach: alone && on("folders") && on("sidebar_detach"),
    session_reload: on("session_reload"),
    delivery_steer: on("delivery_steer"),
    checkpoint: on("checkpoint"),
    fork_target: alone && on("fork_target"),
    session_replace: alone && on("session_replace"),
    folders: alone && on("folders"),
    ...Object.fromEntries(["delete_permanently", "empty_trash"].filter((name) => alone && on(name)).map((name) => [name, true])),
    createOptions: on("session_options"),
  };
}

/** Where a session runs, or undefined when the service does not say. */
export async function details(
  service: Service,
  session: string,
): Promise<T_SessionInfo | undefined> {
  const answer = await service.command({ tag: "info", session });
  return answer.tag === "ok" && answer.response.tag === "info" ? answer.response : undefined;
}

export async function change(service: Service, session: string, wish: Change, operation: string = "c-" + crypto.randomUUID()): Promise<Changed> {
  const { kind, ...rest } = wish;
  const request = { tag: kind, operation, session, ...rest };
  const answer = await service.command(request);
  if (answer.tag === "unknown" && await service.confirmed(session, operation))
    return { state: "done" };
  if (answer.tag === "refused") return { state: "refused", reason: answer.reason };
  if (answer.tag === "signed_out")
    return { state: "refused", reason: "Sign in again. Nothing was changed." };
  return answer.tag === "ok" &&
    answer.response.tag === (kind === "resume" ? "accepted" : "stored") &&
    answer.response.operation === operation &&
    answer.response.session === session
    ? { state: "done", ...(answer.response.tag === "stored" && answer.response.trash_version !== undefined ? { trashed: answer.response.trash_version } : {}) }
    : { state: "unclear", reason: "Not confirmed. Look at the session before you try again." };
}
