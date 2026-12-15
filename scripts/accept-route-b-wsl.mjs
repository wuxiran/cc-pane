// Run inside WSL with a populated offline Cargo cache. This checks only the
// Linux daemon. Windows CLI callbacks, NAT and mirrored networking need a host.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import { homedir, release } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const target = "route_b_wsl";
const test = "wsl_rejects_hosting_with_all_services_requested";
assert.equal(process.argv.length, 2, "Usage: node scripts/accept-route-b-wsl.mjs");
assert(process.platform === "linux" && /microsoft|wsl/i.test(release()),
  "WSL kernel required; no simulated or native-host fallback");
assert.match(readFileSync("/proc/sys/kernel/osrelease", "utf8"), /microsoft|wsl/i);

// Never inherit TMPDIR or the workspace's shared target directory. Reject a
// redirected /tmp before creating anything, even with a custom automount root.
assert.equal(realpathSync("/tmp"), "/tmp");
const mounts = readFileSync("/proc/mounts", "utf8").trim().split("\n");
for (const entry of mounts) {
  const [, path, type] = entry.split(/\s+/);
  if (path === "/" || path === "/tmp") {
    assert(!["drvfs", "9p"].includes(type), "Use a WSL-local /tmp");
  }
}

const systemPath = "/usr/local/bin:/usr/bin:/bin";
const cargoHome = resolve(process.env.CARGO_HOME || join(homedir(), ".cargo"));
const scratch = mkdtempSync("/tmp/ccpanes-wsl-");
try {
  const isolated = { HOME: scratch, TMPDIR: scratch, PATH: systemPath };
  const commit = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: root, encoding: "utf8", env: isolated,
  }).trim();
  console.log("Route B WSL non-host", commit, process.arch, release());

  // Only reuse cached registry packages, never Cargo credentials, aliases or
  // user-level configuration. The lockfile has no git sources.
  const cache = join(scratch, "cargo");
  mkdirSync(cache);
  symlinkSync(realpathSync(join(cargoHome, "registry")), join(cache, "registry"), "dir");
  const output = execFileSync("cargo", [
    "test", "--locked", "--offline", "--no-run", "-p", "cc-panes-daemon",
    "--test", target, "--target-dir", join(scratch, "target"),
    "--message-format=json-render-diagnostics",
  ], {
    cwd: root, encoding: "utf8", maxBuffer: 64 * 1024 * 1024,
    stdio: ["ignore", "pipe", "inherit"],
    env: {
      ...isolated, PATH: join(cargoHome, "bin") + ":" + systemPath,
      CARGO_HOME: cache,
      RUSTUP_HOME: resolve(process.env.RUSTUP_HOME || join(homedir(), ".rustup")),
      CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS,
      CARGO_NET_OFFLINE: "true", RUSTUP_AUTO_INSTALL: "0",
    },
  });
  const artifacts = output.trim().split(/\r?\n/).map(line => JSON.parse(line))
    .filter(item => item.reason === "compiler-artifact" && item.target.name === target
      && item.target.kind.includes("test") && item.profile.test && item.executable);
  assert.equal(artifacts.length, 1, "Expected exactly one WSL test artifact");
  const exe = realpathSync(artifacts[0].executable);
  assert(exe.startsWith(join(scratch, "target") + "/"), "Unexpected test location");

  const run = args => execFileSync(exe, args, {
    cwd: scratch, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"],
    env: isolated,
  });
  const inventory = run(["--list", "--ignored", "--format", "terse"])
    .split(/\r?\n/).filter(line => line.endsWith(": test"));
  assert.deepEqual(inventory, [test + ": test"], "Missing or unexpected WSL test");
  const report = run(["--ignored", "--exact", test, "--nocapture", "--color=never"]);
  console.log(report.trim());
  assert.match(report, /test result: ok\. 1 passed; 0 failed; 0 ignored;/);
  assert.match(report, /WSL non-host verified: underWsl pid=\d+ binary_sha256=[0-9a-f]{64}/);
} finally {
  rmSync(scratch, { recursive: true, force: true, maxRetries: 3 });
}
