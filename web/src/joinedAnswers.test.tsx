import { expect, test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import {
  asksSecret,
  elicitationAnswer,
  elicitationComplete,
  elicitationOf,
  type ElicitationField,
  type ElicitationValues,
  joinedAnswerProblem,
} from "./elicitation";
import { ElicitationFields, useElicitationForm } from "./ElicitationFields";
// Recorded from the released Codex adapter behind the real worker.
import recorded from "./joinedAnswers.fixture.json";

interface Recorded {
  name: string;
  request: { request_id: string; tool_call: unknown };
  content?: Record<string, unknown>;
  secret?: boolean;
}
const requests: readonly Recorded[] = recorded;
const fieldsOf = (toolCall: unknown): readonly ElicitationField[] => {
  const form = elicitationOf(toolCall);
  return form?.mode === "form" ? form.fields : [];
};
/** What a person types or picks. Numbers are typed as text. */
const given = (content: Record<string, unknown>): ElicitationValues =>
  Object.fromEntries(
    Object.entries(content).map(([id, value]) => [
      id,
      typeof value === "number" ? String(value) : (value as string | boolean | string[]),
    ]),
  );

function Form({ session, toolCall }: { session: string; toolCall: unknown }): React.JSX.Element {
  const elicitation = elicitationOf(toolCall);
  const form = useElicitationForm(session, "q", elicitation, () => undefined);
  if (!elicitation) return <p>none</p>;
  return (
    <>
      <ElicitationFields
        elicitation={elicitation}
        values={form.values}
        setValue={form.setValue}
        disabled={form.closed}
        problem={form.problem}
      />
      {form.choices.map((choice) => (
        <button key={choice.id} type="button" disabled={choice.disabled}>
          {choice.label}
        </button>
      ))}
    </>
  );
}

test("every recorded form gives the content the agent expects", () => {
  const forms = requests.filter((row) => row.content !== undefined);
  expect(forms.map((row) => row.name)).toEqual([
    "single choice",
    "other with a note",
    "free text",
    "several",
    "multiple choice",
  ]);
  for (const { name, request, content = {} } of forms) {
    const fields = fieldsOf(request.tool_call);
    const values = given(content);
    expect([name, elicitationComplete(fields, values)]).toEqual([name, true]);
    expect(JSON.parse(elicitationAnswer(fields, values).slice("accept:".length))).toEqual(content);
    expect(joinedAnswerProblem("n-1", fields, values)).toBeNull();
  }
});

test("a secret question of a new session takes no input and says why", () => {
  const secret = requests.find((row) => row.secret === true);
  if (!secret) throw new Error("missing recording");
  const { tool_call: toolCall } = secret.request;
  const fields = fieldsOf(toolCall);
  expect(asksSecret("n-1", fields)).toBe(true);
  expect(joinedAnswerProblem("n-1", fields, { key: "x" })).toContain("not supported here");
  const html = renderToStaticMarkup(<Form session="n-1" toolCall={toolCall} />);
  expect(html).toContain("Secret input is not supported here");
  expect(html).toMatch(/<input[^>]*disabled/);
  expect(html).toMatch(/<button type="button" disabled="">Submit/);
  expect(html).toMatch(/<button type="button">Decline/);
  // Other sessions keep their form.
  expect(joinedAnswerProblem("sess-1", fields, { key: "x" })).toBeNull();
  expect(renderToStaticMarkup(<Form session="sess-1" toolCall={toolCall} />)).not.toContain(
    "not supported here",
  );
});

test("an answer over the limit is said before it is sent", () => {
  const text = requests.find((row) => row.name === "free text");
  if (!text) throw new Error("missing recording");
  const fields = fieldsOf(text.request.tool_call);
  const of = (length: number) => ({ why: "\u754c".repeat(length - '{"why":""}'.length) });
  expect(joinedAnswerProblem("n-1", fields, of(8192))).toBeNull();
  expect(joinedAnswerProblem("n-1", fields, of(8193))).toContain("too long");
  expect(joinedAnswerProblem("sess-1", fields, of(8193))).toBeNull();
});

import { derive } from "./derive";
import { questionKey, restoreQuestion, saveQuestion } from "./questionDraft";

test("form answers follow the recorded request across replay, with markup as text", () => {
  const request = requests[0]?.request;
  if (!request) throw new Error("missing question");
  const session_id = "n-example";
  const rows = derive([
    { ...request, session_id, seq: 1, kind: "permission_request", options: [] },
    {
      session_id,
      seq: 2,
      kind: "permission_resolved",
      request_id: request.request_id,
      option_id: "accept",
      answer: JSON.stringify({ db: "東京\n<choice>" }),
    },
    { session_id, seq: 3, kind: "turn_end", stop_reason: "end_turn" },
  ]);
  expect(rows[0]).toMatchObject({
    kind: "permission",
    resolved: true,
    answer: "Which db?\n東京\n<choice>",
  });
});

test("answer drafts survive reload in this tab and never seed another request or secret", () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "sessionStorage");
  const data = new Map<string, string>();
  Object.defineProperty(globalThis, "sessionStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, v: string) => data.set(key, v),
    },
  });
  try {
    const fields = fieldsOf(requests[0]?.request.tool_call);
    const key = questionKey("n-test", "q", 4, fields);
    saveQuestion(key, { db: "SQLite" });
    expect(restoreQuestion(key, fields)).toEqual({ db: "SQLite" });
    expect(restoreQuestion(questionKey("n-test", "q", 10, fields), fields)).toEqual({});
    expect(restoreQuestion(questionKey("n-other", "q", 4, fields), fields)).toEqual({});
    const secret = fields.map((f) => ({ ...f, secret: true }));
    saveQuestion(questionKey("n-test", "q", 4, secret), { db: "hidden" });
    expect(restoreQuestion(key, secret)).toEqual({});
    expect([...data.values()].join("")).not.toContain("hidden");
  } finally {
    if (previous) Object.defineProperty(globalThis, "sessionStorage", previous);
    else Reflect.deleteProperty(globalThis, "sessionStorage");
  }
});

import { bindCourse, confirmCourses, courseKey, courseText, keepCourse, trackCourse } from "./courseDraft";

test("a cut after decline keeps the follow-up until its exact service receipt", () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const data = new Map<string, string>();
  Object.defineProperty(globalThis, "localStorage", {
    configurable: true,
    value: {
      getItem: (key: string) => data.get(key) ?? null,
      setItem: (key: string, v: string) => data.set(key, v),
      removeItem: (key: string) => data.delete(key),
    },
  });
  try {
    const key = courseKey("n-test", "q:4");
    if (!key) throw new Error("missing draft key");
    expect(keepCourse(key, "follow-up")).toBe(true);
    trackCourse("n-test", key, "follow-up", "capture");
    bindCourse("n-test", "capture", "submission");
    confirmCourses("n-test", ["capture", "another"]);
    confirmCourses("n-other", ["submission"]);
    expect(courseText(key)).toBe("follow-up");
    confirmCourses("n-test", ["submission"]);
    expect(courseText(key)).toBe("");
    keepCourse(key, "newer");
    trackCourse("n-test", key, "older", "queued");
    confirmCourses("n-test", ["queued"]);
    expect(courseText(key)).toBe("newer");
  } finally {
    if (previous) Object.defineProperty(globalThis, "localStorage", previous);
    else Reflect.deleteProperty(globalThis, "localStorage");
  }
});
