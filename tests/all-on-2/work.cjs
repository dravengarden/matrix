// Additional browser scenarios in a fresh disposable guest.
module.exports = async function work({ N, U, u, p, at, shot, signedIn, make, errors, m, OUT, e }) {
  const { pause, assert, until } = U;
  const { step, capture, visible, btn, loc, key, record } = require("./steps.cjs")({
    p,
    shot,
    e,
    errors,
    OUT,
  });
  await signedIn();
  p.setDefaultTimeout(15000);
  const s = await make("codex");
  p.setDefaultTimeout(4400);
  const text = (t) => visible(p.getByText(t, { exact: true }));
  const send = async (t) => {
    await u.type(t);
    assert(await u.press());
    await until(async () => (await N.ran(s)).includes(t), t, 18000);
  };
  const delivery = async (t, cmd) => {
    await u.type(t);
    await btn(m ? /choose delivery|enqueue message|^send$/i : /Choose delivery mode/).click();
    await loc("[data-delivery-command=" + cmd + "]").click();
    await pause(850);
  };
  await send("read-one");
  await N.over(s);
  await step("history", async () => {
    await at(s);
    await text("read-one").waitFor();
    await capture("history");
  });
  await step("format", async () => {
    if (m) {
      await btn(/^fullscreen editor$/i).click();
      await pause(550);
      await btn(/^Edit$/).click();
    }
    await pause(500);
    await capture("editor");
    await btn(/^Toggle bold/).click();
    await capture("bold");
    if (m) await btn(/^Undo/i).click();
    else await key("Control+z");
    await capture("undo");
    if (m) await key("Escape");
  });
  await step("device-draft", async () => {
    await at(s);
    await u.type("retained-local");
    await pause(900);
    await at(s);
    assert((await u.val()).includes("retained-local"));
    await u.clear();
  });
  await step("side", async () => {
    await u.type("side-one");
    await btn(/ask a side question|^side question/i).click();
    await pause(1500);
    await capture("side");
    await key("Escape");
  });
  await step("ask-call", async () => {
    await at(s);
    await u.clear();
    await send("call codex hang child-one");
    await until(async () => (await N.cx("calls", s)).length, "call registered", 14000);
    await pause(2400);
    await capture("called");
    await shot("called");
    if (m) await btn(/^Background tasks|^running · From Codex/).click({ timeout: 13000 });
    else {
      await btn(/^New work tab/).click();
      await visible(
        p.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Tasks/ }),
      ).click();
    }
    await pause(800);
    await capture("tasks");
  });
  await step("call-stop", async () => {
    await btn(/stop call|cancel call|^stop$/i).click();
    await pause(500);
    await capture("cancel");
    const yes = p.getByRole("dialog").getByRole("button", { name: /^Stop|^Cancel call/i });
    if (await yes.isVisible()) await yes.click();
    await pause(1500);
    await capture("cancelled");
    await btn(/clear ended calls/i).click();
    await btn(/^Clear 1$/).click();
    await pause(750);
    await capture("cleared");
  });
  await step("pause", async () => {
    await at(s);
    await u.clear();
    await send("hang queue-test");
    await pause(850);
    await delivery("second-queued", "pause");
    if (!m) await btn(/^Queue ·/).click();
    else if (await btn("Expand queued messages").isVisible())
      await btn("Expand queued messages").click();
    await pause(500);
    await capture("pause");
  });
  await step("front", async () => {
    if (!m) await btn(/^Return to Composer/).click();
    await delivery("first-queued", "front");
    if (!m) await btn(/^Queue ·/).click();
    await capture("front");
    return (await N.hist(s)).items.slice(-3).map((x) => [x.text, x.state.tag]);
  });
  const row = async (name) => {
    if (m) await btn(/^message actions$/i).click();
    await visible(p.getByRole("button", { name }).or(p.getByRole("menuitem", { name }))).click();
    await pause(600);
  };
  await step("move-down", async () => {
    if (m) {
      await btn(/^reorder$/i).click();
      await capture("reorder");
    }
    await btn(m ? /^Move down/i : /^Move up/i).click();
    await pause(500);
    await capture("down");
  });
  await step("edit", () => editQueued({ N, U, p, s, m, e, loc, btn, capture }));
  await step("remove", async () => {
    await row(/^Remove( message)?$/i);
    await capture("remove");
    await btn(/^Delete$|^Remove(?:$|\s+⌘)/).click();
    await pause(650);
    await capture("removed");
  });
  await step("clear-queue", async () => {
    if (m) {
      await btn("Queue actions").click();
      await p.getByRole("menuitem", { name: "Clear all" }).click();
    } else await btn(/^Clear queue/).click();
    await pause(400);
    await capture("clear");
    await btn(/^Remove(?:$|\s+⌘)|^Clear all(?:$|\s+⌘)/).click();
    await pause(600);
    await capture("empty");
  });
  await step("stop", async () => {
    await at(s);
    await btn(m ? /^cancel$/i : /^Stop current turn/).click();
    await pause(850);
    await capture("stop");
  });
  await step("tabs", async () => {
    await at(s);
    if (m) {
      await btn("Open code").click();
      await btn("More review actions").click();
      await capture("more-review");
      return;
    }
    await btn(/^New work tab/).click();
    await visible(p.locator("[role=option],[role^=menuitem]").filter({ hasText: /^Code/ })).click();
    for (const tab of ["changes", "history", "worktrees", "pulls", "files"]) {
      await step(tab, async () => {
        await pause(450);
        if (await btn("Show the Navigator").isVisible()) await btn("Show the Navigator").click();
        await loc("[data-review-navigator-tab=" + tab + "]").click();
        await pause(900);
        await capture(tab);
      });
    }
    await btn(/^file$/).click();
    await pause(600);
    await capture("file");
    await loc("[data-review-delegate]").click();
    await pause(1400);
    await capture("review");
    await until(async () => (await N.cx("selection")).length, "review request", 19000);
    const [result] = await N.cx("selection");
    assert.equal(result.failed, false);
    await until(async () => (await N.cx("snapshot")).length, "review snapshot", 20000);
    await until(
      async () => (await N.sum(result.answer.child)).call?.state === "finished",
      "review complete",
      19000,
    );
    await pause(1000);
    await capture("reviewed");
    return result;
  });
  if (!m)
    for (const [label, k] of [
      ["document", "Shift+l"],
      ["message-fork", "Shift+b"],
    ]) {
      await step(label, async () => {
        await at(s);
        const main = btn(/^Main conversation/);
        if (await main.isVisible()) await main.click();
        const msg = loc("[data-message-copy-role=assistant]");
        await msg.click();
        await pause(400);
        await capture("before-" + label);
        await key(k);
        await pause(800);
        await capture(label);
        if (label === "message-fork") {
          const fork = btn(/^Fork to new session/i);
          if (await fork.isVisible()) {
            await fork.click();
            await pause(1800);
            await capture("message-fork-done");
          }
        }
      });
    }
  await step("hotkeys", async () => {
    await at(s);
    if (m) {
      await btn(/^Open sessions/).click();
      await pause(500);
      await btn(/^Focus current session/).click();
      await capture("focus");
      return;
    }
    for (const [k, id] of [
      ["Control+/", "help"],
      ["Control+Shift+p", "palette"],
      ["Space", "leader"],
    ]) {
      await key(k);
      await pause(350);
      await capture(id);
      await key("Escape");
    }
    await btn(/^Layout:/).click();
    await capture("layout");
    await key("Escape");
    await btn(/^Zoom pane/).click();
    await pause(400);
    await capture("zoom");
  });
  console.log("TRACE", JSON.stringify((await N.ran(s)).map((x) => x.slice(0, 55))));
  record();
};

