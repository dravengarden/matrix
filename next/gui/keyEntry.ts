// A person's API key for one account. The page hands it over once; from then on
// only the service and the Machines of the account hold it. It is never kept,
// shown, logged or submitted a second time.
import { record } from "../crates/service/contract.generated.ts";
import type { T_LoginView } from "../crates/service/account/contract.generated.ts";
import { accounts, challenge, operate, paidKey } from "./accounts.ts";
import type { Observed } from "./holds.ts";
import type { Call } from "./service.ts";

const ROUTE = /^\/api\/provider-accounts\/bound-([\w-]+)\/credentials$/;
const fault = (status: number, code: string) =>
  Response.json({ error: { code } }, { status, headers: { "cache-control": "no-store" } });
const pause = (): Promise<void> => new Promise((done) => { setTimeout(done, 1000); });

export async function keyEntry(req: Request, raw: unknown, call: Call, wait: () => Promise<void> = pause, page: EventTarget = globalThis): Promise<Response | undefined> {
  const scope = ROUTE.exec(new URL(req.url).pathname)?.[1];
  if (scope === undefined || req.method !== "POST") return undefined;
  const account = accounts(raw).find((a) => a.scope === scope);
  const body: unknown = await req.json().catch(() => undefined);
  if (account === undefined || !paidKey(account.provider) || !record(raw) || raw["settings_providers"] !== true ||
    raw["settings_login"] !== true || !record(body) || body["method"] !== "api-key")
    return fault(409, "authentication_method_unavailable");
  const key = typeof body["secret"] === "string" ? body["secret"].trim() : "";
  if (!/^[!-~]{1,4096}$/.test(key)) return fault(400, "invalid_secret");

  const operation = crypto.randomUUID();
  const send = async (command: unknown, through = call): Promise<T_LoginView | "refused" | undefined> => {
    const result = await operate(through, scope, command, { "x-matrix-account": scope });
    if (result.tag === "refused" || result.tag === "signed_out") return "refused";
    const login = result.tag === "view" ? result.view.login : undefined;
    return login?.request_id === operation ? login : undefined;
  };
  // Until the key leaves, only this page can end the request. It does so also
  // when it closes, and there nothing but a request that outlives it arrives.
  const cancel = (through: Call): void => {
    operate(through, scope, { tag: "cancel_login", request_id: operation }, { "x-matrix-account": scope })
      .catch(() => undefined); // The service ends what nobody cancels.
  };
  const once = (more: RequestInit): Call => (path, init) => {
    const direct: Observed = { ...init, ...more, direct: true };
    return call(path, direct);
  };
  const closing = (): void => { cancel(once({ keepalive: true })); };
  page.addEventListener("pagehide", closing);
  // A begin that waits in the browser would open a request that nobody ends.
  const begun = await send({ tag: "begin_login", operation }, once({}))
    .finally(() => { page.removeEventListener("pagehide", closing); });
  // Nothing received the key yet, so every other answer is a plain failure.
  if (begun === "refused") return fault(409, "key_not_saved");
  if (challenge(account.provider, begun, Date.now()) === undefined) {
    // WebKit cuts the begin of a page that goes before it says so.
    closing();
    return fault(409, "key_not_saved");
  }

  let answer = await send({ tag: "submit_login_code", request_id: operation, code: key });
  for (let reads = 0; reads < 3 && answer === undefined; reads++) {
    await wait();
    const read = await send({ tag: "login_status", request_id: operation });
    // An open request may still receive what was sent. Only an end is an answer.
    if (read !== "refused" && read?.state !== "sent" && read?.state !== "sending") answer = read;
  }
  if (answer === undefined) return fault(503, "key_unconfirmed");
  if (answer !== "refused" && answer.state === "completed") return new Response(null, { status: 204 });
  cancel(call);
  return fault(409, "key_not_saved");
}
