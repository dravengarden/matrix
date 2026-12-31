// The one durable write behind every text a person sends. The press goes
// into the arguments of that row, so it shares their transaction and is read
// back with them after a reload or in another tab.
import * as core from "./src/store/queueCore";
import { pressOf } from "./press";

export * from "./src/store/queueCore";

const texts = new Set(["submitPrompt", "addQueue", "frontQueue", "forceQueue", "activateDraft"]);

export const mutateQueueDurably: typeof core.mutateQueueDurably = (session, name, args, id, before, captureId) => {
  const draft = name === "activateDraft" ? (args as { id?: string }).id ?? "" : undefined;
  // A direct send gets a number of its own. captureId is that of the press.
  const press = texts.has(name) ? pressOf(session, captureId ?? id, draft) : undefined;
  return core.mutateQueueDurably(session, name, press ? { ...args, press } : args, id, before, captureId);
};
