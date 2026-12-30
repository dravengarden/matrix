import type { Hold } from "../holds.ts";
import type { Entry, Journal } from "../dispatch.ts";
export class Memory implements Journal {
  rows: Entry[] = [];
  #holds = new Map<string,Hold>();
  hold(key:string,value?:Hold):Hold|undefined {
    if (value) this.#holds.set(key,value);
    return this.#holds.get(key);
  }
  async add(row: Entry): Promise<void> { this.rows.push(row); }
  async first(lane: string): Promise<Entry | undefined> { return this.rows.find(x=>x.lane===lane); }
  async pending(owner: string): Promise<Entry[]> { return this.rows.filter(x=>x.owner===owner); }
  async rekey(head: Entry): Promise<void> {
    this.rows = this.rows.map(x=>x.id===head.id ? {...x,id:crypto.randomUUID()} : x);
  }
  async update(row: Entry): Promise<void> { this.rows = this.rows.map(x=>x.id===row.id?row:x); }
  async remove(id: string): Promise<void> { this.rows = this.rows.filter(x=>x.id!==id); }
}

export function locks(): LockManager {
  const held = new Set<string>();
  const request = async <T>(name: string, options: LockOptions | LockGrantedCallback<T>, run?: LockGrantedCallback<T>) => {
    if (held.has(name) && run && typeof options !== "function" && options.ifAvailable) return run(null);
    while (held.has(name)) {
      if (typeof options !== "function") options.signal?.throwIfAborted();
      await Bun.sleep(1);
    }
    held.add(name);
    try { return await (typeof options === "function" ? options : run)?.({name,mode:"exclusive"}); }
    finally { held.delete(name); }
  };
  return {request, query: async()=>({})};
}
