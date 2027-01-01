module.exports = async function waiting({
  N,
  U,
  u,
  p,
  at,
  shot,
  signedIn,
  make,
  errors,
  m,
  OUT,
  e,
}) {
  const { pause, until, assert } = U;
  const { step, capture, visible, btn, loc, key } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  await signedIn();
  p.setDefaultTimeout(15000);
  const s = await make("codex");
  await pause(650);
  const send = async (t) => {
    await u.type(t);
    assert(await u.press());
    await until(async () => (await N.ran(s)).includes(t), t, 22000);
  };
  await send("hang check-delivery");
  await pause(1650);
  p.setDefaultTimeout(4600);
  const rows = async () => (await N.hist(s)).items.map((r) => r.text);
  const show = async () => {
    const button = btn(m ? /^Expand queued messages/ : /^Queue ·/);
    if (await button.isVisible()) await button.click();
    await pause(600);
  };
  if (!m)
    await step("follow", async () => {
      await btn(/^Stay here .*auto-follow/).click();
      await pause(650);
      await capture("paused");
      await btn(/^Jump to latest/).click();
      await pause(650);
      await btn(/^Stay here .*auto-follow/).waitFor();
    });
  await step("plan", async () => {
    await capture("before-plan");
    const b = btn(m ? /^Expand plan/i : /^Plan ·|^Expand plan/i);
    if ((await b.isVisible()) && (await b.isEnabled())) await b.click();
    await pause(750);
    await capture("plan");
    assert((await u.body()).includes("Check result"));
    if (!m && (await btn(/^Return to Composer/).isVisible()))
      await btn(/^Return to Composer/).click();
  });
  await step("waiting", async () => {
    await u.type("seed-steer");
    assert(await u.press());
    await pause(950);
    await show();
    await capture("waiting");
    return rows();
  });
  await step("edit", async () => {
    if (m) await btn(/^message actions$/i).click();
    await visible(
      p
        .getByRole("button", { name: /^Edit( message)?$/i })
        .or(p.getByRole("menuitem", { name: /^Edit( message)?$/i })),
    ).click();
    await pause(850);
    await capture("edit");
    if (m) {
      const editor = loc(
        "[data-mobile-pending-row] [contenteditable=true],[data-mobile-pending-editor] textarea",
      );
      if (await editor.isVisible()) await editor.focus();
      else await loc("[data-pending-edit-target]").tap();
      await pause(400);
      assert(
        await p.evaluate(
          () =>
            document.activeElement?.isContentEditable ||
            document.activeElement?.tagName === "TEXTAREA",
        ),
      );
      await key("Control+a");
      await p.keyboard.insertText("changed-one");
      await pause(950);
      await capture("typed");
      const collapse = btn(/^Collapse editor|^Collapse queued messages/i);
      if (await collapse.isVisible()) await collapse.tap();
      else await key("Control+s");
      await pause(550);
      await capture("closing");
      if (await btn(/^Save$/i).isVisible()) await btn(/^Save$/i).tap();
    } else {
      await key("i");
      await pause(400);
      await key("Control+a");
      await p.keyboard.insertText("changed-one");
      await pause(650);
      await capture("typed");
      await key("Control+s");
    }
    await pause(850);
    await capture("saved");
    await until(async () => (await rows()).includes("changed-one"), "edit saved", 3500);
    return rows();
  });
  await step("send-now", async () => {
    await p.goto("about:blank");
    await at(s);
    await pause(1200);
    await show();
    await capture("fresh");
    await btn(m ? /^send now/i : /^Steer \/ Deliver/i).click();
    await pause(950);
    await capture("immediate");
    const steer = loc('[data-delivery-command="steer"]');
    if ((await steer.isVisible()) && (await steer.isEnabled())) {
      await steer.click();
      await until(async () => (await N.cx("steers")).length === 1, "steer from queue", 6500);
      const sent = await N.cx("steers");
      await pause(650);
      await capture("sent");
      return sent;
    }
    const next = btn(/^Send now|^Interrupt and send/i);
    if ((await next.isVisible()) && (await p.getByRole("dialog").last().isVisible()))
      await next.click();
    await pause(2100);
    await capture("sent");
    return { turns: await N.ran(s), rows: await rows() };
  });

  if (m)
    await step("reorder", async () => {
      await p.goto("about:blank");
      await at(s);
      await pause(1650);
      for (const v of ["drag-one", "drag-two"]) {
        await u.type(v);
        assert(await u.press());
        await pause(850);
      }
      await show();
      await btn(/^reorder$/i).click();
      await pause(500);
      const handles = p
        .getByRole("button", { name: /^Drag to reorder/i })
        .filter({ visible: true });
      const count = await handles.count();
      const source = await handles.nth(count - 1).boundingBox(),
        to = await handles.nth(count - 2).boundingBox();
      assert(source && to);
      await p.mouse.move(source.x + source.width / 2, source.y + source.height / 2);
      await p.mouse.down();
      await pause(400);
      await p.mouse.move(to.x + to.width / 2, to.y - 12, { steps: 20 });
      await pause(450);
      await p.mouse.up();
      await pause(1200);
      await capture("reordered");
      // Transcript history keeps submission order. Reopen the queue to check delivery order.
      await p.goto("about:blank");
      await at(s);
      await pause(2200);
      await show();
      await capture("reopened");
      const texts = await p.locator("[data-pending-edit-target]").allInnerTexts();
      const ordered = texts.map((x) => x.trim());
      assert(
        ordered.includes("drag-two") && ordered.indexOf("drag-two") < ordered.indexOf("drag-one"),
      );
      return ordered;
    });
  const openSettings = async () => {
    await p.goto("about:blank");
    await at(s);
    await pause(2700);
    await btn(m ? /^options/i : /Open session run configuration/i).click();
    await pause(1350);
    await capture("pick-options");
  };
  const apply = async () => {
    await pause(650);
    for (let i = 0; i < 2; i++) {
      const a = btn(/^Apply|^Confirm/);
      if (await a.isVisible()) await a.click();
      await pause(700);
    }
    return e.log.filter((x) => x.tag === "set_option");
  };
  await step("effort", async () => {
    await openSettings();
    if (m) {
      await visible(p.getByText("Medium", { exact: true })).click();
      await pause(450);
      await capture("choices");
      await visible(p.getByText("High", { exact: true })).click();
    } else await loc('[data-config-choice][value="high"]').click();
    const q = await apply();
    await capture("effort-saved");
    return q;
  });
  if (m) {
    await step("mode", async () => {
      await openSettings();
      await visible(p.getByText("Full access", { exact: true })).click();
      await pause(650);
      await capture("modes");
      await visible(p.getByText("Workspace access", { exact: true })).click();
      const q = await apply();
      await capture("access-saved");
      return q;
    });
    for (const name of ["Info", "Page view", "Conversation"])
      await step(name, async () => {
        if (name !== "Conversation") {
          await p.goto("about:blank");
          await at(s);
        }
        await pause(2600);
        if (await btn(/^Open sessions$/).isVisible()) {
          await btn(/^Open sessions$/).tap();
          await pause(950);
        }
        const b = btn(new RegExp("^row actions " + s + "$"));
        await b.focus();
        await b.press("Enter");
        await pause(450);
        await capture("menu-" + name);
        await visible(p.getByRole("menuitem", { name })).click();
        await pause(850);
        await capture(name);
      });
  }
  await step("defaults", async () => {
    await p.goto("about:blank");
    await at(s);
    await pause(950);
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(800);
    }
    await btn(m ? /^Create$/i : /^New session \(/i).click();
    const form = p.getByRole("dialog", { name: "Create" });
    await form.getByRole("tab", { name: "Folder" }).click();
    await form.getByRole("textbox", { name: "Folder name" }).fill("Trial folder");
    await loc("[data-folder-defaults-toggle]").click();
    await pause(350);
    await loc("[data-default-field=language_servers]").click();
    await pause(400);
    await capture("server-choices");
    await loc("[data-default-value=off]").click();
    await pause(700);
    await capture("override");
    await form.getByRole("button", { name: /^Create folder/i }).click();
    await form.waitFor({ state: "hidden" });
    await pause(1000);
    await capture("folder");
    await pause(800);
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(850);
    }
    const folder = visible(p.getByText("Trial folder", { exact: true }));
    const expanded = () =>
      folder.evaluate((el) => el.closest("[aria-expanded]")?.getAttribute("aria-expanded"));
    const first = await expanded();
    await folder.click();
    await pause(600);
    await capture("collapsed");
    const second = await expanded();
    await folder.click();
    await pause(550);
    await capture("expanded");
    assert.notEqual(first, second);
    assert.equal(first, await expanded());
    return e.paths.filter((x) => x.includes("folder")).slice(-8);
  });
};
