// The copies of this device name the ledger they came from, the transcript in
// its last event and the list in each row. The page never opens a copy of
// another ledger than its own, also not one an old tab wrote later.
import * as replica from "./src/replica";

export * from "./src/replica";

interface Ledger {
  readonly mark: string | undefined;
  owns(session: string, mark: unknown): boolean;
  savedPosition?: (session: string) => Promise<number | undefined>;
}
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
  const ledger = own();
  // Background hydration can start before the device copy is even opened.
  // If it wins that race it must include the saved rows too, since the page
  // then skips restoring them. Only a position crosses into the adapter.
  const positions = new Map<string, Promise<number | undefined>>();
  if (ledger) ledger.savedPosition = async id => {
    const joining = positions.get(id);
    if (joining) return joining;
    const tail = await made.session(id).loadTail();
    const last = tail?.events.at(-1);
    return last && mine(id, last) ? tail?.events[0]?.seq : undefined;
  };
  return {
    ...made,
    loadSessions: async () => {
      const saved = await made.loadSessions();
      return saved && { ...saved, sessions: saved.sessions.filter(row => mine(row.id, row)) };
    },
    recordSessions: (rows) => made.recordSessions(rows.map(stamp)),
    session: (id) => {
      const one = made.session(id);
      return {
        ...one,
        scheduleTail: (produce, options) => one.scheduleTail(() => {
          const tail = produce(), last = tail?.events.at(-1);
          if (tail) positions.delete(id);
          return tail && last ? { ...tail, events: [...tail.events.slice(0, -1), stamp(last)] } : tail;
        }, options),
        loadTail: () => {
          const loading = one.loadTail().then(tail => {
            const last = tail?.events.at(-1);
            return last && !mine(id, last) ? null : tail;
          });
          // The HTTP bootstrap starts alongside this read, before the
          // original page can include the saved position in since_seq.
          positions.set(id, loading.then(tail => tail?.events.at(-1)?.seq, () => undefined));
          return loading;
        },
      };
    },
  };
};
