import { expect, test } from "bun:test";
import { rememberPlace, takePlace } from "./freshSignInReturn";

test("a place of a change is given back once, for ten minutes", () => {
  const kept = new Map<string, string>();
  const storage = {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => void kept.set(key, value),
    removeItem: (key: string) => void kept.delete(key),
  };
  rememberPlace({ place: "extensions", of: "fixture" }, storage, 1000);
  expect(takePlace(storage, 2000)).toEqual({ place: "extensions", of: "fixture" });
  expect(takePlace(storage, 2000)).toBeUndefined();
  rememberPlace({ place: "agents" }, storage, 1000);
  expect(takePlace(storage, 601_001)).toBeUndefined();
});
