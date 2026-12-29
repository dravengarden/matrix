// What the original page needs for the new service, beside the migrated tests.
import { beforeEach, expect, test } from "bun:test";
import type { Envelope, SessionMeta } from "../../web/src/protocol";
import { sessionMachinePresentation } from "../../web/src/sessionExecution";
import { applyEnvelope, mergeEvents, mergeSnapshot } from "../../web/src/storeTimeline";
import { beginStreamEpoch } from "../../web/src/streamFold";

beforeEach(() => beginStreamEpoch());

const text = (env: Envelope): string =>
  env.kind === "update" ? (env.update.content?.text ?? "") : "";

test("joined adapter replays overlapping raw windows after two cuts exactly once", () => {
  const id = "n-stream";
  const rows = Array.from({ length: 700 }, (_, i): Envelope => ({
    session_id: id,
    seq: i + 1,
    kind: "update",
    update: {
      sessionUpdate: "agent_message_chunk",
      content: { type: "text", text: i % 7 ? String(i) + " " : "again " },
      messageId: "m",
    },
  }));
  let timeline = new Map<string, Envelope[]>();
  for (const [start, end] of [[0, 211], [230, 510], [529, 700]] as const) {
    for (const row of rows.slice(start, end)) timeline = applyEnvelope(timeline, row);
    if (end === 700) break;
    beginStreamEpoch();
    timeline = mergeSnapshot(timeline, id, rows.slice(end - 109, end + 19));
    timeline = mergeEvents(timeline, id, rows.slice(end - 200, end - 109));
  }
  expect(timeline.get(id)?.map(text).join("")).toBe(rows.map(text).join(""));
});

test("a row draws the Machine name and decides by its ID", () => {
  const session: SessionMeta = {
    id: "n-a", provider: "codex", cwd: "/", title: "A", status: "running", machine_id: "host-one",
  };
  expect(sessionMachinePresentation(session).label).toBe("host-one");
  expect(sessionMachinePresentation({ ...session, machine_name: "studio" })).toMatchObject({
    visible: true, remote: false, label: "studio", description: "Machine: Studio",
  });
  // A name which equals another ID does not make the session remote or local.
  expect(sessionMachinePresentation({ ...session, machine_name: "local" })).toMatchObject({
    visible: true, remote: false,
  });
});