// Exercise the active pending buffer. The ordinary composer can remain mounted
// behind it, and Escape in normal mode closes the buffer without saving.
async function editQueued({ N, U, p, s, m, e, loc, btn, capture }) {
  const { until, pause, assert } = U;
  let edited, id;
  const start = e.log.length;
  if (m) {
    await loc("[data-pending-edit-target]").click();
    // Headless WebKit never raises the software keyboard on focus.
    await p.evaluate(() => {
      const v = visualViewport;
      Object.defineProperty(v, "height", { value: v.height - 300, configurable: true });
      v.dispatchEvent(new Event("resize"));
    });
  } else await btn(/^Edit message/i).click();
  const editor = loc(m
    ? "[data-mobile-pending-editor] textarea"
    : "[data-desktop-active-editor=true] [contenteditable=true]");
  const read = () => editor.evaluate((el) => el.value ?? el.textContent);
  try {
    await pause(600);
    await capture("edit");
    await editor.click();
    const original = await read();
    const source = (await N.hist(s)).items.find((x) => x.text === original);
    assert(source);
    id = source.prompt;
    edited = original + "-edited";
    if (m) await editor.fill(edited);
    else {
      await p.keyboard.press("Shift+a");
      await p.keyboard.insertText("-edited");
    }
    await pause(300);
    assert.equal(await read(), edited);
    await capture("editing");
    await btn(m ? /^Hide keyboard|^Collapse editor/ : /^Save changes to pending message/).click();
  } finally {
    if (m) await p.evaluate(() => {
      const v = visualViewport;
      delete v.height;
      v.dispatchEvent(new Event("resize"));
    });
  }
  await until(async () => {
    const saved = (await N.hist(s)).items.find((x) => x.prompt === id);
    const body = await p.locator("body").innerText();
    return saved?.text === edited && !(await editor.isVisible()) && body.includes(edited)
      && !/Unsaved|unconfirmed|Sending…/.test(body);
  }, "saved queue edit in service and page", 8000);
  const writes = e.log.slice(start).filter((q) => q.tag === "replace");
  assert.equal(writes.length, 1);
  assert.equal(writes[0].prompt, id);
  assert.equal(writes[0].text, edited);
  await capture("edited");
}
module.exports.editQueued = editQueued;
