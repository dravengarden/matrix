// Installed guest with the scripted Codex peer. All writes use original controls.
module.exports = async ({ N, U, u, p, e, shot, at, m, signedIn, make, errors, OUT }) => {
  const { assert, pause, until } = U;
  const { step, capture, visible, btn, loc } = require("./steps.cjs")({ p, shot, e, errors, OUT });
  // Delay publication only. Every response still comes from the installed
  // service, and the first history read supplies the actual fork receipt.
  await p.addInitScript(() => {
    const network = window.fetch;
    let child;
    let reads = 0;
    window.fetch = async (input, init) => {
      const path = new URL(input.url ?? input, location.href).pathname;
      const command = path === "/v1/commands" && typeof init?.body === "string" && JSON.parse(init.body);
      if (command?.tag === "fork") child = command.session;
      const reply = await network(input, init);
      if (path === "/v1/watch" && reply.body) {
        return new Response(reply.body.pipeThrough(new TransformStream({
          async transform(bytes, stream) {
            await window.holdList;
            stream.enqueue(bytes);
          },
        })), reply);
      }
      if (command?.tag === "history" && command.session === child && ++reads > 1) await window.holdList;
      return reply;
    };
  });
  await signedIn();
  p.setDefaultTimeout(18000);
  const source = await make("codex");
  await u.type("message-one");
  assert(await u.press());
  await until(async () => (await N.ran(source)).includes("message-one"), "first prompt", 30000);
  await N.over(source);
  await pause(850);

  async function openFile() {
    if (m) {
      await btn("Open code").click();
      await pause(550);
      await btn("Worktree files").click();
    } else {
      if (await btn(/^Code$/).isVisible()) await btn(/^Code$/).click();
      else {
        await btn(/^New work tab/).click();
        await visible(p.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Code/ })).click();
      }
      await pause(650);
      if (await btn("Show the Navigator").isVisible()) await btn("Show the Navigator").click();
      await loc("[data-review-navigator-tab=files]").click();
    }
    await btn(/^file$/i).click();
    await pause(900);
    if (m) {
      await visible(p.locator(".cm-lineNumbers .cm-gutterElement").filter({ hasText: /^1$/ })).tap();
      await pause(750);
    }
  }

  let fork;
  assert(await step("review", async () => {
    await openFile();
    await p.evaluate(() => {
      window.holdList = new Promise(resolve => { window.publishList = resolve; });
      window.addEventListener("cowboy:pick-session", e => { window.picked = e.detail.id; });
    });
    if (m) await loc("[data-review-ask-review]").tap();
    else await loc("[data-review-delegate]").click();
    await until(() => e.log.some(q => q.tag === "fork" && q.source === source), "fork");
    fork = e.log.find(q => q.tag === "fork" && q.source === source).session;
    await p.waitForFunction(id => window.picked === id, fork);
    await pause(2700);
    assert(!e.log.some(q => q.tag === "prompt" && q.session === fork));
    await p.evaluate(() => window.publishList());
    await until(async () => (await N.cx("selection")).length, "review signal", 17000);
    const [v] = await N.cx("selection");
    assert.equal(v.failed, false);
    await until(async () => (await N.cx("snapshot")).length, "snapshot", 22000);
    await until(async () => (await N.sum(v.answer.child)).call?.state === "finished", "result", 25000);
    await pause(1200);
    await capture("reviewed");
    await shot("reviewed");
    const prompts = await N.cx("prompts");
    const targets = (prefix) => prompts.filter(x => x.text.startsWith(prefix)).map(x => x.s);
    assert.deepEqual(targets("Review this code for concrete defects"), [fork]);
    assert.deepEqual(targets("Review only "), [v.answer.child]);
    assert.equal((await N.cx("snapshot")).length, 1);
    return { source, fork, review: v.answer.child };
  }));

  assert(await step("explain", async () => {
    await at(source);
    await openFile();
    await loc("[data-review-explain]").click();
    const explanations = async () => (await N.cx("prompts"))
      .filter(x => x.text.startsWith("Explain this code")).map(x => x.s);
    await until(async () => (await explanations()).length, "explanation reached the worker", 18000);
    await N.over(fork);
    await capture("explained");
    await shot("explained");
    assert.deepEqual(await explanations(), [fork]);
    assert.equal(e.log.filter(q => q.tag === "fork").length, 1);
    return { source, fork };
  }));
};
