/** Trusted pointer/keyboard and geometry acceptance for the Desktop Conversation dock.
 * Uses the real App theme and an isolated synthetic transcript/DevTools context.
 * Usage: bun tools/cdp-pane-control-dock-conformance.ts [endpoint] [light|dark] [out]
 */
import { openFixturePage } from "./cdp-fixture.ts";
import { mkdir, writeFile } from "node:fs/promises";
import assert from "node:assert/strict";
const [endpoint = "http://127.0.0.1:9222", theme = "light", out = "/tmp/cowboy-pane-dock"] =
  process.argv.slice(2);
if (theme !== "light" && theme !== "dark") throw new Error("expected light or dark");
await mkdir(out, { recursive: true });
const id = "dock-session";
const events = [];
for (let i = 1; i <= 40; i++) {
  events.push({
    session_id: id,
    seq: (i - 1) * 3 + 1,
    kind: "update",
    update: {
      sessionUpdate: i % 2 ? "user_message_chunk" : "agent_message_chunk",
      content: {
        type: "text",
        text:
          "Message ordinal " +
          i +
          " unique-" +
          i +
          "\n\n" +
          "A bounded fixture paragraph. ".repeat(28),
      },
    },
  });
  if (i % 2 === 0)
    events.push({
      session_id: id,
      seq: (i - 1) * 3 + 2,
      kind: "turn_end",
      stop_reason: "end_turn",
    });
}
const data = {
  bootstraps: { [id]: [{ type: "snapshot", session_id: id, events, reached_start: true }] },
};
const page = await openFixturePage(
  endpoint,
  "desktop-perf",
  (token) => `<!doctype html><script>
localStorage.setItem("cowboy:theme-system-default-v1", "1");
localStorage.setItem("cowboy-theme-mode", "${theme}");
globalThis.CowboyDeviceProof={proof:async()=>"fixture",resetChallenge(){},install(){}};
</script><script type="module">
let result;
try { const {runDesktopPerfFixture}=await import("/fixture.js"); result={ok:true,tests:await runDesktopPerfFixture()}; }
catch(e){result={ok:false,error:String(e.stack||e)};}
await fetch("/report/${token}",{method:"POST",body:JSON.stringify(result)});
</script>`,
  {
    "/perf-data.json": {
      type: "application/json",
      body: new TextEncoder().encode(JSON.stringify(data)),
    },
  },
);
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function until(expression: string, label: string, ms = 8000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    if (await page.evaluate<boolean>(`Boolean(${expression})`)) return;
    await sleep(50);
  }
  console.log(
    "debug",
    label,
    await page.evaluate(
      `({session:${scroller}?.dataset.transcriptSession,trigger:${trigger}?.textContent,root:${reader}?.outerHTML.slice(0,300),active:document.activeElement?.outerHTML.slice(0,300),regions:Array.from(document.querySelectorAll('[data-desktop-transcript-scroller]')).map(e=>e.dataset.transcriptSession),rows:Array.from(document.querySelectorAll('[data-desktop-session-row]')).filter(e=>e.dataset.desktopCurrent==="true").map(e=>e.dataset.desktopItem),scrollTop:${scroller}?.scrollTop,scrollHeight:${scroller}?.scrollHeight,activeRect:document.activeElement?.getBoundingClientRect()?.toJSON(),scrollerRect:${scroller}?.getBoundingClientRect()?.toJSON(),fetches:Object.fromEntries(cowboyPerfFetches)})`,
    ),
  );
  await shot("failed-" + label.replace(/[^a-z]/gi, "-"));
  throw new Error("Timeout: " + label);
}
const q = (selector: string) => `document.querySelector(${JSON.stringify(selector)})`;
const reader = q("[data-ui-conversation-reader]");
const scroller = q("[data-desktop-transcript-scroller]");
const bar = q("[data-ui-pane-control-dock-main]");
const trigger = q("[data-message-jump-trigger]");
const pop = q("[data-message-jump-popover]");
const input = q("[data-message-jump-popover] input");
const follow = q("[data-cockpit-follow]");
async function click(selector: string) {
  const pos = await page.evaluate<{ x: number; y: number } | null>(
    `(()=>{const e=${q(selector)};if(!e)return null;e.scrollIntoView({block:"nearest",inline:"nearest"});const r=e.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2};})()`,
  );
  assert(pos, selector);
  for (const type of ["mousePressed", "mouseReleased"])
    await page.send("Input.dispatchMouseEvent", { type, ...pos, button: "left", clickCount: 1 });
}
async function key(key: string, code: string, virtual: number, modifiers = 0, text?: string) {
  const base = {
    key,
    code,
    windowsVirtualKeyCode: virtual,
    nativeVirtualKeyCode: virtual,
    modifiers,
  };
  await page.send("Input.dispatchKeyEvent", {
    type: text ? "keyDown" : "rawKeyDown",
    ...base,
    ...(text ? { text } : {}),
  });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...base });
  await sleep(70);
}
const geom = () =>
  page.evaluate<number[][]>(
    `[...[${scroller},${bar}],...${bar}.querySelectorAll("button")].map(e=>{const r=e.getBoundingClientRect();return [r.left+(e.tagName==="BUTTON"?${bar}.scrollLeft:0),r.top,r.width,r.height]})`,
  );
