import { useEffect, useMemo, useRef } from "react";
import { joinedSession } from "./joinedSession";
import type { SessionMeta } from "./protocol";
import { continuationOf } from "./sessionSelection";
import type { State } from "./store/types";
import { unlistedCreatedSessions, useStoreSelector } from "./store/state";

type Lists = Pick<State, "sessionsSource" | "sessionsById" | "joinedList">;
/** `ready` is the only state in which the conversation takes a message. */
export type AskedState = "ready" | "opening" | "away" | "missing";

/** A cached list never proves that a session is gone, and for an `n-` session
 *  not even that it is there. Only its own service's list settles the choice. */
export function askedState(lists: Lists, id: string): AskedState {
  const listed = lists.sessionsById.has(id);
  const created = unlistedCreatedSessions.has(id);
  if (!joinedSession(id)) {
    return listed || created ? "ready" : lists.sessionsSource === "live" ? "missing" : "opening";
  }
  if (lists.sessionsSource !== "live") return "opening";
  if (lists.joinedList === "pending") return "away";
  // In a complete list such a row is only this device's copy.
  if (listed && lists.joinedList === "complete" && lists.sessionsById.get(id)?.history_unavailable)
    return "missing";
  if (listed) return "ready";
  if (lists.joinedList === "partial") return "away";
  return created ? "opening" : "missing";
}

export const askedTitle = {
  opening: "Opening conversation",
  away: "Conversation not loaded",
  missing: "Conversation not found",
} as const;
export const askedDetail = {
  opening: "Waiting for the session list. Nothing can be sent yet, your text is kept.",
  away: "The new Matrix cannot be reached. Nothing can be sent yet, your text is kept.",
  missing: "This conversation is not in the session list. Nothing was sent. Choose another one in Sessions.",
} as const;

export function useAskedState(id: string): AskedState {
  return useStoreSelector((snapshot) => askedState(snapshot, id));
}

/** The row that stands for the asked-for session while no list has it, so that
 *  neither the reader nor the composer moves to another conversation. */
export function askedRow(id: string, state: Exclude<AskedState, "ready">): SessionMeta {
  return {
    id,
    provider: "",
    cwd: "",
    title: askedTitle[state],
    status: state === "opening" ? "starting" : "exited",
    ...(state === "opening" ? {} : { history_unavailable: askedTitle[state] }),
  };
}

/** `null` when a list answers for the asked-for session. A session that was open
 *  here and then trashed is moved on from, and so is an old one that left the
 *  live list. */
export function useAskedSession(
  id: string | null,
  sessions: readonly SessionMeta[],
  trashed: readonly SessionMeta[],
): SessionMeta | null {
  const live = useStoreSelector((snapshot) => snapshot.sessionsSource === "live");
  const state = useStoreSelector((snapshot) => (id === null ? "ready" : askedState(snapshot, id)));
  const loaded = useStoreSelector((snapshot) => snapshot.sessionsSource !== "none");
  const listed = id !== null && sessions.some((session) => session.id === id);
  const opened = useRef<string | null>(null);
  useEffect(() => {
    if (live && listed) opened.current = id;
  }, [id, live, listed]);
  const left = live && opened.current === id &&
    (!joinedSession(id ?? undefined) || trashed.some((session) => session.id === id));
  const absent =
    id !== null && loaded && !listed && !left && continuationOf(sessions, id, trashed) === undefined;
  return useMemo(
    () => (id === null || !absent || state === "ready" ? null : askedRow(id, state)),
    [id, absent, state],
  );
}
