import assert from "node:assert/strict";
import { test } from "node:test";
import { compare, findLeaks } from "./check-cli-leaks.mjs";

test("counts enum variants, match arms and comparisons", () => {
  const source = [
    "match tool {",
    "    CliTool::Pi | CliTool::Omp => 1,",
    '    "claude" | "codex" => 2,',
    "}",
    'if cli == "grok" || other != "kimi" {}',
    'if id.as_deref() == Some("cursor") {}',
  ].join("\n");
  assert.equal(findLeaks(source).length, 7);
});

test("ignores None/ALL, comments, plain strings and inline test modules", () => {
  const source = [
    "// CliTool::Claude",
    "if tool == CliTool::None || CliTool::ALL.is_empty() {}",
    'let label = "claude";',
    "#[cfg(test)]",
    "mod tests {",
    "    fn f() { CliTool::Codex; }",
    "}",
    "let after = CliTool::Gemini;",
  ].join("\n");
  assert.deepEqual(findLeaks(source).map((leak) => leak.line), [8]);
});

test("only growth fails; new files start from zero", () => {
  const { grown, shrunk } = compare({ a: 3, b: 2 }, { a: 1, b: 2, c: 1 });
  assert.deepEqual(grown, [["c", 0, 1]]);
  assert.deepEqual(shrunk, [["a", 3, 1]]);
});
