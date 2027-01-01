import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { TrashItemDetails } from "../src/TrashItemDetails";
import type { SessionMeta } from "../src/protocol";
import type { TrashRow } from "../src/trashModel";

function warning(id: string, reason?: string) {
  const session = { id, cwd: "/project", trash_kept: true, trash_kept_reason: reason } as SessionMeta;
  const row = { kind: "trash-session", session, trashedAt: null } as TrashRow;
  const noop = () => {};
  return renderToStaticMarkup(
    <TrashItemDetails row={row} now={0} deadline={1} parentTrashed={false} alone={null}
      busy={false} liveSourceSession={false} onOpenSession={noop} onRestoreAsDraft={noop}
      onConfirmDelete={noop} />,
  );
}

test("kept rows show plain text and never promise automatic deletion", () => {
  const supplied = warning("n-one", "Waiting for <reply>");
  expect(supplied).toContain("Waiting for &lt;reply&gt;");
  expect(supplied).not.toContain("Deleted permanently in");
  expect(supplied).not.toContain("backup was restored");
  expect(warning("n-two", " ")).toContain("Automatic deletion is paused.");
  expect(warning("sess-old")).toContain("after a backup was restored");
});
