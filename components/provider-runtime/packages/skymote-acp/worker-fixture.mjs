// Entry point of the test-only worker package.
import { serve } from "./launch.mjs";
import { Fake } from "./fake.mjs";
import { existsSync, readFileSync, writeFileSync } from "node:fs";

const fake = new Fake();
const resumed = existsSync("started");
if (resumed) {
  fake.sessions.push({ sessionId: "remote" });
  fake.history = JSON.parse(readFileSync("started", "utf8"));
}
fake.onPrompt = () => {
  if (!resumed) {
    fake.state("running");
    fake.cut(1012);
    fake.update({
      sessionUpdate: "tool_call_update",
      toolCallId: "wake",
      title: "ScheduleWakeup",
      name: "ScheduleWakeup",
      rawInput: { delaySeconds: 3, prompt: "again" },
      _meta: { unknown: true },
    });
    fake.text("completed offline");
  } else {
    fake.state("running");
    fake.text("resumed");
  }
  fake.state("idle");
  writeFileSync("started", JSON.stringify(fake.history));
};
serve(fake.open, process.cwd());
