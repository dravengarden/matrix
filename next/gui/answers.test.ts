import { expect, test } from "bun:test";
import { existsSync } from "node:fs";

const next = new URL("..", import.meta.url).pathname;
const run = (...args: string[]) => {
  const done = Bun.spawnSync(["python3", "-B", ...args], { cwd: next, stdout: "pipe", stderr: "pipe" });
  return { code: done.exitCode, said: done.stdout.toString() + done.stderr.toString() };
};

test("the check of the legacy answers finds each kind of hidden gap", () => {
  expect(run("tools/gap-audit/answers_test.py")).toMatchObject({ code: 0 });
});

// The legacy page is the specification for as long as it is here.
test.if(existsSync(next + "../web/src/protocol.ts"))("every legacy request and field has one answer", () => {
  const { code, said } = run("tools/gap-audit/answers.py", "..");
  expect(said).toContain("requests: ");
  // A change of the legacy page is told, and is no fault of whoever lands now.
  if (said.includes("The legacy page changed")) console.warn(said);
  expect(code).toBe(0);
}, 60_000);
