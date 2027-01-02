// What agents ask to install, and the answer of the person. A refused or
// unconfirmed answer is never repeated from here: the card stays or closes, and
// the next reading shows which.
import {
  decodeInstallAnswer, decodeInstallQuestions, Refusal,
} from "../crates/service/account/contract.generated.ts";
import type { Call } from "./service.ts";

const ROOT = "/v1/extension-requests";

export async function extensionRequests(request: Request, path: string, call: Call): Promise<Response | undefined> {
  if (path !== "/api/extension-requests") return undefined;
  const init = { signal: request.signal, cache: "no-store", redirect: "error" } as const;
  if (request.method === "GET") {
    const reply = await call(ROOT, init);
    if (!reply.ok) return reply;
    const read = decodeInstallQuestions(await reply.json());
    return read instanceof Refusal ? new Response("The requests cannot be read.", { status: 502 }) : Response.json(read);
  }
  const answer = request.method === "POST" ? decodeInstallAnswer(await request.json()) : undefined;
  if (answer === undefined || answer instanceof Refusal) return new Response("Invalid answer.", { status: 400 });
  // An old sign-in answers 428. The card itself leads to a new one.
  return call(ROOT, {
    ...init, method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(answer),
  });
}
