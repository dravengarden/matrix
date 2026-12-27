import { expect, test } from "bun:test";
import { command } from "./api.ts";

test("the public page offers the configured provider without the fixture", async () => {
  const html = await Bun.file(import.meta.dir + "/index.html").text();
  expect(html).not.toContain("fixture");
  expect(html).toContain('<select id="source"');
  expect(html).toContain('<option value="codex">Codex</option>');
  expect(html).toContain('src="/app.js"');
  expect(html).toContain('href="/app.css"');
});

test("the proxy receives same-origin commands and no credential from the page", async () => {
  await command({ tag: "list" }, async (url, init) => {
    expect(url).toBe("/v1/commands");
    expect(init.credentials).toBe("same-origin");
    expect(init.mode).toBe("same-origin");
    expect(new Headers(init.headers).has("authorization")).toBe(false);
    return Response.json({ tag: "listing", sessions: [] });
  });
});
