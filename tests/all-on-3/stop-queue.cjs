// stopq in the installed-provider guest. Enable schedule_draft in this fixture.
module.exports = async ({ N, U, u, p, c, m, e, oid, at, signedIn, make, step, checkAll }) => {
  const { assert, until, pause } = U;
  for (const kind of ["codex", "antigravity"]) await step(kind, async () => {
    if (kind === "antigravity") await signedIn();
    const s = await make(kind);
    const ran = () => kind === "codex" ? N.ran(s) : N.prompts(s);
    const seen = text => until(async () => (await ran()).includes(text), text, 60000);
    const idle = () => until(async () => (await N.sum(s)).activity === "idle", "idle", 30000);
    const queued = n => until(async () => (await N.sum(s)).queued === n, "queued " + n, 15000);
    const post = (tag, fields) => N.retry({ session: s, operation: oid(), tag, ...fields });
    const stop = async ui => {
      const target = (await N.hist(s)).items.find(i => i.state.tag === "running").prompt;
      const before = e.log.length;
      await ui.btn(m ? /^cancel$/i : /^Stop/i).click();
      const yes = ui.p.getByRole("dialog").getByRole("button", { name: /^Stop/ });
      if (await yes.waitFor({ timeout: 2000 }).then(() => true, () => false)) await yes.click();
      await until(() => e.log.slice(before).some(r => r.tag === "stop"), "stop");
      await idle();
      assert.deepEqual(e.log.slice(before).filter(r => r.tag === "stop").map(r => [r.session, r.prompt]), [[s, target]]);
    };
    const resume = async () => {
      await at(s);
      if (m) {
        await u.btn(/^Options/i).click();
        const expand = u.btn(/^Expand queue and view/);
        await pause(900);
        await expand.scrollIntoViewIfNeeded();
        await expand.tap();
        await u.btn(/^Collapse queue and view/).waitFor();
        await pause(500);
        const row = p.getByText("Pause queue", { exact: true }).filter({ visible: true }).last().locator("../..");
        const toggle = row.locator("input[type=checkbox]");
        await toggle.waitFor();
        assert(await toggle.isChecked(), "queue shown paused");
        await toggle.scrollIntoViewIfNeeded();
        await toggle.tap();
      } else {
        const queue = u.btn(/^Queue · automatic drain paused/);
        await queue.waitFor();
        if (await queue.getAttribute("aria-expanded") !== "true") await queue.click();
        await until(async () => (await queue.getAttribute("aria-expanded")) === "true", "queue expanded");
        await u.btn(/^Resume drain$/).click();
      }
    };
    await u.type("say one");
    await u.press(6000);
    await seen("say one");
    await N.over(s);
    await u.type("hang two");
    await u.press(6000);
    await seen("hang two");
    await pause(1000);
    await u.type("say waits");
    await u.press();
    await queued(1);
    await N.say(s, "say next");
    await queued(2);
    await stop(u);
    await seen("say next");
    await N.over(s);
    console.log("STOPQ", kind, "FIFO", await ran());

    await N.say(s, "hang paused");
    await seen("hang paused");
    await post("pause", { paused: true });
    await N.say(s, "say paused");
    await N.retry({ session: s, operation: oid(), text: "say timer",
      schedule: { delivery: "back", fire_at_ms: Date.now() + 1100 } }, "/v1/drafts/time");
    await queued(2);
    const other = new U.Ui(await c.newPage(), m, e);
    await other.load("?session=" + s);
    await other.ready();
    await stop(other);
    await other.p.close();
    await pause(1500);
    assert((await N.sum(s)).paused);
    assert(!(await ran()).includes("say paused"));
    await resume();
    await seen("say timer");
    await N.over(s);
    console.log("STOPQ", kind, "second tab, pause and timer", await ran());

    await at(s);
    const ask = kind === "codex" ? "ask single" : "question colour";
    await N.say(s, ask);
    await seen(ask);
    await u.card().waitFor({ timeout: 15000 });
    await until(async () => (await N.sum(s)).approvals === 1, "approval");
    await N.say(s, "say after");
    await stop(u);
    await seen("say after");
    await N.over(s);
    assert.equal((await N.sum(s)).approvals, 0);
    console.log("STOPQ", kind, "question", await ran());

    // Exact pre-update request without turn_only. Reopening must send nothing.
    await N.say(s, "hang old");
    await seen("hang old");
    const prompt = (await N.last(s)).prompt;
    await N.say(s, "say old");
    await post("stop", { prompt });
    await idle();
    await at(s);
    await queued(1);
    assert(!(await ran()).includes("say old"));
    await resume();
    await seen("say old");
    await N.over(s);
    await pause(1000);
    const all = await ran();
    assert.deepEqual(all.filter(t => t !== "CANCEL" && t !== "INTERRUPT"), ["say one", "hang two", "say waits", "say next",
      "hang paused", "say paused", "say timer", ask, "say after", "hang old", "say old"]);
    const cancels = kind === "codex" ? await N.cx("interrupts", s) : all.filter(t => t === "CANCEL");
    assert.equal(cancels.length, 4);
    if (kind === "codex") assert(cancels.every(t => t.actual === t.expected));
    console.log("STOPQ", kind, "old queue released, all once", all);

    // A child finishes while its parent is still busy. The parent's turn
    // cancellation must neither discard nor duplicate the result.
    await at(s);
    const prior = (await N.cx("prompts")).filter(r => r.text === "slow-source").length;
    await N.say(s, "call codex slow-source");
    await N.over(s);
    await N.say(s, "hang parent");
    await seen("hang parent");
    await until(async () => (await N.cx("prompts")).filter(r => r.text === "slow-source").length > prior, "child", 45000);
    await until(async () => (await N.ctl("calls-state")).calls.some(row => row[1] === "finished" && row[2] === "owed"), "result waiting", 45000);
    const notices = async () => (await ran()).filter(t => /Call c-/.test(t));
    assert.equal((await notices()).length, 0);
    await stop(u);
    await until(async () => (await notices()).length, "notice", 30000);
    await N.over(s);
    await pause(1500);
    assert.equal((await notices()).length, 1);
    console.log("STOPQ", kind, "one result");
  });
  checkAll("stopq");
};
