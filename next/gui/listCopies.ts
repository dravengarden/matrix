// What the service last said of each page of the list, on this device. A page
// that starts can then ask whether it still holds, and mostly gets the answer
// that it does, without the list itself. Nothing of it is shown before the
// service said so: it names the version, which also covers the person.
import { array, decodeResponse, record, Refusal } from "../crates/service/contract.generated.ts";
import { expandChoices, type Listings } from "./service.ts";

const KEY = "list-copies";
/** The device gives all copies of this page about five million signs. */
const LIMIT = 1_000_000;
const VERSION = /^[a-f0-9]{64}$/;

interface Store {
  load(key: string): string | null;
  save(key: string, text: string): void;
}

/** `store` throws while nobody is known. Then there is no copy either. */
export function loadLists(store: () => Store, lists: Listings): void {
  try {
    const text = store().load(KEY);
    const rows: unknown = JSON.parse(text ?? "[]");
    if (!array(rows) || rows.length > 128) return;
    for (const row of rows) {
      if (!record(row)) return;
      const { ask, version, page } = row;
      const body = decodeResponse(expandChoices(page, text?.length ?? 0));
      // A row that this page cannot read must not stand in the way of the list.
      if (typeof ask === "string" && typeof version === "string" && VERSION.test(version) && !lists.has(ask) &&
          !(body instanceof Refusal) && body.tag === "listing") lists.set(ask, { version, page: body });
    }
  } catch { /* asked in full */ }
}

export function saveLists(store: () => Store, lists: Listings): void {
  try {
    const text = JSON.stringify([...lists].map(([ask, { version, page }]) => {
      // Most sessions have the same menus. Each is written once in a page.
      const menus = new Map<string, number>();
      const sessions = page.sessions.map((row, at) => {
        if (row.options === undefined) return row;
        const menu = JSON.stringify(row.options);
        const first = menus.get(menu);
        if (first === undefined) { menus.set(menu, at); return row; }
        const { options: _, ...rest } = row;
        return { ...rest, options_ref: first };
      });
      return { ask, version, page: { ...page, sessions } };
    }));
    store().save(KEY, text.length > LIMIT ? "[]" : text);
  } catch { /* A full device keeps the copy before, or none. */ }
}
