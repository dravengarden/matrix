import { expect, test } from "bun:test";
import { pageRequest, questionPages } from "./pages.ts";
import { inspect } from "./paths.ts";
import type { Envelope } from "./wire.ts";

function prompt(seq: number, text: string, cmid?: string): Envelope {
  return { session_id: "n-a", seq, kind: "update", ...((cmid != null && cmid !== "") ? { cmid } : {}),
    update: { sessionUpdate: "user_message_chunk", content: { text } } };
}
const end = (seq: number): Envelope => ({ session_id: "n-a", seq, kind: "turn_end", stop_reason: "end" });
const path = "/api/sessions/n-a/question-pages";
async function answer(url: string) {
  const request = new Request("https://fixture.invalid" + url);
  expect(await inspect(request)).toBe("new");
  const { pathname, searchParams } = new URL(request.url);
  const page = pageRequest(pathname, searchParams);
  if (page == null) throw new Error("page");
  return questionPages(page, 10, async (before) => {
    if (before === 10) return { rows: [prompt(6, "next", "p2"), end(7), prompt(8, "/compact", "p3"), end(9)], from: 6, reached: false };
    expect(before).toBe(6);
    return { rows: [prompt(1, "agent"), prompt(2, "# First", "p1"), end(3)], from: 1, reached: true };
  }, request.signal);
}
test("question directory, previous page and inherited detail use the same human roots", async () => {
  expect(await answer(path + "?limit=1")).toEqual({ total: 2, exact: true, next_before_seq: 6, pages: [{ id: 6, title: "next", ordinal: 2 }] });
  expect(await answer(path + "?before=6")).toMatchObject({ pages: [{ id: 2, title: "First", ordinal: 1 }] });
  expect(await answer("/api/history/n-a?question_page=true&before_seq=10&v=1")).toMatchObject({ events: [{ seq: 6 }, { seq: 7 }], next_before_seq: 6 });
  expect(await answer("/api/sessions/n-b/lineage/n-a/question-pages/2?after_seq=2")).toEqual({ events: [end(3)], next_after_seq: null });
  expect(await answer(path + "/1")).toBeUndefined();
});

test("the detail limit excludes later turns even across history windows", async () => {
  const page = pageRequest(path + "/2", new URLSearchParams());
  if (page == null) throw new Error("page");
  const newer = Array.from({ length: 16385 }, (_, i) => prompt(5 + i, "reply"));
  expect(await questionPages(page, undefined, async (before) => before === undefined
    ? { rows: [prompt(4, "second", "p2"), ...newer], from: 4, reached: false }
    : { rows: [prompt(2, "first", "p1"), end(3)], from: 2, reached: true },
  new AbortController().signal)).toMatchObject({ events: [{ seq: 2 }, { seq: 3 }] });
});
