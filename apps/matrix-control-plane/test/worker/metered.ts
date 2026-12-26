// The real program, with an object that counts its rows. Only for tests: the additional
// fetch() can be called only through the binding, never from outside.

import { Fleet as RealFleet } from "../../src/fleet";
import type { SettingsSource } from "../../src/settings";
import type { Meter } from "./meter";

export { default } from "../../src/index";

export class Fleet extends RealFleet {
  readonly #meter: () => Meter;

  constructor(state: DurableObjectState, env: SettingsSource) {
    const instance = crypto.randomUUID();
    const { sql } = state.storage;
    const cursors: SqlStorageCursor<Record<string, SqlStorageValue>>[] = [];
    const exec = sql.exec.bind(sql);
    let timers = 0;
    const setAlarm = state.storage.setAlarm.bind(state.storage);
    Object.defineProperty(state.storage, "sql", { value: sql });
    Object.defineProperty(sql, "exec", {
      value: (query: string, ...values: unknown[]) => {
        const cursor = exec(query, ...values);
        cursors.push(cursor);
        return cursor;
      },
    });
    Object.defineProperty(state.storage, "setAlarm", {
      value: (at: number) => {
        timers++;
        return setAlarm(at);
      },
    });
    super(state, env);
    const sum = (count: (cursor: (typeof cursors)[number]) => number) =>
      cursors.reduce((total, cursor) => total + count(cursor), 0);
    this.#meter = () => {
      const counted = cursors.length;
      const { owed } = this.view();
      // The question itself does not count.
      cursors.length = counted;
      return {
        instance,
        read: sum(({ rowsRead }) => rowsRead),
        written: sum(({ rowsWritten }) => rowsWritten) + timers,
        owed,
      };
    };
  }

  override async fetch(request: Request): Promise<Response> {
    if (new URL(request.url).pathname === "/drained") {
      return Response.json({ drained: await this.look() });
    }
    return Response.json(this.#meter());
  }
}
