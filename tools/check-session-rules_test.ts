import { test } from "bun:test";
import assert from "node:assert/strict";
import { manifestErrors, sourceErrors } from "./check-session-rules.ts";

test("only data formats may be dependencies", () => {
  const manifest = `
    [package]
    name = "matrix-session-rules"
    [dependencies]
    serde = "1"
    [dev-dependencies]
    proptest = "1"
  `;
  assert.deepEqual(manifestErrors(manifest), []);
  assert.deepEqual(manifestErrors(`${manifest}\n[dependencies.tokio]\nversion = "1"`), [
    "dependencies: tokio is not allowed",
  ]);
  assert.equal(manifestErrors('[target."cfg(unix)".dependencies]\nlibc = "0.2"').length, 1);
  assert.equal(manifestErrors('[build-dependencies]\ncc = "1"').length, 1);
  assert.equal(manifestErrors('[package]\nbuild = "build.rs"').length, 1);
});

test("clocks, files and shared state are refused in every import form", () => {
  const refused = [
    "let at = std::time::Instant::now();",
    "use std::time::{Duration, SystemTime};",
    "use std::{collections::BTreeMap, fs};",
    "use std::{\n  sync::{Arc, Mutex},\n};",
    "let v = std::env::var(NAME);",
    "use std as platform;",
    "thread_local! { static A: u8 = 0; }",
  ];
  for (const source of refused) assert.notDeepEqual(sourceErrors("a.rs", source), [], source);
  const accepted = `
    //! Never reads std::fs or an Instant.
    use std::collections::{BTreeMap, VecDeque};
    use std::time::Duration;
    const NOTE: &str = "std::process::exit";
  `;
  assert.deepEqual(sourceErrors("a.rs", accepted), []);
  assert.deepEqual(sourceErrors("a.rs", "\n\nuse std::fs;"), ["a.rs:3: std::fs is not allowed"]);
});
