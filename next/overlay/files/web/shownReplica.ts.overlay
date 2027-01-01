// The copies of this device name the ledger they came from, the transcript in
// its last event and the list in each row. The page never opens a copy of
// another ledger than its own, also not one an old tab wrote later.
import * as replica from "./src/replica";

export * from "./src/replica";

interface Ledger { hasTail?: (session: string) => boolean; readonly mark: string | undefined; owns(session: string, mark: unknown): boolean }
type Marked = { readonly matrix_ledger?: string };
const own = (): Ledger | undefined => Reflect.get(globalThis, "matrixLedger") as Ledger | undefined;

function stamp<T extends object>(row: T): T {
  const { matrix_ledger: _old, ...rest } = row as T & Marked;
  const mark = own()?.mark;
  return { ...rest, ...(mark ? { matrix_ledger: mark } : {}) } as unknown as T;
}
const mine = (session: string, row: object) => own()?.owns(session, (row as Marked).matrix_ledger) !== false;

export const createReplica: typeof replica.createReplica = (...args) => {
  const made = replica.createReplica(...args);
  return {
    ...made,
    // Only a sizing hint. Never wait for IndexedDB to start the network read.
    listTailSessions: async () => {
      const ids = await made.listTailSessions();
      const ledger = own();
      const cached = new Set(ids);
      if (ledger) ledger.hasTail = id => cached.has(id);
      return ids;
    },
    loadSessions: async () => {
      const saved = await made.loadSessions();
      return saved && { ...saved, sessions: saved.sessions.filter(row => mine(row.id, row)) };
    },
    recordSessions: (rows, known) => made.recordSessions(rows.map(stamp), known),
    session: (id) => {
      const one = made.session(id);
      return {
        ...one,
        scheduleTail: (produce, options) => one.scheduleTail(() => {
          const tail = produce(), last = tail?.events.at(-1);
          return tail && last ? { ...tail, events: [...tail.events.slice(0, -1), stamp(last)] } : tail;
        }, options),
        loadTail: async () => {
          const tail = await one.loadTail(), last = tail?.events.at(-1);
          return last && !mine(id, last) ? null : tail;
        },
      };
    },
  };
};
