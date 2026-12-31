// The sign-in of the new Matrix in the words of the present GUI. Its own
// login page, its lock after the end of a sign-in and its sign-out show it.
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

/** `leaving` is the push address the service forgets with the sign-in. */
export async function endHere(call: Call, leaving?: string): Promise<boolean> {
  try {
    const reply = await call("/auth/sign-out", {
      method: "POST",
      credentials: "same-origin",
      redirect: "error",
      cache: "no-store",
      signal: AbortSignal.timeout(15000),
      ...(leaving === undefined ? {} : { headers: { "content-type": "application/json" }, body: leaving }),
    });
    return reply.status === 204;
  } catch {
    return false;
  }
}

const METHOD = "matrix";
/** The one way to sign in: the page of the service, in the same window. */
const ways: Json = {
  providers: [
    { id: METHOD, display_name: "Matrix", button_label: "Sign in", start_url: "/auth/sign-in" },
  ],
  password_enabled: false,
  login_method_order: [METHOD],
  registration: { enabled: false, mode: "disabled", accepts_registration: false },
  logout: { provider_logout: "never", backchannel_logout: false },
};
/** With this the GUI locks the open page and keeps everything typed in it. */
const DAY_MS = 86_400_000;
const session: Json = {
  activity_sliding_enabled: false,
  idle_timeout_ms: DAY_MS,
  passkey_max_age_ms: DAY_MS,
  passkey_warning_ms: 0,
  primary_max_age_ms: DAY_MS,
  primary_warning_ms: 0,
};

/** Who is signed in. An ended sign-in locks the page that is open. */
export const me = (user: unknown, expires: number, ended: boolean): Json => ({
  user_id: user,
  account: "Signed in",
  role: "operator",
  auth_enabled: true,
  primary_auth_method: METHOD,
  primary_reauth_due_at_ms: expires,
  session_reauth_kind: ended ? "primary" : null,
});
/** `GET /api/auth/status`. Without a person the GUI shows its login page. */
export const status = (person: Json | undefined): Json => ({
  ...ways,
  ...(person === undefined ? {} : { me: person, session }),
  product_capabilities: ["cards_query_v1", "agent_placement_v1"],
});

import { record } from "../crates/service/contract.generated.ts";

/** A wide logout can never fall through to the single-browser path. */
export async function endEverywhere(call: Call, request: Request, enabled: boolean): Promise<Response | undefined> {
  const body: unknown = request.body === null ? {} : await request.json().catch(() => null);
  if (!record(body) || (body["provider_logout"] ?? false) !== false)
    return new Response("Invalid sign-out request.", { status: 400 });
  if (body["scope"] === undefined || body["scope"] === "current") return undefined;
  if (body["scope"] !== "all" || !enabled)
    return new Response("Cannot sign out all sessions.", { status: 403 });
  const reply = await call("/auth/sign-out-all", {
    method: "POST", credentials: "same-origin", redirect: "error", cache: "no-store",
    signal: AbortSignal.timeout(15000),
  }).catch(() => undefined);
  if (reply?.status === 204) return reply;
  if (reply?.status === 503) {
    const left = reply.headers.get("x-matrix-unresolved");
    const revoked = reply.headers.get("x-matrix-revoked");
    if (left !== null && revoked !== null && /^[1-9]\d{0,14}$/.test(left) && /^\d{1,15}$/.test(revoked)) {
      const sessions = revoked === "1" ? "session" : "sessions";
      return new Response(
        `Signed out ${revoked} ${sessions}. We could not check or remove ${left} session ${left === "1" ? "record" : "records"}. Ask an administrator to check them.`,
        { status: 503, headers: { "x-matrix-unresolved": left } },
      );
    }
  }
  if (reply?.status === 428)
    return new Response("Sign in again with Cardea before signing out all sessions.", { status: 428 });
  return new Response("Sign-out of all sessions could not be confirmed.", { status: 503 });
}

declare global {
  /** The page asks in its own dialog. Absent until it is drawn. */
  var matrixAsk:
    | ((question: {
        readonly title: string;
        readonly text: string;
        readonly confirm: string;
        readonly cancel: string;
        readonly signal: AbortSignal;
      }) => Promise<boolean>)
    | undefined;
}

export async function logout(
  network: Call, req: Request, allBrowsers: boolean,
  notices: import("./push.ts").Subscription, waiting: Pick<import("./waiting.ts").Waiting,"clear">,
  signedOut: () => void, ended: () => boolean,
): Promise<Response> {
  const all = await endEverywhere(network, req, allBrowsers);
  if (all !== undefined) {
    if (!all.ok && !all.headers.has("x-matrix-unresolved")) return all;
    // The service forgets every device with all sign-ins.
    notices.signedOut(true);
    waiting.clear().catch(() => undefined);
    signedOut();
    if (!all.ok) return all;
    const count = all.headers.get("x-matrix-revoked");
    return Response.json({ ok: true, scope: "all", provider_logout_url: null,
      revoked_sessions: count !== null && /^\d{1,15}$/.test(count) ? Number(count) : undefined });
  }
  // Its address can be taken back only with the sign-in that is still there.
  const told = await endHere(network, notices.leaving());
  if (!told && !ended())
    return new Response("Sign-out could not be confirmed. Check your connection and try again.", { status: 503 });
  notices.signedOut(told);
  waiting.clear().catch(() => undefined);
  signedOut();
  return Response.json({ ok: true });
}
