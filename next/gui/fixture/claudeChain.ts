import { readObject, textBody, objects } from "./inspect.ts";
import { isTruthy } from "../truth.ts";
// The sender of the real page as a process of its own, for the offline guest of
// tests/claude/whole. It is killed like a browser: only its journal file stays.
//   claudeChain.js ORIGIN HOST JOURNAL [BODY | again BODY]
// BODY is a press of the person. Without it a new page finds the old journal.
// `again` is a broken page for the control: it sends the text under a new number.
import { strict as assert } from "node:assert";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { Delivery, ledger, valid } from "../dispatch.ts";
import { Memory, locks } from "./journal.ts";

const [, , origin, host, file, first, broken] = process.argv;
const again = first === "again", body = again ? undefined : first;
assert((origin != null && origin !== "") && (host != null && host !== "") && (file != null && file !== "") && /^http:\/\/127\.0\.0\.1:\d+$/u.test(origin));
const store: string = file;

class Kept extends Memory {
  constructor() {
    super();
    if (existsSync(store)) {
      const rows=objects(JSON.parse(readFileSync(store,"utf8")));
      this.rows=rows.map(row=>{if(!valid(row))throw Error("Invalid journal entry");return row;});
    }
  }
  #save(): void {
    writeFileSync(store + ".new", JSON.stringify(this.rows));
    renameSync(store + ".new", store);
  }
  override async add(...a: Parameters<Memory["add"]>): Promise<void> { await super.add(...a); this.#save(); }
  override async takeBack(...a: Parameters<Memory["takeBack"]>): Promise<boolean> {
    const done = await super.takeBack(...a);
    this.#save();
    return done;
  }
  override async rekey(...a: Parameters<Memory["rekey"]>): Promise<void> { await super.rekey(...a); this.#save(); }
  override async update(...a: Parameters<Memory["update"]>): Promise<void> { await super.update(...a); this.#save(); }
  override async remove(...a: Parameters<Memory["remove"]>): Promise<void> { await super.remove(...a); this.#save(); }
}

const forward = (path: string, init: RequestInit) => {
  const headers = new Headers(init.headers);
  headers.set("cookie", "__Host-session=synthetic");
  headers.set("host", host);
  headers.set("origin", "https://" + host);
  return fetch(origin + path, { ...init, headers, redirect: "error" });
};
const press = (text: string): RequestInit => ({
  method: "POST", headers: { "content-type": "application/json" }, body: text,
});
let mark: string | undefined;
while ((mark == null || mark === "")) {
  const reply = await forward("/v1/commands", press(JSON.stringify({ tag: "list" }))).catch(() => undefined);
  mark = isTruthy(reply) ? ledger(reply) : undefined;
  if ((mark == null || mark === "")) await Bun.sleep(100);
}
const journal = new Kept();
const delivery = new Delivery("person", mark, journal, forward, () => true, text => console.log("told", text), locks());
if ((body != null && body !== "")) {
  const reply = await delivery.call("/v1/commands", press(body));
  console.log("answer", reply.status, await reply.text());
} else {
  await delivery.resume();
  while (journal.rows.length > 0) await Bun.sleep(50);
  if (again && (broken != null && broken !== "")) {
    const copyData=readObject(broken);
    const session=textBody(copyData["session"]),text=textBody(copyData["first"]);
    const operation = crypto.randomUUID();
    const copy = press(JSON.stringify({ tag: "prompt", session, operation, text }));
    while (!(await forward("/v1/commands", copy)).ok) await Bun.sleep(100);
  }
  console.log("nothing waits");
}
