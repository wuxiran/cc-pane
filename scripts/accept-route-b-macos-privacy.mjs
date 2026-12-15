// Standalone macOS acceptance. Build offline, then run only these fake-backed
// or pure tests. Do not select a whole module: macos_privacy also has a live
// responsible-pid probe. A temporary HOME alone does not isolate Keychain.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
assert.equal(process.platform, "darwin", "This acceptance suite requires macOS");
assert.equal(process.argv.length, 2, "Usage: node scripts/accept-route-b-macos-privacy.mjs");

const suites = new Map([
  ["route_b_macos_privacy", [
    "preview_and_pushed_launch_never_read_keychain_items",
    "an_offline_follower_cannot_recover_a_previous_process_push",
    "incomplete_push_cannot_silently_launch_or_retry_locked_items",
    "ssh_push_is_scoped_to_the_machine_and_the_current_process",
  ]],
  ["cc_panes_core", [
    "utils::macos_privacy::tests::permission_denied_means_denied_and_first_conclusive_wins",
    "utils::macos_privacy::tests::inconclusive_probes_yield_unknown",
    "utils::macos_privacy::tests::status_serializes_camel_case",
    "services::ssh_credential_service::tests::machine_listing_reports_presence_without_reading_host_or_proxy_secrets",
    "services::login_account::tests::status_is_unknown_when_the_keychain_cannot_be_queried",
  ]],
  ["cc_panes_lib", [
    "services::terminal_daemon_lifecycle::tests::daemon_upgrade_compares_binary_identity_and_preserves_live_clients",
  ]],
]);

const build = spawnSync("cargo", [
  "test", "--locked", "--offline", "--no-run", "--message-format=json-render-diagnostics",
  "-p", "cc-panes-core", "-p", "cc-panes", "--lib", "--test", "route_b_macos_privacy",
], {
  cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"], maxBuffer: 64 * 1024 * 1024,
});
if (build.error) throw build.error;
assert.equal(build.status, 0, "Failed to build macOS test artifacts");
const artifacts = new Map();
for (const line of build.stdout.trim().split(/\r?\n/)) {
  const item = JSON.parse(line);
  if (item.reason !== "compiler-artifact" || !item.profile.test || !item.executable) continue;
  if (suites.has(item.target.name)) artifacts.set(item.target.name, item.executable);
}

let count = 0;
for (const [target, names] of suites) {
  const binary = artifacts.get(target);
  assert(binary, "Missing test executable for " + target);
  const home = mkdtempSync(join(tmpdir(), "ccpanes-macos-privacy-"));
  try {
    const run = spawnSync(binary, ["--exact", "--test-threads=1", "--color=never", ...names], {
      cwd: home, encoding: "utf8", timeout: 60_000, stdio: ["ignore", "pipe", "pipe"],
      env: {
        HOME: home, TMPDIR: home, XDG_DATA_HOME: home, XDG_CONFIG_HOME: home,
        CCPANES_CONFIG_DIR: home, CODEX_HOME: home, CLAUDE_CONFIG_DIR: home, PATH: "",
      },
    });
    if (run.error) throw run.error;
    if (run.status !== 0) console.error(run.stdout, run.stderr);
    assert.equal(run.status, 0, target + " failed");
    const summary = /test result: ok\. (\d+) passed; 0 failed; 0 ignored;/.exec(run.stdout);
    assert(summary && Number(summary[1]) === names.length, target + " skipped or omitted tests");
    console.log(run.stdout.trim());
    count += names.length;
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
}
console.log(`Passed ${count} simulated macOS checks. Native prompt attribution remains unverified.`);
