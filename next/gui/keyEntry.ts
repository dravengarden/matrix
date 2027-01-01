// A person's API key for one account. The page hands it over once; from then on
// only the service and the Machines of the account hold it. It is never kept,
// shown, logged or submitted a second time.
import { record } from "../crates/service/contract.generated.ts";
import type { T_LoginView } from "../crates/service/account/contract.generated.ts";
import { accounts, challenge, operate, paidKey } from "./accounts.ts";
import type { Call } from "./service.ts";

const ROUTE = /^\/api\/provider-accounts\/bound-([\w-]+)\/credentials$/;
const fault = (status: number, code: string) =>
  Response.json({ error: { code } }, { status, headers: { "cache-control": "no-store" } });
const pause = (): Promise<void> => new Promise((done) => { setTimeout(done, 1000); });

export async function keyEntry(req: Request, raw: unknown, call: Call, wait: () => Promise<void> = pause): Promise<Response | undefined> {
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
  const send = async (command: unknown): Promise<T_LoginView | "refused" | undefined> => {
    const result = await operate(call, scope, command, { "x-matrix-account": scope });
    if (result.tag === "refused" || result.tag === "signed_out") return "refused";
    const login = result.tag === "view" ? result.view.login : undefined;
    return login?.request_id === operation ? login : undefined;
  };
  const begun = await send({ tag: "begin_login", operation });
  // Nothing received the key yet, so every other answer is a plain failure.
  if (begun === "refused" || challenge(account.provider, begun, Date.now()) === undefined)
    return fault(409, "key_not_saved");

  let answer = await send({ tag: "submit_login_code", request_id: operation, code: key });
  for (let reads = 0; reads < 3 && answer === undefined; reads++) {
    await wait();
    const read = await send({ tag: "login_status", request_id: operation });
    // An open request may still receive what was sent. Only an end is an answer.
    if (read !== "refused" && read?.state !== "sent" && read?.state !== "sending") answer = read;
  }
  if (answer === undefined) return fault(503, "key_unconfirmed");
  return answer !== "refused" && answer.state === "completed"
    ? new Response(null, { status: 204 })
    : fault(409, "key_not_saved");
}
