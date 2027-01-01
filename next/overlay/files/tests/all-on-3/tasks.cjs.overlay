module.exports = async ({ N, U, u, p, at, shot, signedIn, make, errors, m, OUT, e }) => {
  const { assert, pause, until } = U;
  const { step, capture, visible, btn, loc, key } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  await signedIn();
  p.setDefaultTimeout(16000);
  const s = await make("codex");
  await pause(700);
  const send = async (t) => {
    await u.type(t);
    assert(await u.press());
    await until(async () => (await N.ran(s)).includes(t), t, 16000);
    await N.over(s);
  };
  await send("hello-actions");
  await pause(1000);
  p.setDefaultTimeout(4800);
  const home = async () => {
    await p.goto("about:blank");
    await at(s);
    await u.ed().waitFor({ timeout: 13000 });
    await pause(1250);
  };
  if (!m) {
    await step("extensions", async () => {
      await capture("tools");
      const x = loc("[data-desktop-global-action=extensions]");
      if (await x.isVisible()) await x.click();
      else {
        await key("Escape");
        await key("Space");
        await key("x");
      }
      await pause(1400);
      await capture("extensions");
    });
    await step("fork", async () => {
      await home();
      await loc("[data-message-copy-role=assistant]").click();
      await pause(400);
      await key("Shift+b");
      await pause(900);
      await capture("selected");
      await btn(/^Fork(?! with| from)/).click();
      await pause(1300);
      await capture("fork");
      await until(() => e.log.some((r) => r.tag === "fork"), "fork", 8000);
      const q = e.log.find((r) => r.tag === "fork");
      assert(q.message || q.target?.before);
      return q;
    });
    await step("clear", async () => {
      await home();
      await btn(/^Clear conversation/i).click();
      await pause(550);
      await capture("clear");
      await visible(
        p.getByRole("dialog").getByRole("button", { name: /^Clear|^Start fresh/ }),
      ).click();
      await pause(1500);
      await capture("cleared");
      assert(e.log.some((x) => x.tag === "clear_conversation"));
    });
  } else {
    await step("draft", async () => {
      await u.type("draft-anew");
      await pause(600);
      await capture("prompt");
      await btn(/^send$|^choose delivery/i).click({ delay: 700 });
      await pause(700);
      await capture("picker");
      await loc("[data-delivery-command=save_draft]").click();
      await pause(850);
      await capture("draft");
      assert(
        (await N.api({ tag: "drafts", session: s })).items.some((x) => x.text === "draft-anew"),
      );
      await btn(/Expand drafts|^Drafts/i).click();
      await pause(600);
      await capture("drafts");
    });
    await step("review", async () => {
      await home();
      await btn("Open code").click();
      await pause(800);
      await capture("code");
      for (const name of ["History", "Worktrees", "Worktree files"]) {
        await step(name, async () => {
          await visible(
            p
              .getByRole("button", { name, exact: true })
              .or(p.getByRole("tab", { name, exact: true })),
          ).click();
          await pause(800);
          await capture(name);
        });
      }
      await btn(/^file$/).click();
      await pause(900);
      await capture("file");
      await loc("[data-review-delegate]").click();
      await pause(1400);
      await capture("review");
      await until(async () => (await N.cx("snapshot")).length, "snapshot", 21000);
      const [review] = await N.cx("selection");
      assert.equal(review.failed, false);
      await until(
        async () => (await N.sum(review.answer.child)).call?.state === "finished",
        "review finished",
        15000,
      );
      return review;
    });
  }
  await step("tasks", async () => {
    await home();
    await send("call codex hang child-two");
    await until(async () => (await N.cx("calls", s)).length, "child", 12000);
    await pause(3500);
    await capture("called");
    if (m) await btn(/^Background tasks|^running · From Codex/).click({ timeout: 13000 });
    else {
      await btn(/^New work tab/).click();
      await visible(
        p.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Tasks/ }),
      ).click();
    }
    await pause(900);
    await capture("tasks");
    const task = btn(/Task open · From Codex|^From Codex|running · From Codex/i);
    if (await task.isVisible()) await task.click();
    await pause(900);
    await capture("task");
  });
  if (m)
    await step("stop-call", async () => {
      await btn(/stop call|cancel call|^stop$/i).click();
      await pause(700);
      await capture("stop");
      const yes = visible(
        p.getByRole("dialog").getByRole("button", { name: /^Stop|^Cancel call/i }),
      );
      if (await yes.isVisible()) await yes.click();
      await pause(1900);
      await capture("stopped");
      await btn(/clear ended calls/i).click();
      await btn(/^Clear 1$/).click();
      await pause(950);
      await capture("cleared");
    });
};
