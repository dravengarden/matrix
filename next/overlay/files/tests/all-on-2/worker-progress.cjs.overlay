// Installed guest only. Use a fresh session for each probe. The scripted
// app-server records turn/interrupt before replying, even after turn end.
const assert = require("node:assert/strict");

exports.plan = async ({ p, phone, pause, shot }) => {
  const open = p.getByRole("button", {
    name: phone ? /^Expand plan/i : /^Plan ·|^Expand plan/i,
  }).filter({ visible: true }).first();
  // The desktop may restore the open companion after a reload.
  if (!(await p.getByText("Read fixture", { exact: true }).first().isVisible())) {
    await open.click({ timeout: 8000 });
  }
  await pause(750);
  await shot("plan");
  const body = await p.locator("body").innerText();
  assert.match(body, /1\s*\/\s*2/);
  assert.match(body, /Read fixture/);
  assert.match(body, /Check result/);
};

exports.stopChild = async ({ p, child, paths, interrupts, until, pause, shot }) => {
  const visible = (l) => l.filter({ visible: true }).first();
  const chip = visible(p.getByRole("button", { name: /^Background tasks|^running · From Codex/ }));
  await chip.waitFor({ timeout: 30000 });
  await pause(750);
  await chip.tap();
  await pause(1000);
  const all = visible(p.locator("[data-mobile-tasks-all]"));
  if (await all.isVisible()) {
    await all.click();
    await pause(550);
  }
  await visible(p.locator('[data-task-tree-row] [aria-label^="From Codex"]')).tap();
  await pause(950);
  await visible(p.locator("[data-task-detail-stop]")).click();
  await pause(600);
  await shot("confirm");
  await p.getByRole("button", { name: "Stop", exact: true }).filter({ visible: true }).last().tap();
  await until(() => interrupts().length, "child interrupt", 16000);
  await pause(2200);
  if (await all.isVisible()) await all.click();
  await visible(p.locator('[data-task-tree-row] [aria-label^="From Codex"][aria-label*="Stopped"]'))
    .waitFor({ timeout: 15000 });
  await shot("stopped");
  const sent = paths.filter((path) => path === "POST /v1/calls/stop");
  const received = interrupts();
  console.log("PROOF stop", child, JSON.stringify(sent), JSON.stringify(received));
  assert.equal(sent.length, 1);
  assert.equal(received.length, 1);
  const [hit] = received;
  assert.equal(hit.s, child);
  assert(hit.expected && hit.owner);
  assert.equal(hit.actual, hit.expected);
  assert.equal(hit.thread, hit.owner);
};
