// Only a fresh disposable guest. Never confirm deletion of an unexpected set.
module.exports = async ({ N, U, u, p, at, shot, signedIn, make, errors, m, OUT, e }) => {
  const { assert, pause, until } = U;
  const { step, capture, visible, btn, loc, key, menus } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  await signedIn();
  p.setDefaultTimeout(16000);
  const s = await make("codex");
  await pause(650);
  await u.type("only-lifetime");
  assert(await u.press());
  await until(async () => (await N.ran(s)).includes("only-lifetime"), "first", 18000);
  await N.over(s);
  await pause(1000);
  p.setDefaultTimeout(5000);
  const drawer = async () => {
    if (m && (await btn(/^Open sessions$/).isVisible())) {
      await btn(/^Open sessions$/).tap();
      await pause(850);
    }
  };
  const row = async (name) => {
    if (m) {
      const b = btn(new RegExp("^row actions " + s + "$"));
      const item = visible(p.getByRole("menuitem", { name }));
      for (const method of ["tap", "keyboard", "click"]) {
        if (!(await b.isVisible())) await drawer();
        await pause(400);
        if (method === "keyboard") await b.press("Enter");
        else await b[method]();
        if (
          await item.waitFor({ timeout: 1000 }).then(
            () => true,
            () => false,
          )
        )
          break;
        await capture("no-menu-" + method);
      }
    } else {
      await loc('[data-desktop-item="' + s + '"]').focus();
      await key("s");
    }
    await visible(p.getByRole("menuitem", { name })).click();
    await pause(720);
  };
  const dismissed = async () => {
    const y = visible(p.getByRole("dialog").getByRole("button", { name: /^Hibernate/ }));
    if (await y.isVisible()) await y.click();
  };
  const sleep = async () => {
    await row(/^Hibernate/);
    await dismissed();
    await until(async () => (await N.sum(s)).worker?.state === "ended", "ended", 16000);
    await capture("ended");
  };
  const trash = async () => {
    await row(/^Move to Trash/);
    await capture("confirm");
    const yes = btn(/^Move to Trash|^Trash(?:$|\s+⌘)/i);
    if (await yes.isVisible()) await yes.click();
    await until(async () => (await N.sum(s)).trashed_ms, "trash", 9000);
    await pause(1000);
    if (m && !(await btn(/^Trash actions$/).isVisible())) await drawer();
    if (!m && !(await btn(/^Trash actions$/).isVisible())) {
      await btn(/^Navigator/).click();
      await pause(450);
      await visible(p.getByText("Trash", { exact: true })).click();
    }
    await capture("list");
    await btn(/^Trash actions$/).click();
    await pause(600);
    await capture("trash");
  };
  if (m) {
    await step("hibernate", sleep);
    if (await step("trash", trash))
      await step("restore", async () => {
        await btn(/^Undo history/).click();
        await pause(550);
        await capture("undo");
        await visible(
          p.locator("[data-undo-entry]").getByRole("button", { name: "Undo", exact: true }),
        ).click();
        await until(async () => !(await N.sum(s)).trashed_ms, "restored", 9000);
        await capture("restored");
        await key("Escape");
        await p.goto("about:blank");
        await at(s);
        await pause(1700);
      });
  }
  await step("prepare", async () => {
    if ((await N.sum(s)).worker?.state !== "ended") await sleep();
    await trash();
  });
  await step("empty", async () => {
    await btn(/^Empty Trash/).click();
    await pause(650);
    await capture("preview");
    assert(menus.preview.body.includes("1 sessions, 0 drafts, 0 pinned documents and 0 folders"));
    assert((await N.sum(s)).trashed_ms);
    await btn(/^Delete permanently/).click();
    await pause(1900);
    await capture("deleted");
    const list = await N.api({ tag: "list" });
    assert(!JSON.stringify(list).includes(s));
    assert(menus.deleted.body.includes("Trash emptied"));
    await assert.rejects(
      N.hist(s),
      /409 .*unavailable, inspect history before acting|404 .*unknown session/,
    );
    assert(e.paths.some((x) => x === "POST /v1/trash"));
    return e.paths.filter((x) => x.includes("trash")).slice(-8);
  });
};
