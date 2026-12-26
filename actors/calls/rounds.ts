import { decodeCounts, type T_Review, type T_Rounds } from "./contract.generated.ts";

function clean(review: T_Review): boolean {
  return (
    review.complete === true &&
    (review.verdict === "approve" || review.verdict === "needs-attention") &&
    review.severities !== undefined &&
    !review.severities.some((s) => /^(critical|high)$/i.test(s))
  );
}

// The ledger supplies a single turn in ledger order and the lifetime child
// count separately. Only a later completed matching round replaces cleanliness.
export function rounds(input: T_Rounds): ReturnType<typeof decodeCounts> {
  let total = 0,
    routine = 0,
    task = 0,
    child = 0,
    last = false;
  for (const row of input.reviews) {
    if (row.reused || row.purpose !== input.purpose) continue;
    total++;
    if (!row.high) routine++;
    const sameTask = input.task !== undefined && (row.task ?? row.origin) === input.task;
    const sameChild = input.child !== undefined && row.child === input.child;
    if (sameTask) task++;
    if (sameChild) child++;
    if (row.completed && (sameTask || sameChild)) last = clean(row);
  }
  const lifetime = input.child === undefined ? 0 : input.child_total;
  const max = Math.max(1, Math.min(3, input.high_max));
  const budgets = {
    routine_per_task: 1,
    routine_per_turn: 2,
    high_per_task: max,
    total_per_turn: 6,
  };
  // Display only. The host enforces the current limits at admission.
  function hint() {
    const kind = input.purpose === "design_review" ? "plan/design" : "code";
    if (last)
      return `the latest completed ${kind} review for this task/child in this turn reported no critical or high findings; fix any worthwhile medium/low items, verify with tests/gates, and finish instead of running another round (a new user message starts a fresh turn budget)`;
    if (lifetime >= 3)
      return `this review child already completed ${lifetime} rounds (max 3); stop looping and rethink or redesign the mechanism, or check with the user instead of running another round`;
    if (!input.high && child >= 1)
      return `routine reviews are limited to 1 round per task/child in a turn (already used ${child}); fix valid findings, verify with tests/gates, and finish instead of running fix-confirmation loops. Only truly critical work (risk:'high' with a concrete reason) may iterate up to 3 rounds while critical/high findings remain, or wait for a new user message asking for another review`;
    if (input.high && task >= 3)
      return `this task already used ${task} ${kind} review rounds in this owner turn (max 3 for high-risk work); stop looping and rethink or redesign the mechanism, or check with the user instead of running more rounds`;
    if (!input.high && task >= 1)
      return `routine ${kind} reviews are limited to 1 round per task in a turn (already used ${task}); fix valid findings, verify with tests/gates, and finish instead of running fix-confirmation loops. Only truly critical work (risk:'high' with a concrete reason) may iterate up to 3 rounds while critical/high findings remain, or wait for a new user message asking for another review`;
    if (!input.high && routine >= 2)
      return `this owner turn already used ${routine} routine ${kind} reviews (max 2); stop reviewing and verify with tests/gates instead of looping, or wait for a new user message`;
    if (total >= 6)
      return `this owner turn already used ${total} ${kind} reviews (max 6); stop reviewing and report to the user (a new user message starts a fresh budget)`;
    if (input.high && (task >= max || child >= max))
      return `the configured high-risk review limit is ${max} rounds per task/child in this turn; stop and verify or rethink unresolved blocking findings`;
    return null;
  }
  return decodeCounts({
    tag: input.tag,
    child_total: lifetime,
    child_in_turn: child,
    task_in_turn: task,
    routine_in_turn: routine,
    total_in_turn: total,
    last_structured_clean: last,
    logged: Math.max(total, lifetime),
    budgets,
    hint: hint(),
  });
}
