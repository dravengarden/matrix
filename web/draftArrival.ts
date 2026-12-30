import { imageTokensInText } from "./src/attachments";
import { newServiceOnly } from "./src/auth/probeLater";
import { mergeRestoredDraft as merge } from "./src/draftRestore";

export * from "./src/draftRestore";

// An old record can finish reading after the user removed its inline token,
// including after a reload of the edited mirror. Keep genuinely tokenless files.
export const mergeRestoredDraft: typeof merge = (live, record, hydrated, encoding) => {
  if (!newServiceOnly() || !live?.attachmentsInDatabase) return merge(live, record, hydrated, encoding);

  // The read can resolve only the IDs promised when it began. A token
  // pasted since hydration may still be encoding in a replaced editor.
  const promised = new Set(imageTokensInText(hydrated ?? record?.text ?? "").map(token => token.id));
  const pending = new Set(encoding);
  const removed = new Set(promised);
  for (const token of imageTokensInText(record?.text ?? "")) removed.add(token.id);
  for (const token of imageTokensInText(live.text)) {
    if (!promised.has(token.id)) pending.add(token.id);
    removed.delete(token.id);
  }
  if (record && removed.size) {
    record = { ...record, attachments: record.attachments.filter(file => !removed.has(file.id)) };
  }
  return merge(live, record, hydrated, pending);
};
