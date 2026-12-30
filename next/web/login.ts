import { accountView } from "./account.ts";
import {
  decodeId,
  decodeCount,
  record,
  Refusal,
} from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

// Account commands deliberately bypass the session outbox and its local storage.
export type LoginCommand =
  | { tag: "login_status"; request_id?: string }
  | { tag: "begin_login"; operation: string }
  | { tag: "cancel_login"; request_id: string }
  | { tag: "submit_login_code"; request_id: string; code: string };

export interface Challenge {
  url: string;
  code: string;
  input: boolean;
  expires: number;
}
interface LoginView {
  state: "idle" | "sending" | "sent" | "completed" | "failed" | "cancelled";
  id: string;
  reason: string;
  challenge?: Challenge;
}

function challenge(
  raw: Readonly<Record<string, unknown>>,
  now: number,
): Challenge | undefined {
  const url = raw["verification_url"],
    code = raw["user_code"],
    input = raw["input_required"],
    expires = decodeCount(raw["expires_at_ms"]);
  const browser =
    typeof url === "string" &&
    url.length <= 8192 &&
    /^https:\/\/accounts\.google\.com\/o\/oauth2\/(?:v2\/)?auth\?[!-~]+$/.test(url) &&
    !/[#\\]/.test(url);
  const device =
    url === "https://auth.openai.com/codex/device" ||
    url === "https://auth.openai.com/device";
  if (
    typeof url !== "string" ||
    (browser
      ? input !== true || (code !== undefined && code !== null)
      : !device || input === true) ||
    expires instanceof Refusal ||
    expires <= now ||
    (input !== undefined && typeof input !== "boolean") ||
    (code !== undefined && code !== null && typeof code !== "string")
  )
    return undefined;
  return { url, code: code ?? "", input: input ?? false, expires };
}

export function readLogin(raw: unknown, now: number): LoginView {
  if (raw === undefined) return { state: "idle", id: "", reason: "" };
  if (!record(raw)) throw new Error("Invalid login status");
  const state = raw["state"];

  const id = decodeId(raw["request_id"]),
    generation = decodeCount(raw["generation"]);
  if (
    id instanceof Refusal ||
    !/^[A-Za-z0-9][A-Za-z0-9_-]*$/.test(id) ||
    generation instanceof Refusal ||
    generation === 0 ||
    (state !== "sending" &&
      state !== "sent" &&
      state !== "completed" &&
      state !== "failed" &&
      state !== "cancelled")
  )
    throw new Error("Invalid login status");
  const reason = typeof raw["detail"] === "string" ? raw["detail"] : "";
  const current = state === "sent" ? challenge(raw, now) : undefined;
  return current === undefined
    ? { state, id, reason }
    : { state, id, reason, challenge: current };
}

export async function login(
  command: LoginCommand,
  owner: string,
  send: (path: string, init: RequestInit) => Promise<Response> = fetch,
): Promise<LoginView> {
  try {
    const response = await send("/v1/account", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(command),
      mode: "same-origin",
      credentials: "same-origin",
      redirect: "error",
      cache: "no-store",
      signal: AbortSignal.timeout(8000),
    });
    if (response.status === 200) {
      const raw = strictJson(await response.text(), 1024 * 1024, 8);
      if (record(raw) && accountView(raw).owner === owner) {
        const result = readLogin(raw["login"], Date.now());
        const expected =
          command.tag === "begin_login"
            ? command.operation
            : command.request_id;
        if (expected === undefined || result.id === expected) return result;
      }
    }
  } catch {
    // Never propagate raw transport errors, challenge text or response bodies.
  }
  throw new Error("Sign-in unconfirmed");
}
