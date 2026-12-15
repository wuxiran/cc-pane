// Route B S13–S15. Build from this checkout and run only explicitly named tests.
// Cargo's JSON artifacts are the sole source of executable paths.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { release, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const wsl = process.platform === "linux" && /microsoft|wsl/i.test(release());
const [scope = wsl ? "--daemon-only" : "--all", ...extra] = process.argv.slice(2);
assert(["--all", "--daemon-only", "--desktop-only", "--paired-only"].includes(scope) && !extra.length,
  "Usage: node scripts/accept-route-b.mjs [--all|--daemon-only|--desktop-only|--paired-only]");
assert(!wsl || scope === "--daemon-only", "Under WSL only run the non-host acceptance checks");
const tests = new Map();
const products = new Map();

function cargo(args) {
  const command = [...args, "--locked", "--offline", "--message-format=json-render-diagnostics"];
  console.log("cargo", ...command);
  const result = spawnSync("cargo", command, {
    cwd: root, encoding: "utf8", stdio: ["ignore", "pipe", "inherit"],
    maxBuffer: 64 * 1024 * 1024, windowsHide: true,
  });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, "Cargo failed");
  for (const line of result.stdout.trim().split(/\r?\n/)) {
    const item = JSON.parse(line);
    if (item.reason !== "compiler-artifact" || !item.executable) continue;
    const map = item.profile.test ? tests : products;
    map.set(item.target.name, { exe: item.executable, cwd: dirname(item.manifest_path) });
  }
}

function isolatedEnv(home) {
  const env = {};
  for (const key of ["SystemRoot", "WINDIR", "COMSPEC", "PATHEXT"]) {
    if (process.env[key]) env[key] = process.env[key];
  }
  for (const key of ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TMPDIR", "TMP", "TEMP",
    "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"]) env[key] = home;
  env.PATH = process.platform === "win32" ? join(env.SystemRoot, "System32") : "/usr/bin:/bin";
  env.CCPANES_CONFIG_DIR = join(home, "config");
  env.CODEX_HOME = join(home, "codex");
  env.CLAUDE_CONFIG_DIR = join(home, "claude");
  for (const dir of [env.CCPANES_CONFIG_DIR, env.CODEX_HOME, env.CLAUDE_CONFIG_DIR]) {
    mkdirSync(dir, { recursive: true });
  }
  return env;
}

let passed = 0;
function run(target, names, { ignored = false, web = false } = {}) {
  const artifact = tests.get(target);
  assert(artifact, "No Cargo test artifact for " + target);
  const home = mkdtempSync(join(tmpdir(), "ccpanes-s13-"));
  try {
    const env = isolatedEnv(home);
    if (web) {
      assert(products.has("cc-panes-web"), "Missing freshly built web binary");
      env.CCPANES_TEST_WEB_BINARY = products.get("cc-panes-web").exe;
      env.CCPANES_TEST_DAEMON_BINARY = products.get("cc-panes-daemon").exe;
    }
    const invoke = (args) => {
      const run = spawnSync(artifact.exe, args, {
        cwd: artifact.cwd, env, encoding: "utf8", windowsHide: true, timeout: 180_000,
      });
      if (run.error) throw run.error;
      if (run.status !== 0) {
        console.error(run.stdout, run.stderr);
        throw new Error("Rust test failed in " + target);
      }
      return run.stdout;
    };
    const inventory = invoke(["--list", "--format", "terse"]).split(/\r?\n/)
      .filter(line => line.endsWith(": test")).map(line => line.slice(0, -6));
    const exact = names.map(name => {
      const found = inventory.filter(value => value === name || value.endsWith("::" + name));
      assert.equal(found.length, 1, target + " must contain exactly one test named " + name);
      return found[0];
    });
    const output = invoke(["--exact", "--test-threads=1", "--color=never", "--nocapture",
      ...(ignored ? ["--ignored"] : []), ...exact]);
    console.log(output.trim());
    const summary = /test result: ok\. (\d+) passed; 0 failed; 0 ignored;/.exec(output);
    assert(summary && Number(summary[1]) === names.length && names.length > 0,
      "Missing, skipped or zero tests in " + target);
    passed += names.length;
  } finally {
    rmSync(home, { recursive: true, force: true, maxRetries: 3 });
  }
}

