import { expect, test } from "bun:test";
import { record } from "../crates/service/contract.generated.ts";
import { contextProviders } from "./contextDisplay.ts";

const display = (publisher: string) => ({ version: "1.2.3", publisher, schema: 1, display: { name: publisher } });
const choice = { settings_quota: true, compact: true,
  context_display: display("one"), context_display_antigravity: display("two") };
const seen = (value: unknown) => contextProviders(value).map((entry) => {
  const manifest = record(entry) ? entry["manifest"] : undefined;
  const host = record(manifest) ? manifest["host"] : undefined;
  return [record(entry) && entry["provider_id"], record(manifest) && manifest["publisher"],
    record(host) && host["conversation_compaction"]];
});

test("the meter and Compact are offered for each provider with its own package", () => {
  const compact = { aliases: ["compact"], fallback_command: "compact" };
  expect(seen(choice)).toEqual([["codex", "one", compact], ["antigravity", "two", compact]]);
  expect(seen({ ...choice, context_display: undefined })).toEqual([["antigravity", "two", compact]]);
  expect(seen({ ...choice, context_display_antigravity: undefined })).toEqual([["codex", "one", compact]]);
  expect(seen({ ...choice, compact: false })).toEqual([]);
});
