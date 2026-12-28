module.exports = async ({ N, U, u, p, shot, signedIn, make, errors, OUT, e }) => {
  const { assert, pause, until } = U;
  const { step, capture, visible, btn, loc } = require("./steps.cjs")({ p, shot, e, errors, OUT });
  await signedIn();
  p.setDefaultTimeout(15000);
  const s = await make("codex");
  await pause(700);
  await u.type("call codex hang ongoing");
  assert(await u.press());
  await until(async () => (await N.cx("calls", s)).length, "call", 25000);
  await until(
    async () => (await N.cx("prompts")).some((x) => x.s !== s && x.text.includes("hang ongoing")),
    "child start",
    25000,
  );
  const child = (await N.cx("prompts")).find((x) => x.s !== s).s;
  p.setDefaultTimeout(4500);
  await step("open-task", async () => {
    const chip = btn(/^Background tasks|^running · From Codex/);
    await chip.waitFor({ timeout: 30000 });
    await pause(750);
    await capture("active");
    await chip.tap();
    await pause(1000);
    await capture("detail");
    const all = loc("[data-mobile-tasks-all]");
    if (await all.isVisible()) {
      await all.click();
      await pause(550);
    }
    await capture("all");
  });
  await step("branches", async () => {
    const b = loc("[data-mobile-activity-tab=branches]");
    if (!(await b.isVisible())) return "No branch relations in this session";
    await b.click();
    await pause(500);
    await capture("branches");
    await loc("[data-mobile-activity-tab=tasks]").click();
    await pause(750);
  });
  await step("stop", async () => {
    await loc('[data-task-tree-row] [aria-label^="From Codex"]').tap();
    await pause(950);
    await capture("info");
    await loc("[data-task-detail-stop]").click();
    await pause(600);
    await capture("confirm");
    await p
      .getByRole("button", { name: "Stop", exact: true })
      .filter({ visible: true })
      .last()
      .tap();
    await until(async () => (await N.ran(child)).includes("INTERRUPT"), "child stopped", 16000);
    await pause(2000);
    await capture("stopped");
    return await N.ran(child);
  });
  await step("clear", async () => {
    if (await loc("[data-mobile-tasks-all]").isVisible())
      await loc("[data-mobile-tasks-all]").click();
    await pause(950);
    await capture("ended");
    await btn(/^Clear ended calls/).click();
    await pause(500);
    await capture("clear");
    await btn(/^Clear 1/).click();
    await pause(950);
    await capture("cleared");
    return e.paths.filter((x) => x.includes("calls")).slice(-5);
  });
};
