import { getDraft, subscribeDraftRestore as subscribe } from "./src/draftStore";

export { getDraft, setDraft, subscribeDraftAppend } from "./src/draftStore";

// IndexedDB can finish between render and the composer's first effect.
// Catch up before the next effect persists the render seed. The composer
// already merges by attachment ID and keeps the editor's current text.
export const subscribeDraftRestore: typeof subscribe = (session, listener) => {
  const stop = subscribe(session, listener);
  const draft = getDraft(session);
  if (draft.attachments.length) listener(draft);
  return stop;
};
