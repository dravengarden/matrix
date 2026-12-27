import {
  record,
  decodeId,
  decodeBody,
  Refusal,
  array,
} from "../crates/service/contract.generated.ts";
import { strictJson } from "../contract/strict-json.ts";

interface Hold {
  readonly id: string;
  readonly reason: string;
  readonly releasable: boolean;
}
interface Status {
  owner: string;
  login_confirmed: boolean;
  brake_unseen: boolean;
  holds: readonly Hold[];
}
export class Unavailable extends Error {}

function validHold(h: unknown): h is Hold {
  return (
    record(h) &&
    typeof h["id"] === "string" &&
    /^[0-9]+$/.test(h["id"]) &&
    typeof h["reason"] === "string" &&
    !(decodeBody(h["reason"]) instanceof Refusal) &&
    h["reason"].trim() !== "" &&
    typeof h["releasable"] === "boolean"
  );
}

export async function account(
  hold?: Hold,
  send: (path: string, init: RequestInit) => Promise<Response> = fetch,
): Promise<Status> {
  if (hold !== undefined && !hold.releasable)
    throw new Error("Hold cannot be released");
  const response = await send("/v1/account", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(
      hold === undefined
        ? { tag: "status" }
        : { tag: "release", id: hold.id, reason: hold.reason },
    ),
    mode: "same-origin",
    credentials: "same-origin",
    cache: "no-store",
    redirect: "error",
    signal: AbortSignal.timeout(8000),
  });
  if ([401, 403, 404].includes(response.status)) throw new Unavailable();
  if (response.status !== 200) throw new Error("Account unavailable");
  const value = strictJson(await response.text(), 1024 * 1024, 8);
  return accountView(value);
}
export function accountView(value: unknown): Status {
  if (record(value)) {
    const owner = value["owner"],
      login_confirmed = value["login_confirmed"],
      brake_unseen = value["brake_unseen"],
      holds: unknown = value["holds"];
    if (
      typeof owner === "string" &&
      !(decodeId(owner) instanceof Refusal) &&
      typeof login_confirmed === "boolean" &&
      typeof brake_unseen === "boolean" &&
      array(holds) &&
      holds.length <= 1024 &&
      holds.every(validHold)
    )
      return { owner, login_confirmed, brake_unseen, holds };
  }
  throw new Error("Invalid account status");
}

// A failed release leads to a read only. Supersede any earlier poll so
// that it cannot restore a stale button after a person's click.
export function accountPanel(
  panel: HTMLElement,
  signedIn: (owner: string, confirmed: boolean) => void,
): () => Promise<void> {
  let reading = false,
    releasing = false,
    last = "",
    revision = 0;
  function display(message: string, holds: readonly Hold[]) {
    const key = JSON.stringify([message, holds, releasing]);
    if (key === last) return;
    last = key;
    panel.hidden = message === "" && holds.length === 0;
    panel.textContent = message;
    for (const hold of holds) {
      const row = document.createElement("div");
      row.textContent = "Account on hold · " + hold.reason;
      if (hold.releasable) {
        const button = document.createElement("button");
        button.type = "button";
        button.textContent = "Release hold";
        button.disabled = releasing;
        button.onclick = () => {
          if (!releasing && panel.contains(button))
            update(hold).catch(() =>
              display("Account status unavailable.", []),
            );
        };
        row.append(button);
      }
      panel.append(row);
    }
  }
  async function update(hold?: Hold) {
    const token = ++revision;
    if (hold !== undefined) {
      last = "";
      releasing = true;
      for (const b of panel.querySelectorAll("button")) b.disabled = true;
    } else reading = true;
    try {
      const status = await account(hold);
      if (token === revision) {
        releasing = false;
        signedIn(status.owner, status.login_confirmed);
        display("", status.holds);
      }
    } catch (e) {
      if (token !== revision) return;
      if (e instanceof Unavailable) signedIn("", false);
      releasing = false;
      if (hold !== undefined) {
        display("Release unconfirmed. Checking account…", []);
        await update();
      } else
        display(
          e instanceof Unavailable ? "" : "Account status unavailable.",
          [],
        );
    } finally {
      if (hold === undefined) reading = false;
    }
  }
  return async () => {
    if (!reading && !releasing) await update();
  };
}
