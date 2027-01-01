// Real-worker browser guest. The provider keeps the first turn open and
// records every interrupt, even those received after a turn has finished.
const assert = require("node:assert/strict");

module.exports = async function queuedStop({
  enqueue, history, cancel, wait, release, provider, commands,
}) {
  const next = "say next waiting";
  await enqueue(next);
  await wait(async () => (await history()).items.some(
    entry => entry.text === next && entry.state.tag === "waiting" && entry.state.reason.tag === "queued",
  ), "next queued");
  assert(!provider().prompts.includes(next));
  assert.equal(await cancel(), 202);
  await wait(async () => (await history()).summary.call.state === "stopped", "stop");
  const held = await history();
  const waiting = held.items.find(entry => entry.text === next);
  assert(waiting);
  assert.deepEqual(held.stopped_queue?.prompts, [waiting.prompt]);
  assert(!provider().prompts.includes(next));
  await release(held.stopped_queue.prompts);
  await wait(async () => (await history()).items.some(
    entry => entry.prompt === waiting.prompt && entry.state.tag === "delivered",
  ), "waiting reply");
  const { prompts, interrupts } = provider();
  assert.equal(prompts.filter(text => text === next).length, 1);
  assert.equal(commands().length, 1);
  assert.equal(interrupts.length, 1);
  assert(interrupts[0].active);
  assert.equal(interrupts[0].active, interrupts[0].target);
};
