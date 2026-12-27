import type { SessionMeta } from "../protocol";
import { send, useStoreSelector } from "../store";
import { rt } from "../store/state";

/** The row of a session, with what the service offers for it. */
export function sessionMeta(id: string): SessionMeta | undefined {
  return rt.state.sessions.find((row) => row.id === id);
}
export function useSessionMeta(id: string | null | undefined): SessionMeta | undefined {
  return useStoreSelector((state) => state.sessions.find((row) => row.id === id));
}

/** False when there is no connection to send it on. */
export function chooseOption(id: string, option: string, value: string | boolean): boolean {
  return send({ type: "set_config_option", session_id: id, config_id: option, value });
}
