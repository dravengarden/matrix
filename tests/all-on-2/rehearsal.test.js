import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import choice from "./choice.json";

test("every boolean service offer has a deliberate rehearsal setting", () => {
  const config = readFileSync("next/crates/service-host/src/host/config.rs", "utf8")
    .split("pub struct Config {")[1]
    .split("\n}")[0];
  const keys = [...config.matchAll(/^    pub\(super\) (\w+): bool,/gm)].map((x) => x[1]);
  assert.deepEqual(
    keys.sort(),
    Object.keys(choice)
      .filter((k) => typeof choice[k] === "boolean")
      .sort(),
  );
  assert.deepEqual(keys.filter((k) => !choice[k]).sort(), [
    "agent_layout",
    "agent_sessions",
    "image_own_account",
    "pack_reads",
    "pi_anthropic",
    "schedule_draft",
    "settings_reset",
  ]);
  for (const name of [
    "queue_lease",
    "steer_source",
    "delivery_policy",
    "draft_order",
    "folder_trash",
    "trash_children",
    "undo",
    "delete_permanently",
    "empty_trash",
    "session_memory",
    "automatic_updates",
    "agent_profiles",
  ])
    assert.equal(choice[name], true);
  for (const name of ["extension_view", "project_checks", "worktree_view", "selection_review"])
    assert.deepEqual(choice[name], [choice.memory_home]);
  assert.equal(choice.agent_calls.mode, "reviews");
  assert(choice.link.max > 0);
});

test("product changes in the browser scenarios use page controls", () => {
  for (const scenario of [
    "person",
    "controls",
    "work",
    "library",
    "replace",
    "../all-on-3/gaps",
    "../all-on-3/lifetime",
    "../all-on-3/tasks",
    "../all-on-3/waiting",
    "../all-on-3/links",
    "../all-on-3/activity",
  ]) {
    const source = readFileSync("tests/all-on-2/" + scenario + ".cjs", "utf8").replace(/\s+/g, " ");
    assert.doesNotMatch(
      source,
      /N\.(?:say|mk|retry|login)\(|\.request\.(?:post|patch|put|delete)\(/,
    );
    for (const [line] of source.matchAll(/N\.api\([^)]*\)/g)) {
      assert.match(line, /tag:\s*"(?:drafts|list)"|\/v1\/session-tools/);
    }
  }
});
