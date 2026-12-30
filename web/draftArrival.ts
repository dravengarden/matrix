import { imageTokensInText } from "./src/attachments";
import { newServiceOnly } from "./src/auth/probeLater";
import { mergeRestoredDraft as merge } from "./src/draftRestore";

export * from "./src/draftRestore";

// An old record can finish reading after the user removed its inline token,
// including after a reload of the edited mirror. Keep genuinely tokenless files.
export const mergeRestoredDraft: typeof merge = (live, record, hydrated, encoding) => {
  if (newServiceOnly() && live?.attachmentsInDatabase && record) {
    const prior = new Set(imageTokensInText(record.text).map(token => token.id));
    for (const token of imageTokensInText(hydrated ?? "")) prior.add(token.id);
    for (const token of imageTokensInText(live.text)) prior.delete(token.id);
    if (prior.size) {
      record = { ...record, attachments: record.attachments.filter(file => !prior.has(file.id)) };
    }
  }
  return merge(live, record, hydrated, encoding);
};
