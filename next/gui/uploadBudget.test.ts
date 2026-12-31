import { test, expect } from "bun:test";
import { prepare } from "./uploads.ts";

test("an old single-frame image above eight MiB survives the upload boundary", async () => {
  const image = (bytes: number) => ({type:"image", mimeType:"image/png", data:Buffer.alloc(bytes, 42).toString("base64")});
  const large = image(9 * 1024 * 1024 + 1);
  const frame = JSON.stringify({type:"prompt",session_id:"n-a",text:"x",content:[large]});
  expect(Buffer.byteLength(frame)).toBeLessThan(16 * 1024 * 1024);
  const [file] = await prepare([large],"x");
  expect(file?.bytes.byteLength).toBe(9 * 1024 * 1024 + 1);
  const repeated = image(6 * 1024 * 1024);
  await expect(prepare([repeated,repeated],"x")).rejects.toThrow();
});
