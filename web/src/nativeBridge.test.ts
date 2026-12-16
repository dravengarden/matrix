import { test } from "bun:test";
import { assertEquals } from "../../tools/test-assert.ts";
import {
  addDualEventListener,
  readNativeFunction,
  readNativeGlobal,
  readVersionedNativeFunction,
} from "./nativeBridge.ts";

test("readNativeGlobal prefers canonical property, falls back to legacy, and preserves falsy values", () => {
  assertEquals(readNativeGlobal<string>("__matrixPlatform", "__legacyPlatform", {}), undefined);
  assertEquals(
    readNativeGlobal<string>("__matrixPlatform", "__legacyPlatform", {
      __legacyPlatform: "ios-old",
    }),
    "ios-old",
  );
  assertEquals(
    readNativeGlobal<string>("__matrixPlatform", "__legacyPlatform", {
      __matrixPlatform: "ios-new",
      __legacyPlatform: "ios-old",
    }),
    "ios-new",
  );
  assertEquals(
    readNativeGlobal<boolean>("__matrixFlag", "__legacyFlag", {
      __matrixFlag: false,
      __legacyFlag: true,
    }),
    false,
  );
});

test("readNativeFunction prefers canonical callable and falls back to legacy callable", () => {
  const canonicalFn = () => "canonical";
  const legacyFn = () => "legacy";

  assertEquals(readNativeFunction("__matrixOp", "__legacyOp", {}), undefined);
  assertEquals(
    readNativeFunction<() => string>("__matrixOp", "__legacyOp", {
      __legacyOp: legacyFn,
    })?.(),
    "legacy",
  );
  assertEquals(
    readNativeFunction<() => string>("__matrixOp", "__legacyOp", {
      __matrixOp: canonicalFn,
      __legacyOp: legacyFn,
    })?.(),
    "canonical",
  );
  // Non-function canonical falls back safely to legacy callable
  assertEquals(
    readNativeFunction<() => string>("__matrixOp", "__legacyOp", {
      __matrixOp: "not-a-fn",
      __legacyOp: legacyFn,
    })?.(),
    "legacy",
  );
});

test("readVersionedNativeFunction checks bridge version per slot before selecting callable", () => {
  const canonicalFn = () => "canonical";
  const legacyFn = () => "legacy";
  const acceptV1 = (v: unknown) => typeof v === "number" && v >= 1;

  assertEquals(
    readVersionedNativeFunction<() => string>(
      "__matrixVer",
      "__matrixOpen",
      "__legacyVer",
      "__legacyOpen",
      acceptV1,
      { __matrixVer: 1, __matrixOpen: canonicalFn, __legacyVer: 1, __legacyOpen: legacyFn },
    )?.(),
    "canonical",
  );
  assertEquals(
    readVersionedNativeFunction<() => string>(
      "__matrixVer",
      "__matrixOpen",
      "__legacyVer",
      "__legacyOpen",
      acceptV1,
      { __matrixVer: 0, __matrixOpen: canonicalFn, __legacyVer: 1, __legacyOpen: legacyFn },
    )?.(),
    "legacy",
  );
  assertEquals(
    readVersionedNativeFunction<() => string>(
      "__matrixVer",
      "__matrixOpen",
      "__legacyVer",
      "__legacyOpen",
      acceptV1,
      { __matrixVer: 0, __matrixOpen: canonicalFn, __legacyVer: 0, __legacyOpen: legacyFn },
    ),
    undefined,
  );
});

test("addDualEventListener listens to both canonical and legacy events and cleans up both", () => {
  const target = new EventTarget();
  const seen: string[] = [];
  const dispose = addDualEventListener(
    target,
    "matrix:native-opened",
    "legacy:native-opened",
    (event) => seen.push(event.type),
  );

  target.dispatchEvent(new Event("matrix:native-opened"));
  target.dispatchEvent(new Event("legacy:native-opened"));
  assertEquals(seen, ["matrix:native-opened", "legacy:native-opened"]);

  dispose();
  target.dispatchEvent(new Event("matrix:native-opened"));
  target.dispatchEvent(new Event("legacy:native-opened"));
  assertEquals(seen, ["matrix:native-opened", "legacy:native-opened"]);
});
