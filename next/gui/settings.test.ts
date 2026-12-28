import { expect, test } from "bun:test";
import { settingsOffers } from "./settings.ts";
import { decodeSettingsSnapshot, Refusal } from "../crates/service/account/contract.generated.ts";

test("settings require explicit offers and usage only carries counters", () => {
  expect(settingsOffers({ settings_usage: 1 })).toEqual({});
  expect(settingsOffers({ settings_usage: true })).toEqual({ settings_usage: true });
  const turn = { total: 25, input: 20, output: 5, read_ms: 12 };
  const data = { usage: [{ label: "demo", turn }] };
  expect(decodeSettingsSnapshot(data)).not.toBeInstanceOf(Refusal);
  expect(decodeSettingsSnapshot({ usage: [{ label: "demo", turn: { ...turn, raw: "private" } }] })).toBeInstanceOf(Refusal);
});
