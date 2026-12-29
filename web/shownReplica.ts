// Keeps the mark of the service state in the transcript copy of this device.
import * as replica from "./src/replica";
import { marked, transcriptKept } from "./shownLedger";

export * from "./src/replica";

export const createReplica: typeof replica.createReplica = (...args) => {
  const made = replica.createReplica(...args);
  return {
    ...made,
    session: (id) => {
      const own = made.session(id);
      return {
        ...own,
        scheduleTail: (produce, options) => own.scheduleTail(() => marked(id, produce()), options),
        loadTail: async () => {
          const tail = await own.loadTail();
          transcriptKept(id, tail);
          return tail;
        },
      };
    },
  };
};
