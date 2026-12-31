import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { frames, scenarios, selected } from "./targets.mjs";

const expected = readFileSync("tests/next-release/pictures.txt", "utf8").trim().split("\n");
const labels = [];
for (const phone of [false, true]) {
  for (const theme of ["light", "dark"]) {
    for (const screen of scenarios(phone)) {
      for (const frame of frames(screen, phone)) {
        const name = [phone ? "phone" : "desktop", theme, frame].join("-");
        assert.ok(selected(new RegExp("^" + name + "$"), phone, theme, frame));
        assert.ok(!selected(new RegExp("^" + name + "$"), !phone, theme, frame));
        labels.push(name);
      }
    }
  }
}
assert.deepEqual(labels.sort(), expected);
assert.deepEqual(frames("running", true), ["running", "queue-open"]);
assert.deepEqual(frames("running", false), ["running", "queue-closed"]);
assert.ok(frames("update", true).includes("update-arrival"));
assert.ok(frames("composer", true).includes("composer-keyboard"));
