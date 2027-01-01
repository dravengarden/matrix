// The service indexes the synthetic history at boot. No browser cache is warm.
module.exports = async ({ N, U: { assert }, p, oid, e, OUT }) => {
  const sample = {};
  const measure = async (name, run) => {
    const t = performance.now();
    const result = await run();
    (sample[name] ??= []).push(Math.round((performance.now() - t) * 10) / 10);
    return result;
  };
  await N.ctl("offline");
  for (let i = 0; i < 50; i++) {
    await N.api({
      tag: "create",
      session: "n-load-" + i,
      provider: "codex",
      project: "demo",
      operation: oid(),
    });
  }
  await N.ctl("scale");
  const session = "n-load-49";
  const memory = await N.ctl("memory");
  await measure("firstPage", async () => {
    await p.goto(e.url + "?session=" + session);
    await p.waitForFunction(
      () =>
        window.matrixNewAccess === "ready" &&
        document.body.innerText.includes("Benchmark n-load-49"),
      null,
      { timeout: 60000 },
    );
  }).catch(async (x) =>
    console.log("LOAD ERROR", String(x), (await p.locator("body").innerText()).slice(0, 300)),
  );
  await p.screenshot({ path: OUT + "/load.png" });
  for (let pass = 0; pass < 5; pass++) {
    const list = await measure("list", () => N.api({ tag: "list" }));
    assert.equal(list.sessions.length, 50);
    await measure("open", async () => {
      const [history, tail] = await Promise.all([
        N.api({ tag: "history", session }),
        N.api({ session, limit: 128 }, "/v1/transcript"),
      ]);
      assert.equal(history.summary.session, session);
      assert.equal(tail.last, 400);
    });
    // No full-text endpoint. Measure an exact client search over every page.
    await measure("search", async () => {
      let matches = 0,
        total = 0;
      for (const { session: id } of list.sessions) {
        let after = 0;
        for (;;) {
          const page = await N.api({ session: id, after, limit: 128 }, "/v1/transcript");
          assert(page.events.length > 0);
          total += page.events.length;
          for (const row of page.events)
            if (row.frame.includes("Benchmark n-load-49 event 200.")) matches++;
          after = page.events.at(-1).position;
          if (after === page.last) break;
        }
      }
      assert.equal(total, 20000);
      assert.equal(matches, 1);
    });
  }
  const summary = { sample, memory, after: await N.ctl("memory") };
  console.log("SCALE", JSON.stringify(summary));
  require("node:fs").writeFileSync(OUT + "/scale.json", JSON.stringify(summary));
  assert(sample.firstPage);
};
