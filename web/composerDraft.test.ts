import { expect, test } from "bun:test";
import { getDraft, setDraft, subscribeDraftRestore } from "./composerDraft";
import { announceDraft } from "./src/draftStore";

test("attachment bytes arriving between the render seed and subscription survive the mount write", () => {
  const session = "n-mount";
  const text = "file draft\n![sample.txt](matrix-att:file)";
  const file = {
    id: "file", name: "sample.txt", mimeType: "text/plain", isImage: false,
    block: { type: "text" as const, text: "sample text" },
  };
  setDraft(session, { text, attachments: [] });
  let held = getDraft(session).attachments;
  // IndexedDB completes after render and before React runs passive effects.
  setDraft(session, { text, attachments: [file] });
  announceDraft(session);
  const stop = subscribeDraftRestore(session, draft => { held = draft.attachments; });
  try {
    setDraft(session, { text, attachments: held });
    expect(getDraft(session).attachments).toEqual([file]);
    setDraft(session, { text, attachments: [] });
    announceDraft(session);
    expect(held).toEqual([]);
  } finally {
    stop();
    setDraft(session, { text: "", attachments: [] });
  }
});