console.log("Route B platform", process.platform, process.arch, release(), scope);
if (scope === "--paired-only") {
  cargo(["build", "-p", "cc-panes-web", "-p", "cc-panes-daemon"]);
  cargo(["test", "--no-run", "-p", "cc-panes-daemon", "--test", "paired_offline"]);
  run("paired_offline", ["paired_web_without_desktop"], { ignored: true, web: true });
} else if (scope !== "--desktop-only") {
  const desktop = scope === "--all" ? ["-p", "cc-panes"] : [];
  if (!wsl) cargo(["build", "-p", "cc-panes-daemon", "-p", "cc-panes-web", ...desktop,
    "--bin", "cc-panes-daemon", "--bin", "cc-panes-web"]);
  cargo(["test", "--no-run", "-p", "cc-panes-core", "-p", "cc-panes-api", "-p", "cc-panes-daemon",
    ...(!wsl ? ["-p", "cc-panes-web", "--bin", "cc-panes-web"] : []),
    ...desktop, "--lib", "--bin", "cc-panes-daemon", "--test", "route_b_acceptance",
    ...(!wsl ? ["--test", "paired_offline"] : [])]);
  run("route_b_acceptance", ["isolated_daemon_process_respects_host_eligibility_and_handover"]);
  run("cc_panes_core", [
    "background_is_opt_in_and_round_trips_without_creating_grants",
    "explicit_background_changes_merge_under_the_disk_lock",
    "web_cannot_grant_or_resurrect_background_access",
    "daemon_acp_prepared_rejects_bypass_modes_before_ready",
    "daemon_acp_prepared_effective_grant_does_not_override_privacy_or_malformed_settings",
    "remote_approval_is_exact_idempotent_and_never_targets_the_next_gate",
    "remote_approval_requires_fresh_sql_lease_even_if_enforcement_is_off",
    "workflow_approver_does_not_reuse_cached_identity_after_replacement",
    "only_pairing_redemption_can_issue_an_approval_identity",
    "revoked_owner_cannot_resume_or_modify_its_successor",
    "disabled_discovery_does_not_touch_identity_or_announce_ownership",
    "same_listener_keeps_registration_and_device_revocation_withdraws_it",
    "legacy_daemon_status_without_binary_identity_remains_readable",
    "late_rotation_does_not_change_a_new_or_retired_manifest",
    "open_follower_refuses_drvfs_before_touching_the_file",
    "orchestrator_host_round_trips_and_invalid_values_fall_back_to_desktop",
    "genuine_v50_db_is_rejected_by_the_daemon_window_without_migrating",
    "no_recovery_behind_a_live_writer_or_without_a_term",
    "epoch_loss_or_pause_at_final_readiness_never_writes",
    "unknown_delivery_is_never_replayed_by_a_new_term",
    "live_approval_beats_stale_idle_and_next_turn_submits_once",
    "reconnect_drains_accepted_turn_and_blocks_new_claims",
    "interrupted_reply_recovers_once_without_replaying_the_prompt",
    "changed_chat_and_legacy_pending_never_contribute_text_or_counts",
    "lost_write_response_resets_client_without_replaying_the_command",
    "paired_web_recovery_preserves_exact_string_epochs_and_resize_history",
    "paired_attach_requires_ordinary_web_adoption_and_retries_after_conflict",
  ]);
  run("cc_panes_api", [
    "hello_from_a_minimal_or_newer_peer_degrades_instead_of_failing",
    "snapshot_from_an_older_daemon_defaults_missing_lists",
    "unknown_enum_values_from_newer_peers_degrade",
  ]);
  if (!wsl) {
    run("route_b_acceptance", ["isolated_headless_services_share_a_single_process_and_one_slot_table"]);
    run("paired_offline", ["paired_web_without_desktop"], { ignored: true, web: true });
    run("cc-panes-daemon", [
      "persisted_digest_survives_process_exit",
      "free_form_values_and_bodies_never_reach_disk_or_a_recovered_frame",
      "restart_keeps_unwritten_approvals_and_drops_only_confirmed_delivery",
      "background_term_can_lose_grants_but_cannot_exceed_startup_permissions",
      "retired_shared_mcp_tools_follow_the_desktop_again",
      "approval_is_summarized_once_after_failed_write_then_primary_promotion",
      "full_queue_retries_only_after_room_and_preserves_new_arrivals",
      "unattended_permission_requires_the_live_queue_host_and_the_current_session_claim",
      "offline_queue_holds_for_input_then_submits_once_across_host_terms",
      "idle_shutdown_waits_for_detached_creation_and_protects_published_session",
      "failed_manifest_publication_stops_shared_mcp_and_releases_ownership",
      "static_kill_switches_never_start_the_supervisor",
      "rotation_changes_the_serving_term_and_preserves_the_bridge",
      "memory_storage_failure_rejects_only_writes_and_recovers_next_term",
      "switch_desktop_never_touches_lease_port_or_manifest",
      "without_a_desktop_the_daemon_hosts_with_a_verifiable_identity",
      "equal_protocol_keeps_the_daemon_and_a_newer_desktop_takes_precedence",
      "a_migration_past_the_window_while_hosting_makes_the_daemon_step_down",
      "a_legacy_desktop_makes_the_daemon_yield_until_it_disconnects",
      "desktop_and_daemon_racing_never_produce_two_hosts",
      "a_stolen_lease_stops_the_host_within_a_poll_not_a_heartbeat",
      "saturated_term_workers_cannot_keep_the_port_or_renew_the_lease",
      "daemon_host_serves_the_golden_catalog",
      "the_driver_obeys_the_grant_and_every_connected_desktop",
      "all_desktop_tools_cross_the_handshake_and_keep_the_raw_reply",
      "hook_observations_reach_desktops_but_notifications_only_reach_primary",
      "pending_launch_is_replayed_to_a_promoted_primary_until_ack",
      "only_the_host_commits_ui_and_companion_mutations",
      "exit_during_handover_is_applied_by_the_next_term",
      "bridge_disabled_heavy_job_contract_when_the_desktop_is_absent",
      "bridge_offline_and_legacy_primary_do_not_leak_requests_to_secondary",
      ...(process.platform === "win32" ? [] : ["launches_and_drives_a_workflow_without_a_desktop"]),
    ]);
    run("cc-panes-web", [
      "companion_repositories_check_the_window_inside_the_transaction",
      "workflow_approvals_require_a_live_device_and_current_local_grant",
      "web_settings_never_grant_or_disclose_background_permissions",
      "every_db_write_route_is_rejected_while_read_only",
      "kill_route_only_forwards_paired_ui_reasons_and_respects_lease_conflicts",
    ]);
    run("cc-panes-daemon", ["real_web_companion_reaches_the_private_bridge_over_http_and_ws"],
      { ignored: true, web: true });
  }
}
if (scope === "--all" || scope === "--desktop-only") {
  if (scope === "--desktop-only") cargo(["test", "--no-run", "--lib", "-p", "cc-panes"]);
  run("cc_panes_lib", [
    "old_daemon_retains_desktop_ownership_and_lost_status_does_not_trigger_fallback",
    "missing_confirmation_or_ticket_never_authorizes_a_request",
    "require_a_matching_success_and_distinguish_disabled_from_stale",
    "only_the_default_profile_can_change_login_registration",
    "login_files_are_idempotent_and_removed_without_the_executable",
    "windows_run_is_idempotent_and_removes_only_a_managed_command",
    "login_requires_explicit_auto_and_enabled_daemon",
    "auto_replaces_only_idle_unshared_non_host_daemon",
    "daemon_hints_are_read_from_the_status",
    "without_a_daemon_host_the_desktop_starts_at_once",
    "real_lease_handover_from_a_daemon_host_to_the_desktop",
    "an_early_connection_picks_up_the_dispatcher_without_reconnecting",
    "real_dispatch_requires_the_forward_capability_in_the_welcome",
    "private_bridge_reconnect_uses_a_new_secret_and_retires_the_old_listener",
    "rest_path_and_method_inventory_matches_source",
    "wrapped_legacy_snapshot_uses_the_replay_baseline_without_emitting_zero_seq",
    "poll_uses_utf16_resize_offsets_and_byte_sequences_for_the_new_suffix",
    "resize_within_or_after_missed_output_requests_one_ordered_replay",
  ]);
  if (scope === "--all") {
    run("cc_panes_lib", ["real_companion_outlives_desktop_and_obeys_explicit_stop_and_settings"],
      { ignored: true, web: true });
  }
}
assert(passed > 0);
console.log("Route B automated checks passed:", passed, "Manual and cross-platform release gates remain separate.");
