import { imageTokensInText, type Attachment } from "./src/attachments";
import { newServiceOnly } from "./src/auth/probeLater";
import { getDraft, subscribeDraftRestore as subscribe, type Draft } from "./src/draftStore";

export { getDraft, setDraft, subscribeDraftAppend } from "./src/draftStore";

// A mount can miss a restore between its render seed and its first effect.
// Only adopt arrivals. Neither a snapshot nor an encoding announcement is
// proof that an image still named in the draft has lost its database bytes.
export function subscribeDraftRestore(
  session: string,
  listener: (draft: Draft, allowCleanup?: boolean) => void,
  seed: readonly Attachment[],
  held: readonly Attachment[],
): () => void {
  if (!newServiceOnly()) return subscribe(session, listener);
  const stop = subscribe(session, draft => {
    const known = new Set(draft.attachments.map(file => file.id));
    const pending = imageTokensInText(draft.text).some(token => !known.has(token.id));
    listener(draft, !pending);
  });
  const draft = getDraft(session);
  const seen = new Set([...seed, ...held].map(file => file.id));
  const arrivals = draft.attachments.filter(file => !seen.has(file.id));
  if (arrivals.length) listener({ text: draft.text, attachments: arrivals }, false);
  return stop;
}
