import { test } from "bun:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import {
  accept,
  BASELINE,
  type Baseline,
  differences,
  manifestText,
  promptSites,
  rustItem,
  rustText,
  shipped,
  SOURCES,
  usageDefaults,
  usageSites,
  workerPin,
} from "./check-claude-boundary.ts";

const LAUNCH = `
impl Broker {
    /// Starts a worker.
    async fn spawn_worker(&self) -> [u8; 2] {
        command.args(["--user", "--property=Restart=no"]); // unit
        if c == '"' { command.env("HOME", home); }
    }
    fn unrelated(&self) { log("one"); }
}
#[cfg(test)]
mod tests { fn spawn_worker() { fake(); } }
`;

test("an item ignores comments, layout, tests and its neighbours", () => {
  const before = rustItem(LAUNCH, "spawn_worker");
  const edited = LAUNCH.replace("/// Starts a worker.", "/// Starts one worker for a session.")
    .replace(" // unit", "\n        // the unit\n")
    .replace('log("one")', 'log("two"); more()')
    .replace("fake()", "other_fake()");
  assert.equal(rustItem(edited, "spawn_worker"), before);
  assert.ok(!before.includes("fake"));
});

test("an item changes with an argument, a variable or a unit property", () => {
  const before = rustItem(LAUNCH, "spawn_worker");
  for (const [from, to] of [
    ["Restart=no", "Restart=on-failure"],
    ['"HOME"', '"HTTPS_PROXY"'],
    ['"--user", ', ""],
  ]) {
    assert.notEqual(rustItem(LAUNCH.replace(from!, to!), "spawn_worker"), before, from);
  }
});

test("a renamed or removed item is an error, not a pass", () => {
  assert.throws(() => rustItem("fn other() {}", "spawn_worker"), /no definition/);
  assert.throws(() => workerPin("", '{"nodes":{}}'), /no pinned worker source/);
});

test("constants keep their literal text", () => {
  const text = rustItem('pub const P: &str = "a  // b";\nconst Q: u8 = 1;', "P");
  assert.equal(text, 'const P: &str = "a  // b";');
  assert.equal(rustText("let c = 'x'; // note"), "let c = 'x';");
});

test("manifests ignore release stamps and presentation, not pins or environment", () => {
  const manifest = {
    version: "1",
    component_release: "2",
    display: { name: "Claude" },
    components: [{ id: "a", version: "1" }],
    runtime: { environment: { A: "1" }, dependencies: [{ id: "cli", integrity: "sha512-a" }] },
  };
  const before = manifestText(JSON.stringify(manifest));
  const stamped = structuredClone(manifest);
  stamped.version = "9";
  stamped.component_release = "9";
  stamped.display.name = "Claude Code";
  stamped.components[0]!.version = "9";
  assert.equal(manifestText(JSON.stringify(stamped)), before);
  const pinned = structuredClone(manifest);
  pinned.runtime.dependencies[0]!.integrity = "sha512-b";
  assert.notEqual(manifestText(JSON.stringify(pinned)), before);
  const environment = structuredClone(manifest);
  environment.runtime.environment.A = "2";
  assert.notEqual(manifestText(JSON.stringify(environment)), before);
});

test("prompt sites count production senders and name automatic origins", () => {
  const source = `
    fn fire(hub: &Hub) {
      hub.submit_automatic(id, text, cmid, "schedule");
      let origin = DeliveryOrigin::cowboy(
        "keep_warm",
      );
      runtime.send(id, AgentCommand::Prompt(blocks, None, None));
    }
    #[cfg(test)]
    fn test_only() { hub.submit_automatic(id, text, cmid, "test"); }
  `;
  assert.deepEqual(promptSites(source), {
    "worker prompt": 1,
    "automatic prompt": 1,
    'origin "keep_warm"': 1,
  });
});

