#!/usr/bin/env node
// Rust 测试不写在代码文件里：`#[cfg(test)] mod x { … }` 一律放到旁边的 `xxx_tests.rs`，源文件只留声明：
//   #[cfg(test)]
//   #[path = "xxx_tests.rs"]
//   mod tests;
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

/** 返回内嵌测试模块所在的行号（从 1 起）。 */
export function findInlineTests(source) {
  const lines = source.split(/\r?\n/);
  return lines.flatMap((line, i) => {
    if (!/^\s*#\[cfg\((?:test\b|all\(.*\btest\b)/.test(line)) return [];
    let j = i + 1;
    while (/^\s*#\[/.test(lines[j] ?? "")) j += 1;
    return /^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/.test(lines[j] ?? "") ? [j + 1] : [];
  });
}

function rustFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return rustFiles(path);
    // 测试文件里的字符串样例会带这种写法，不算
    return /\.rs$/.test(entry.name) && !/(?:^|_)tests?\.rs$/.test(entry.name) ? [path] : [];
  });
}

function main() {
  const crates = [...readFileSync(join(ROOT, "Cargo.toml"), "utf8").matchAll(/^\s+"([\w-]+)",/gm)].map((m) => m[1]);
  const found = crates.flatMap((crate) =>
    rustFiles(join(ROOT, crate, "src")).flatMap((path) =>
      findInlineTests(readFileSync(path, "utf8")).map((line) => `${relative(ROOT, path)}:${line}`),
    ),
  );
  if (found.length === 0) {
    console.log(`inline tests: none (${crates.length} crates)`);
    return;
  }
  console.error("测试不要写在代码文件里，放到旁边的 xxx_tests.rs（写法见 scripts/check-inline-tests.mjs 开头）：");
  for (const item of found) console.error(`  ${item}`);
  process.exitCode = 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
