import assert from "node:assert/strict";
import test from "node:test";
import { findInlineTests } from "./check-inline-tests.mjs";

test("inline test modules are reported at the mod line", () => {
  assert.deepEqual(findInlineTests("fn a() {}\n#[cfg(test)]\nmod tests {\n}\n"), [3]);
  assert.deepEqual(
    findInlineTests('#[cfg(all(test, unix))]\n#[allow(dead_code)]\npub(crate) mod x {\n}\n'),
    [3],
  );
});

test("declarations, helpers and production modules are allowed", () => {
  assert.deepEqual(findInlineTests('#[cfg(test)]\n#[path = "a_tests.rs"]\nmod tests;\n'), []);
  assert.deepEqual(findInlineTests("#[cfg(test)]\nfn helper() {}\nmod real {\n}\n"), []);
  assert.deepEqual(findInlineTests("#[cfg(windows)]\nmod imp {\n}\n"), []);
});
