// "Back" in Session Settings. The worker takes a choice over only before its
// next prompt. Until then the value it reports is the one before the change,
// so nothing else has to remember it.
import { array, record, type T_Summary } from "../crates/service/contract.generated.ts";
import type { Actions } from "./actions.ts";
import { TRASHED } from "./service.ts";

/** The option as the worker reports it, and the value the person chose instead. */
export type Replaced = Readonly<Record<string, string | boolean>>;

/** The page reads Back again when it hears of this session. */
export function announceBack(row: T_Summary): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent("cowboy:preferences-changed",
    { detail: { ["session_config_revert:" + row.session]: row.order ?? 0 } }));
}

export function replaced(reported: unknown, shown: unknown): Replaced {
  if (!array(reported) || !array(shown)) return {};
  const values: Record<string, string | boolean> = {};
  for (const [at, option] of reported.entries()) {
    const wish: unknown = shown[at];
    if (!record(option) || !record(wish) || typeof option["id"] !== "string") continue;
    const now = option["currentValue"];
    if ((typeof now === "string" || typeof now === "boolean") && now !== wish["currentValue"])
      values[option["id"]] = now;
  }
  return values;
}

export async function configRevert(actions: Actions, session: string, method: string): Promise<Response> {
  const row = actions.row(session);
  if (row === undefined) return new Response("unknown session", { status: 404 });
  const revision = row.order ?? 0;
  const values = { ...actions.replaced(session) };
  if (method === "GET") return Response.json({ revision, values });
  const refuse = (reason: string) => new Response(reason, { status: 409 });
  if (row.trashed_ms !== undefined) return refuse(TRASHED);
  if (Object.keys(values).length === 0)
    return refuse("Nothing to go back to: a message was sent since the change");
  // In the order of the agent: a model first, its effort after it.
  for (const [option, value] of Object.entries(values)) {
    const reason = await actions.set(session, { config_id: option, value });
    if (reason !== undefined) return refuse(reason);
    delete values[option];
  }
  return Response.json({ revision, values });
}
