// The sign-in of the new Matrix in the words of the present GUI. Its own
// login page, its lock after the end of a sign-in and its sign-out show it.
import type { Call } from "./service.ts";
import type { Json } from "./wire.ts";

export async function endHere(call: Call): Promise<boolean> {
  try {
    const reply = await call("/auth/sign-out", {
      method: "POST",
      credentials: "same-origin",
      redirect: "error",
      cache: "no-store",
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
