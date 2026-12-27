import { type Attachment, buildContentBlocks, formatAttachmentToken } from "./attachments";
import { expect, test } from "bun:test";
import { inlineDraftFiles, offeredControls, sendGuidance, readGuidance } from "./joinedOffers";
import { projectConfigOptions } from "./configOptionProjection";

const offers = { next_options: true, next_uploads: true, next_steer_prompt: "running" };
const options = projectConfigOptions(["model", "effort", "thought_level", "reasoning_effort", "mode"].map(id => ({
  id, name: id, currentValue: "one", options: [{ value: "two", name: "Two" }],
})));

test("joined controls follow each session offer independently", () => {
  const none = { mode: undefined, options: [], attach: false, prompt: undefined };
  expect(offeredControls("legacy", offers, options)).toEqual(none);
  expect(offeredControls("n-demo", {}, options)).toEqual(none);
  expect(offeredControls("n-demo", { next_uploads: true }, options)).toEqual({ ...none, attach: true });
  expect(offeredControls("n-demo", { next_steer_prompt: "running" }, options)).toEqual({ ...none, prompt: "running" });
  expect(offeredControls("n-demo", { next_options: true }, options)).toEqual({ ...none, options: options.slice(0, 4) });
  expect(offeredControls("n-demo", { next_mode: true }, options)).toEqual({ ...none, mode: options[4] });
});

test("Steer pins the prompt and saves text before the only write, even if its answer is lost", async () => {
  const calls: string[][] = [];
  const intent = { session: "n-demo", prompt: "running", text: "more", operation: "unique" };
  const storage = new Map<string, string>();
  const tab = {
    getItem: (key: string) => storage.get(key) ?? null,
    setItem: (key: string, value: string) => { storage.set(key, value); },
  };
  let before;
  const send = async (...args: string[]): Promise<never> => {
    calls.push(args);
    before = readGuidance(tab, intent.session);
    throw new Error("lost");
  };
  expect(await sendGuidance(tab, intent, "different", send)).toBeNull();
  expect(calls).toHaveLength(0);
  expect((await sendGuidance(tab, intent, intent.prompt, send))?.state).toBe("unclear");
  expect(readGuidance(tab, intent.session)).toMatchObject({ ...intent, state: "unclear" });
  expect(readGuidance(tab, "n-other")).toBeNull();
  expect(await sendGuidance(tab, intent, intent.prompt, send)).toBeNull();
  expect(before).toMatchObject(intent);
  expect(calls).toEqual([["n-demo", "running", "more", "unique"]]);
});

test("no guidance write without a saved receipt or for a slash command", async () => {
  const intent = { session: "n-demo", prompt: "running", text: "update", operation: "op" };
  let writes = 0;
  const tab = {
    getItem: () => null,
    setItem: () => { throw new Error("full"); },
  };
  const send = async () => {
    writes++;
    return { state: "waiting" };
  };
  expect(await sendGuidance(tab, { ...intent, text: " /stop" }, intent.prompt, send)).toBeNull();
  await expect(sendGuidance(tab, intent, intent.prompt, send)).rejects.toThrow("full");
  expect(writes).toBe(0);
});

test("joined file picks keep the resource without creating an image slot", () => {
  const file: Attachment = {
    id: "doc", name: "example.txt", mimeType: "text/plain", isImage: false,
    block: { type: "resource", resource: { uri: "attachment:///example.txt", text: "body" } },
  };
  const image: Attachment = {
    id: "pic", name: "example.png", mimeType: "image/png", isImage: true,
    block: { type: "image", mimeType: "image/png", data: "AQ==" },
  };
  const picked = [file, image];
  expect(inlineDraftFiles("legacy", picked)).toEqual(picked);
  expect(inlineDraftFiles("n-example", [file])).toEqual([]);
  const inline = inlineDraftFiles("n-example", picked);
  expect(inline).toEqual([image]);
  const text = inline.map((item) => formatAttachmentToken(item.name, item.id)).join("");
  expect(buildContentBlocks(text, picked)).toEqual([image.block, file.block]);
});
