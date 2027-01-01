import { test } from "bun:test";
import { renderToStaticMarkup } from "react-dom/server";
import { assertEquals } from "../../tools/test-assert.ts";
import { whenReady } from "./whenReady";

test("the first render after warming a reader uses the loaded module synchronously", async () => {
  let starts = 0;
  const Reader = whenReady<{ text: string }>(async () => {
    starts++;
    return ({ text }) => <p>{text}</p>;
  }, () => "loading");
  assertEquals(renderToStaticMarkup(<Reader text="cache" />), "loading");
  await Promise.all([Reader.start(), Reader.start()]);
  assertEquals(starts, 1);
  assertEquals(renderToStaticMarkup(<Reader text="cache" />), "<p>cache</p>");
});
