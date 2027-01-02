import { test } from "../../../next/gui/fixture/time.ts";
import { assertEquals, assertRejects } from "../../../tools/test-assert.ts";
import { ResponseError } from "../api/responseFailure.ts";
import { currentCardeaReview, subscribeCardeaReview } from "./cardeaReview.ts";
import { confirmEdit, type StepUpChallenge } from "./cardeaStepUp.ts";

type Saved = { revision: number };
type Reply = Saved | StepUpChallenge;
type Step = { action: string; intent_id?: string; approval?: { request_id: string } };

const required = { status: "step_up_required", protocol: "v4", base: 3 } as const;
const opened = {
  ...required,
  request_id: "request",
  review_url: "https://cardea.example/v4/review/request",
};
const offline = (): TypeError => new TypeError("Failed to fetch");

/** Answers each step from a script and ends every wait at once. */
function server(script: (Reply | Error)[]) {
  const steps: Step[] = [];
  const challenges: unknown[] = [];
  const reviews: (string | undefined)[] = [];
  const send = async (step: unknown, challenge?: StepUpChallenge): Promise<Reply> => {
    steps.push(step as Step);
    challenges.push(challenge);
    reviews.push(currentCardeaReview()?.url);
    const reply = script.shift();
    queueMicrotask(wake);
    if (!reply) throw new Error("unexpected request");
    if (reply instanceof Error) throw reply;
    return reply;
  };
  return { send, steps, challenges, reviews };
}
function wake(): void {
  setTimeout(() => globalThis.dispatchEvent(new Event("focus")), 1);
}

test("an edit that needs no confirmation is returned as saved", async () => {
  const { send, steps } = server([{ revision: 4 }]);
  assertEquals(await confirmEdit<Saved>(send), { revision: 4 });
  assertEquals(steps, [{ action: "begin" }]);
});

test("a review is shown until it is approved, then the edit is saved", async () => {
  const { send, steps, challenges, reviews } = server([
    required,
    opened,
    required,
    { revision: 4 },
  ]);
  assertEquals(await confirmEdit<Saved>(send), { revision: 4 });
  const intent_id = steps[1]?.intent_id ?? "";
  assertEquals(/^[\w-]{22}$/u.test(intent_id), true);
  const confirm = { action: "v4_confirm", intent_id, approval: { request_id: "request" } };
  assertEquals(steps, [{ action: "begin" }, { action: "v4_begin", intent_id }, confirm, confirm]);
  // The plan that the server described goes back with every later step.
  assertEquals(challenges, [undefined, required, required, required]);
  assertEquals(reviews, [undefined, undefined, opened.review_url, opened.review_url]);
  assertEquals(currentCardeaReview(), null);
});

test("a lost begin is retried under the same intent", async () => {
  const { send, steps } = server([required, offline(), opened, { revision: 4 }]);
  assertEquals(await confirmEdit<Saved>(send), { revision: 4 });
  assertEquals(steps[1], steps[2]);
});

test("a refusal closes the review", async () => {
  const { send } = server([required, opened, new Error("Cardea did not confirm")]);
  await assertRejects(() => confirmEdit<Saved>(send), Error, "Cardea did not confirm");
  assertEquals(currentCardeaReview(), null);
});

test("a refusal after a lost reply does not claim that nothing was saved", async () => {
  for (const lost of [offline(), new ResponseError("Bad gateway", 502)]) {
    const { send } = server([required, opened, lost, new Error("Cardea did not confirm")]);
    await assertRejects(() => confirmEdit<Saved>(send), Error, "Reload to see");
  }
});

test("the same approval is used after a lost reply", async () => {
  const { send, steps } = server([
    required,
    opened,
    new ResponseError("Bad gateway", 502),
    { revision: 4 },
  ]);
  assertEquals(await confirmEdit<Saved>(send), { revision: 4 });
  assertEquals(steps[2], steps[3]);
});

test("cancelling stops asking", async () => {
  const { send, steps } = server([required, opened]);
  const off = subscribeCardeaReview(() => currentCardeaReview()?.cancel());
  try {
    await assertRejects(() => confirmEdit<Saved>(send), Error, "Confirmation cancelled");
  } finally {
    off();
  }
  assertEquals(steps.length, 2);
  assertEquals(currentCardeaReview(), null);
});

test("a save that was under way when the owner cancelled is still reported", async () => {
  const { send } = server([required, opened, { revision: 4 }]);
  const saved = await confirmEdit<Saved>(async (step, challenge) => {
    if ((step as Step).action === "v4_confirm") currentCardeaReview()?.cancel();
    return send(step, challenge);
  });
  assertEquals(saved, { revision: 4 });
});
