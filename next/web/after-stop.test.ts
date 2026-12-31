import { expect, test } from "bun:test";
import {
  decodeRecordPage,
  Refusal,
} from "../crates/service/contract.generated.ts";
import { waitingTexts } from "./after-stop.ts";
import { writeRequest } from "./pending.ts";

function record(id: string, prompts: string[]) {
  const page = decodeRecordPage({
    tag: "record",
    summary: { session: "s", provider: "fixture", title: "s", created_ms: 0, changed_ms: 0, last: 0, activity: "idle", approvals: 0, questions: 0, queued: 0, start: { tag: "ready" } },
    items: [
      {
        prompt: id,
        text: id + " text",
        state: { tag: "waiting", reason: { tag: "queued" } },
      },
    ],
    stopped_queue: { prompts },
    ...(id === "one" ? { next: { position: 1 } } : {}),
  });
  if (page instanceof Refusal) throw new Error("invalid page");
  return page;
}

test("show the whole stopped queue in order before the person chooses", async () => {
  const prompts = ["one", "two"];
  const first = record("one", prompts);
  expect(await waitingTexts(first, async () => record("two", prompts))).toEqual(
    ["one text", "two text"],
  );
  await expect(
    waitingTexts(first, async () => record("two", ["two"])),
  ).rejects.toThrow("Queue changed");
  for (const action of ["send_all", "drop"]) {
    const q = {
      tag: "prompt",
      operation: "new",
      session: "s",
      text: "fresh",
      after_stop: { action, prompts },
    };
    expect<unknown>(writeRequest(q)).toEqual(q);
  }
});
