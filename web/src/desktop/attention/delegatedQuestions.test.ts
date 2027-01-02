import { expect, test } from "bun:test";
import { approvalChoicePaths, localApprovalChoiceIndex } from "./approvalKeys";
import type { DelegatedInput } from "../../delegation/delegatedInputsModel";
import type { Envelope, SessionMeta } from "../../protocol";
import { attentionFromDelegatedQuestion, attentionOwner } from "./attentionRequests";
import { delegatedQuestionRequests } from "./useDesktopDelegatedQuestionsController";
import { permission } from "./testFixtures";

const parent = {
  id: "parent",
  title: "Parent",
  provider: "codex",
  cwd: ".",
  status: "busy",
} as SessionMeta;
const child = {
  ...parent,
  id: "child",
  title: "Child",
  parent_session_id: parent.id,
  attention: { approvals: 0, questions: 1 },
};
const question: DelegatedInput = {
  key: "child:request",
  task: "T1",
  relation: "delegation",
  input: {
    kind: "question",
    title: "Pick a data source",
    summary: "Pick a data source",
    child: "child",
    request_id: "request",
    options: [
      { id: "a", label: "Local", kind: "allow_once" },
      { id: "b", label: "Remote", kind: "allow_once" },
    ],
    elicitation: {
      mode: "form",
      sessionId: "child",
      message: "Which source?",
      requestedSchema: {
        type: "object",
        properties: {
          source: { type: "string", enum: ["Local", "Remote"] },
          secret: { type: "string", format: "password" },
        },
        required: ["source"],
      },
    },
  },
};

test("delegate question maps the exact wire options and real form to the child", () => {
  const request = attentionFromDelegatedQuestion(attentionOwner("child", child, parent), question);
  expect(request?.owner.sessionId).toBe("child");
  expect(request?.owner.parentId).toBe("parent");
  expect(request?.kind).toBe("question");
  expect(request?.item.options.map((option) => option.optionId)).toEqual(["a", "b"]);
  expect(request?.item.elicitation?.mode).toBe("form");
  expect(
    request?.item.elicitation?.mode === "form" && request.item.elicitation.fields[0]?.kind,
  ).toBe("single");
});

test("Context uses a direct sequence-bound question once, never the parent's own permission", () => {
  const request = permission("child", 7, { requestKind: "question" });
  const sessions = new Map([
    ["parent", parent],
    ["child", child],
  ]);
  const rows = delegatedQuestionRequests(parent.id, [question], sessions, new Map(), [
    permission("parent"),
    request,
  ]);
  expect(rows.map((row) => row.key)).toEqual([request.key]);
});

test("a stale watch cannot resurrect a child question already resolved in its timeline", () => {
  const sessions = new Map([
    ["parent", parent],
    ["child", child],
  ]);
  const timeline: Envelope[] = [
    {
      session_id: "child",
      seq: 7,
      kind: "permission_resolved",
      request_id: "request",
      option_id: "a",
    },
  ];
  expect(
    delegatedQuestionRequests(parent.id, [question], sessions, new Map([["child", timeline]]), []),
  ).toEqual([]);
  const fromWatch = delegatedQuestionRequests(
    parent.id,
    [question, question],
    sessions,
    new Map(),
    [],
  );
  expect(fromWatch).toHaveLength(1);
  expect(fromWatch[0]?.source).toBe("watch");
});

test("Context question ordinals and legacy letters resolve the same exact choices", () => {
  const paths = approvalChoicePaths([
    { label: "Local", kind: "allow_once" },
    { label: "Remote", kind: "allow_once" },
    { label: "Decline", kind: "reject_once" },
  ]);
  expect(localApprovalChoiceIndex(paths, "1")).toBe(0);
  expect(localApprovalChoiceIndex(paths, "2")).toBe(1);
  expect(localApprovalChoiceIndex(paths, "3")).toBe(2);
  expect(localApprovalChoiceIndex(paths, "r")).toBe(1);
  expect(localApprovalChoiceIndex(paths, "4")).toBe(-1);
  expect(localApprovalChoiceIndex(paths, "2", true)).toBe(-1);
  expect(localApprovalChoiceIndex(paths, "r", true)).toBe(1);
});

test("a question of a child keeps its place, so that the answer can name it", () => {
  const owner = attentionOwner("child", child, parent);
  const placed = { ...question, input: { ...question.input, seq: 7 } } as DelegatedInput;
  expect(attentionFromDelegatedQuestion(owner, placed)?.item.seq).toBe(7);
  expect(attentionFromDelegatedQuestion(owner, question)?.item.seq).toBe(-1);
});
