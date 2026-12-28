// The disposable Codex peer keeps slow-source open for 15 seconds.
module.exports = async ({ N, U, u, e, p, shot, signedIn, make, errors, m, OUT }) => {
  const { assert, pause, until } = U;
  const { step, capture, visible, btn, loc, key } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  const ok = await step("replace-busy", async () => {
    await signedIn();
    p.setDefaultTimeout(14000);
    const source = await make("codex");
    await pause(650);
    const send = async (text) => {
      await u.type(text);
      assert(await u.press(6000));
    };
    await send("slow-source");
    await until(async () => (await N.ran(source)).includes("slow-source"), "worker", 25000);
    const original = await N.sum(source);
    assert(original.agent?.id.startsWith("agt_"));
    if (m) {
      if (await btn(/^Open sessions$/).isVisible()) await btn(/^Open sessions$/).tap();
      await pause(850);
      await btn(new RegExp("^row actions " + source + "$")).tap();
    } else {
      await loc('[data-desktop-item="' + source + '"]').focus();
      await key("s");
    }
    await visible(p.getByRole("menuitem", { name: /^Replace or fork/ })).click();
    await pause(750);
    await capture("before");
    assert.equal((await N.last(source)).state.tag, "running");
    await btn(/^Replace(?:$|\s)(?!or)/i).click();
    await pause(1000);
    await capture("stage");
    const staged = await N.sum(source);
    assert(staged.handoff_version > 0, "not staged");
    assert.equal((await N.last(source)).state.tag, "running");
    await N.over(source, 30000);
    await pause(1500);
    await capture("ready");
    await send("continuation-one");
    const arrivals = async () =>
      (await N.cx("prompts")).filter((x) => x.text.includes("continuation-one"));
    await until(async () => (await arrivals()).length > 0, "continuation", 25000);
    const target = (await arrivals())[0].s;
    assert.notEqual(source, target);
    await N.over(target);
    await pause(1200);
    await capture("destination");
    const next = await N.sum(target);
    assert.equal(next.continued_from, source);
    assert.deepEqual(next.agent, original.agent);
    await send("continuation-two");
    await until(async () => (await N.ran(target)).includes("continuation-two"), "follow-up", 16000);
    await N.over(target);
    assert.equal((await arrivals()).length, 1);
    assert.deepEqual(await N.ran(source), ["slow-source"]);
    assert.equal((await N.ran(target)).length, 2);
    await capture("complete");
    return { source, target, agent: next.agent };
  });
  assert(ok, "Replace failed");
};
