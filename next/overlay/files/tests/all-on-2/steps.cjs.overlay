const fs = require("node:fs");
module.exports = function steps({ p, shot, e, errors, OUT }) {
  const results = [],
    menus = {},
    samples = {},
    expected = [];
  const visible = (l) => l.filter({ visible: true }).first();
  const btn = (name) => visible(p.getByRole("button", { name }));
  const loc = (selector) => visible(p.locator(selector));
  const key = (k) => p.keyboard.press(k);
  p.setDefaultTimeout(3500);
  const record = () =>
    fs.writeFileSync(
      OUT + "/controls.json",
      JSON.stringify({ results, menus, samples, errors, http: e.bad, expected }, null, 2),
    );
  const capture = async (name) => {
    menus[name] = await p.evaluate(() => ({
      body: document.body.innerText.slice(-2300),
      buttons: Array.from(
        document.querySelectorAll(
          "button,[role=button],[role=tab],[role^=menuitem],[role=combobox],a,[data-delivery-command]",
        ),
      )
        .filter((el) => el.getClientRects().length > 0)
        .map((el) =>
          [
            el.getAttribute("aria-label") || el.title || el.innerText.slice(0, 90),
            el.disabled || el.getAttribute("aria-disabled") === "true" ? "disabled" : "",
            el.getAttribute("data-delivery-command"),
          ]
            .filter(Boolean)
            .join(" "),
        )
        .filter(Boolean),
    }));
    record();
  };
  const step = async (name, action) => {
    const row = { name, at: Date.now(), start: e.log.length, errorCount: errors.length };
    results.push(row);
    try {
      row.proof = await action();
      row.pass = true;
    } catch (error) {
      row.error = String(error).slice(0, 430);
      await shot("fail-" + name);
      await capture("fail-" + name);
      await key("Escape").catch(() => {});
    }
    row.ms = Date.now() - row.at;
    row.commands = e.log.slice(row.start).map((x) => x.tag);
    console.log("CONTROL", name, row.pass ? "PASS" : row.error.split("\n")[0]);
    record();
    return row.pass;
  };
  return { step, capture, visible, btn, loc, key, record, samples, menus, expected };
};
