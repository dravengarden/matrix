import { handOffSettledAttachments as handOff } from "./src/composer/draftHandOff";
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

// The card owns the exact ID. Update the editor and its authoritative text
// together, without asking a restore notification to infer a removal.
export function removeCardToken(
  id: string,
  text: string,
  editor: { applyRemoteText(next: string): boolean; deleteImage(id: string): void } | null,
  setText: (next: string) => void,
): void {
  if (!newServiceOnly()) return;
  let next = text;
  for (const token of imageTokensInText(text).reverse()) {
    if (token.id === id) next = next.slice(0, token.from) + next.slice(token.to);
  }
  if (next === text) return;
  if (editor && !editor.applyRemoteText(next)) editor.deleteImage(id);
  setText(next);
}

export function handOffSettledAttachments(
  session: string, before: readonly Attachment[], after: readonly Attachment[],
): void {
  if (!newServiceOnly()) return handOff(session, before, after);
  // Only staged pictures with a token still in the successor can finish.
  const tokens = new Set(imageTokensInText(getDraft(session).text).map(token => token.id));
  const pending = new Set(before.filter(file => file.pending).map(file => file.id));
  handOff(session, before, after.filter(file => !pending.has(file.id) || tokens.has(file.id)));
}