async function shot(name: string) {
  const s = await page.send("Page.captureScreenshot", { format: "png" });
  await writeFile(out + "/" + theme + "-" + name + ".png", Buffer.from(s.data, "base64"));
}
function eqGeometry(before: number[][], after: number[][], label: string) {
  assert.equal(before.length, after.length, label);
  for (let i = 0; i < before.length; i++)
    for (let j = 0; j < 4; j++)
      assert(
        Math.abs(before[i]![j]! - after[i]![j]!) <= 0.25,
        `${label}: slot ${i} component ${j}: ${before[i]![j]} -> ${after[i]![j]}`,
      );
}
async function status(status: string, relation = false) {
  await page.evaluate(
    `(()=>{const sessions=cowboyPerf.sessions.map(s=>s.id===${JSON.stringify(id)}?{...s,status:${JSON.stringify(status)},forked_from:${relation ? '"perf-001"' : "undefined"}}:s);WebSocket.current.publish({type:"sessions",sessions});return true;})()`,
  );
}
try {
  const mounted = await page.report;
  assert(mounted?.ok, JSON.stringify(mounted));
  await page.evaluate(
    `document.querySelector('[data-desktop-session-row][data-desktop-item="dock-session"]').click()`,
  );
  await until(
    `${scroller}?.dataset.transcriptSession==="dock-session" && ${trigger}?.textContent.includes("40")`,
    "loaded session",
  );
  await page.evaluate(`${reader}.focus({preventScroll:true})`);
  await sleep(250);
  assert.equal(await page.evaluate(`${bar}.querySelectorAll("button").length`), 12);
  assert.equal(
    await page.evaluate(
      `document.querySelectorAll("[data-ui-pane-control-dock-contextual]").length`,
    ),
    0,
  );
  const before = await geom();
  await click("[data-cockpit-follow] button");
  await until(`${follow}?.dataset.uiFollowState==="held"`, "hold");
  eqGeometry(before, await geom(), "F -> G and badge slot");
  await click("[data-message-jump-trigger]");
  await until(`${pop} && document.activeElement===${input}`, "popover opens and focuses search");
  eqGeometry(before, await geom(), "popover opens");
  await shot("popover");
  // j/k are navigation while the field is empty. Each move selects a real row.
  const prev = await page.evaluate<string>(`${input}.getAttribute("aria-activedescendant")`);
  await key("k", "KeyK", 75, 0, "k");
  const next = await page.evaluate<string>(`${input}.getAttribute("aria-activedescendant")`);
  assert.notEqual(next, prev, "k moves highlight");
  await page.send("Input.insertText", { text: "unique-3" });
  await until(
    `${pop}.querySelectorAll("[role=option]").length>0 && ${input}.value==="unique-3"`,
    "text filter",
  );
  assert(
    (
      await page.evaluate<string[]>(
        `Array.from(${pop}.querySelectorAll("[role=option]")).map(e=>e.textContent)`,
      )
    ).every((t) => t.includes("unique-3")),
  );
  await key("Escape", "Escape", 27);
  await until(`!${pop} && document.activeElement===${trigger}`, "Esc returns focus");
  eqGeometry(before, await geom(), "Esc dismisses");
  await key("Enter", "Enter", 13);
  await until(`${pop} && document.activeElement===${input}`, "keyboard trigger");
  await page.send("Input.insertText", { text: "3" });
  await until(
    `${pop}.querySelectorAll("[role=option]").length===1 && ${pop}.querySelector("[role=option]").dataset.messageJumpEntry==="7"`,
    "numeric #3",
  );
  await key("Enter", "Enter", 13);
  await until(
    `!${pop} && document.activeElement?.dataset.key==="7" && ${trigger}.textContent.includes("3/40")`,
    "jump sets #3 message cursor",
  );
  await until(
    `(()=>{const a=document.activeElement.getBoundingClientRect(),b=${scroller}.getBoundingClientRect();return a.bottom>b.top&&a.top<b.bottom;})()`,
    "target visible",
    3500,
  );
  await sleep(200);
  eqGeometry(before, await geom(), "jump cursor does not reflow");
  const disabled = await page.evaluate<boolean[]>(
    `Array.from(${bar}.querySelectorAll("button")).slice(1,7).map(b=>b.disabled)`,
  );
  assert.deepEqual(
    disabled,
    [false, false, true, false, true, false],
    "a user text message cannot fork or open resources",
  );
  const fork = await page.evaluate<{ x: number; y: number }>(
    `(()=>{const r=${bar}.querySelectorAll("button")[3].getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()`,
  );
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...fork });
  await until(
    `Array.from(document.querySelectorAll('[role=tooltip]')).some(e=>e.textContent.includes('Fork from this message · B'))`,
    "disabled-in-place action has a rich hover hint",
  );
  await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: 10, y: 10 });
  eqGeometry(before, await geom(), "hover hint does not reflow");
  await shot("jumped");
  await key("Escape", "Escape", 27);
  await until(
    `${trigger}.textContent.includes("—") && [...${bar}.querySelectorAll("button")].slice(1,7).every(b=>b.disabled)`,
    "Esc clears cursor and keeps slots",
  );
  eqGeometry(before, await geom(), "cursor dismissed");
  // Real outside click closes without stealing the target focus.
  await click("[data-message-jump-trigger]");
  await until(pop, "reopen");
  await click("[data-cockpit-follow] button");
  await until(`!${pop}`, "outside click dismisses");
  // V uses the single dock button, not the old top-bar pair.
  await page.evaluate(`${reader}.focus({preventScroll:true})`);
  await key("V", "KeyV", 86, 8);
  await until(q('[data-desktop-conversation-projection="explore"]'), "V to Explore");
  await click("[data-message-jump-trigger]");
  await until(`${pop} && document.activeElement===${input}`, "Explore jump opens");
  await page.send("Input.insertText", { text: "21" });
  await key("Enter", "Enter", 13);
  await until(
    `!${pop} && document.activeElement?.dataset.key==="61" && ${trigger}.textContent.includes("21/40")`,
    "Explore jumps across loaded pages",
  );
  await key("V", "KeyV", 86, 8);
  await until(q('[data-desktop-conversation-projection="history"]'), "V to History");
  // Existing stage leader continues to target the selected session.
  await status("busy", true);
  await until(`!${q("[data-desktop-branch-switcher] button")}.disabled`, "enabled lineage slot");
  await page.evaluate(`${reader}.focus({preventScroll:true})`);
  await key(" ", "Space", 32, 0, " ");
  await key("s", "KeyS", 83, 0, "s");
  await key("b", "KeyB", 66, 0, "b");
  await until(
    `Array.from(document.querySelectorAll('[role=dialog]')).some(e=>/Branches|Lineage/i.test(e.textContent))`,
    "leader SB opens lineage",
  );
  await key("Escape", "Escape", 27);
  await until(`!document.querySelector('[role=dialog]')`, "lineage closes");
  const beforeSleep = await geom();
  await status("exited");
  await until(q("[data-desktop-asleep-indicator]"), "quiet asleep");
  eqGeometry(beforeSleep, await geom(), "Asleep indicator mounts without layout shift");
  assert(
    !(await page.evaluate<boolean>(`Boolean(${q("[data-desktop-session-status-bar]")})`)),
    "no exited footer",
  );
  await shot("asleep");
  for (const state of ["interrupted", "crashed"]) {
    await status(state);
    const footer = q(`[data-desktop-session-status-bar="${state}"]`);
    await until(footer, state + " footer");
    const result = await page.evaluate<{
      dockBottom: number;
      dockTop: number;
      footerBottom: number;
      viewportBottom: number;
      inside: boolean;
      separate: boolean;
    }>(
      `(()=>{const v=${q("[data-desktop-transcript-viewport]")},b=${bar}.getBoundingClientRect(),f=${footer}.getBoundingClientRect();return {dockBottom:b.bottom,dockTop:b.top,footerBottom:f.bottom,viewportBottom:v.getBoundingClientRect().bottom,inside:v.contains(${bar}),separate:!v.contains(${footer})}})()`,
    );
    assert(
      result.inside &&
        result.separate &&
        result.footerBottom <= result.dockTop &&
        result.dockBottom <= result.viewportBottom,
      JSON.stringify(result),
    );
    console.log(theme, state, result);
    await shot(state);
  }
  console.log(
    JSON.stringify({
      ok: true,
      theme,
      tests: [
        "12 stable slots",
        "F/G",
        "popup reflow",
        "j/k",
        "text filter",
        "numeric jump",
        "cursor focus/Esc",
        "outside click",
        "V both ways",
        "Explore cross-page jump",
        "leader SB",
        "Asleep/no overlap",
      ],
    }),
  );
} finally {
  await page.close();
}
