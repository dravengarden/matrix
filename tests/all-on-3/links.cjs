// Capture a real pin ID. A bare #pinned-docs fragment is not an address.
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
  await pause(750);
  await u.type("linked-evidence");
  assert(await u.press());
  await until(async () => (await N.ran(s)).includes("linked-evidence"), "reply", 20000);
  await N.over(s);
  await pause(1700);
  p.setDefaultTimeout(5100);
  const open = async () => {
    const message = loc("[data-message-copy-role=assistant]");
    if (m) await message.tap();
    else await message.click();
    await pause(650);
  };
  await step("pin-link", async () => {
    await open();
    if (m) await btn("Pin to Review Tab").tap();
    else await key("Shift+p");
    await pause(1650);
    await capture("pin");
    const id = await p.evaluate(() => {
      const a = [...document.querySelectorAll("*")].flatMap((el) =>
        [...el.attributes].map((x) => x.value),
      );
      return a.map((v) => v.match(/n-pin-[a-z0-9]+/)?.[0]).find(Boolean);
    });
    assert(id, "no visible pin ID");
    await p.goto("about:blank");
    await u.load("#pinned-docs/" + id);
    await pause(5000);
    await capture("pinned");
    return {
      id,
      url: p.url().split("#").at(1),
      pins: await p.locator("[data-mobile-pinned-doc],[data-pinned-review-id]").count(),
      reads: e.paths.filter((x) => x.includes("pins")).slice(-4),
    };
  });
  await step("draft-list", async () => {
    await p.goto("about:blank");
    await u.load();
    await pause(3800);
    await p.goto(e.url + "#drafts");
    await pause(1750);
    await capture("draft-list");
    return {
      url: p.url().split("#").at(1),
      workspace: await p.locator("[data-draft-workspace]").count(),
    };
  });
  await step("fork", async () => {
    await p.goto("about:blank");
    await at(s);
    await pause(2300);
    if (m) {
      await btn(/^Open sessions$/).tap();
      await pause(900);
      await btn(new RegExp("^row actions " + s + "$")).click();
    } else {
      await loc('[data-desktop-item="' + s + '"]').focus();
      await key("s");
    }
    await visible(p.getByRole("menuitem", { name: /^Replace or fork/ })).click();
    await pause(850);
    await btn(/^Fork(?! from| with)/).click();
    await until(() => e.log.some((x) => x.tag === "fork"), "fork", 7000);
    const child = e.log.find((x) => x.tag === "fork").session;
    await pause(2600);
    await capture("new-child");
    if (m) {
      if (await btn(/^Open sessions$/).isVisible()) await btn(/^Open sessions$/).tap();
      await pause(950);
      await btn(new RegExp("^row actions " + child + "$")).click();
    } else {
      await loc('[data-desktop-item="' + child + '"]').focus();
      await key("s");
    }
    await pause(400);
    await capture("child-actions");
    const action = loc("[data-session-menu-detach]");
    const from = e.paths.length;
    await action.click();
    await pause(1600);
    await capture("detached");
    const changed = e.paths.slice(from).filter((x) => x.includes("folder"));
    assert(changed.includes("POST /v1/folders"));
    return changed;
  });
};
