import { isTruthy } from "../truth.ts";
import type { Hold } from "../holds.ts";
import { journalUpdate, takeBackHead, type Entry, type Journal } from "../dispatch.ts";
export class Memory implements Journal {
  rows: Entry[] = [];
  readonly #holds = new Map<string,Hold>();
  hold(key:string,value?:Hold):Hold|undefined {
    if (value != null) this.#holds.set(key,value);
    return this.#holds.get(key);
  }
  async add(row: Entry): Promise<void> { this.rows.push(row); }
  async first(lane: string): Promise<Entry | undefined> { return this.rows.find(x=>x.lane===lane); }
  async pending(owner: string): Promise<Entry[]> { return this.rows.filter(x=>x.owner===owner); }
  async takeBack(row: Entry): Promise<boolean> {
    const index = this.rows.findIndex(x=>x.lane===row.lane);
    const head = this.rows[index];
    const stopped = isTruthy(head) ? takeBackHead(head,row) : undefined;
    if (stopped == null) return false;
    this.rows[index] = stopped;
    return true;
  }
  async rekey(head: Entry): Promise<void> {
    this.rows = this.rows.map(x=>x.id===head.id ? {...x,id:crypto.randomUUID()} : x);
  }
  async update(row: Entry, accepted = false): Promise<void> {
    this.rows = this.rows.map(x => x.id === row.id ? journalUpdate(x,row,accepted) : x);
  }
  async remove(id: string): Promise<void> { this.rows = this.rows.filter(x=>x.id!==id); }
}

export function locks(): LockManager {
  const held = new Map<string, Promise<void>>();
  const request = async <T>(name: string, options: LockOptions | LockGrantedCallback<T>, run?: LockGrantedCallback<T>) => {
    const { ifAvailable, signal }: LockOptions = typeof options === "function" ? {} : options;
    if (held.has(name) && run != null && ifAvailable === true) return run(null);
    const aborted = Promise.withResolvers<void>();
    signal?.addEventListener("abort", () => { aborted.resolve(); }, {once:true});
    for (let holder = held.get(name); holder !== undefined; holder = held.get(name)) {
      signal?.throwIfAborted();
      await Promise.race([holder, aborted.promise]);
    }
    const free = Promise.withResolvers<void>();
    held.set(name, free.promise);
    try { return await Promise.resolve((typeof options === "function" ? options : run)?.({name,mode:"exclusive"})); }
    finally { held.delete(name); free.resolve(); }
  };
  return {request, query: async()=>({})};
}