test("prompt sites count whoever sends a side question or passes one on", () => {
  const senders = [
    "runtime.btw(session, command)",
    "runtime\n.btw(session, command)",
    "btw::handle(state, caller, cmd)",
    "side_question(state, caller, cmd)",
    "tx.try_send(CoreCommand::BtwAsk { session_id, question })",
    "hub.send(id, AgentCommand::BtwAsk { question })",
  ];
  for (const sender of senders) {
    assert.deepEqual(promptSites(`fn send() { ${sender}; }`), { "side question": 1 }, sender);
  }
  const others = `
    fn stop() { runtime.send(AgentCommand::BtwCancel { request_id }); btw::offered(shared, worker); }
    #[cfg(test)]
    fn test_only() { runtime.btw(session, AgentCommand::BtwAsk { question }); }
  `;
  assert.deepEqual(promptSites(others), {});
});

test("usage sites count collector starts, and defaults keep the pace", () => {
  const source = `
    async fn poll(state: &State) {
      let permit = state.usage.limiter.start_bounded(provider, key, now, last);
      state.machine_control.begin_native_usage(&connection, &profile);
    }
    #[cfg(test)]
    fn test_only() { limiter.start(a, b, c); }
  `;
  assert.deepEqual(usageSites(source), { "collector dispatch": 1, "collector start": 1 });
  const field = `
        key: "usage.account_interval",
        kind: Kind::Duration { min: Duration::from_mins(5) },
        default: Value::Duration(Duration::from_mins(5)),
        reload: Reload::Live,`;
  const minutes = usageDefaults(field)["config usage.account_interval"];
  assert.equal(minutes, "Value::Duration(Duration::from_mins(5))");
  assert.throws(() => usageDefaults(""), /no usage defaults/);
});

test("tests and notes are not part of the shipped plugin", () => {
  assert.ok(shipped("plugins/claude-code/runtime/launch.mjs"));
  assert.ok(!shipped("plugins/claude-code/runtime/launch.test.mjs"));
  assert.ok(!shipped("plugins/claude-code/USAGE.md"));
});

test("new, changed and gone entries all fail, and only a reasoned update accepts them", () => {
  const baseline: Baseline = {
    schema: 1,
    groups: {
      a: { reason: "first recorded state", entries: { x: "1", y: 2, z: "3" } },
      b: { reason: "first recorded state", entries: { k: "1" } },
    },
  };
  const actual = { a: { x: "2", y: 3, w: "4" }, b: { k: "9" } };
  assert.deepEqual(differences({ a: { x: "1", y: 2, z: "3" }, b: { k: "1" } }, baseline), []);
  assert.deepEqual(differences(actual, baseline), [
    "a: x (changed)",
    "a: y (2 -> 3)",
    "a: w (new)",
    "a: z (gone)",
    "b: k (changed)",
  ]);
  assert.throws(() => accept(actual, baseline, "a", ""), /--reason/);
  assert.throws(() => accept(actual, baseline, "c", "a good enough reason"), /unknown group/);
  // Accepting one group leaves the other one failing.
  const next = accept(actual, baseline, "a", "a good enough reason");
  assert.deepEqual(differences(actual, next), ["b: k (changed)"]);
});

test("the recorded baseline covers the launch, the pins and the automatic sources", async () => {
  const { groups } = JSON.parse(await readFile(BASELINE, "utf8")) as Baseline;
  assert.deepEqual(
    Object.keys(groups).sort(),
    [...Object.keys(SOURCES), "prompt-sources", "usage-collection", "worker-source"].sort(),
  );
  const entries = (name: string) => groups[name]!.entries;
  assert.ok(entries("worker-launch")["components/machine/src/machine_broker.rs#spawn_worker"]);
  assert.ok(entries("plugin")["plugins/claude-code/provider.json"]);
  assert.match(
    String(entries("worker-source")["flake.nix#cowboy-workers.url"]),
    /rev=[0-9a-f]{40}/,
  );
  assert.equal(entries("prompt-sources")["src/core/hub_wakeup.rs#automatic prompt"], 1);
});
