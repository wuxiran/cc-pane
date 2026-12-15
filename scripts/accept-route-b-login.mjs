// Usage: node scripts/accept-route-b-login.mjs /abs/cc-panes /abs/cc-panes-daemon /abs/fixture-helper
// The helper is a prebuilt test utility implementing: --seed <absolute path to a new data.db>.
// Invoke the real login entry, never the OS registration commands or a user's installed profile.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { constants, createReadStream, existsSync } from "node:fs";
import { access, chmod, copyFile, mkdir, mkdtemp, readFile, realpath, rm, stat, writeFile } from "node:fs/promises";
import { request } from "node:http";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, normalize } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const mac = process.platform === "darwin";
assert(mac || process.platform === "linux", "Login fixture requires a Unix HOME");
if (!mac) assert(!/microsoft|wsl/i.test(await readFile("/proc/sys/kernel/osrelease", "utf8")), "WSL does not host");
const inputs = process.argv.slice(2);
assert(inputs.length === 3 && inputs.every(isAbsolute), "Expected absolute desktop, daemon and fixture-helper paths");
const [app, daemon, seed] = await Promise.all(inputs.map(async (path) => {
  const file = await realpath(path);
  assert((await stat(file)).isFile());
  await access(file, constants.X_OK);
  return file;
}));
const startup = "--background-startup";

// Avoid starting an old binary that ignores the argument and opens a real desktop.
async function verifyLoginEntry(file) {
  const expected = [startup, "CC-Panes login startup failed:"];
  let tail = "";
  for await (const part of createReadStream(file)) {
    const text = tail + part.toString("latin1");
    for (const key of [...expected]) if (text.includes(key)) expected.splice(expected.indexOf(key), 1);
    if (!expected.length) return;
    tail = text.slice(-64);
  }
  throw Error("Desktop is missing the login bootstrap entry");
}
await verifyLoginEntry(app);

async function localPort() {
  for (;;) {
    const listener = createServer();
    await new Promise((resolve, reject) => listener.once("error", reject).listen(0, "127.0.0.1", resolve));
    const { port } = listener.address();
    await new Promise((resolve) => listener.close(resolve));
    if (![47821, 47822, 18080].includes(port)) return port;
  }
}
const port = await localPort();
const root = await realpath(await mkdtemp(join(tmpdir(), "ccpanes-rb-login-")));
const home = join(root, "home");
const data = join(root, "test data");
const db = join(data, "data.db");
const runtime = join(data, "runtime");
const manifestPath = join(runtime, "daemon-manifest.json");
const profiles = [".cc-panes", ".cc-panes-dev"].map((p) => join(home, p));
const configs = profiles.map((dir) => join(dir, "config.toml"));
const desktopExe = join(root, mac ? "Contents/MacOS" : "usr/bin", "cc-panes");
const daemonExe = join(root, mac ? "Contents/Resources" : "usr/lib/cc-panes", "binaries/cc-panes-daemon");
const env = {
  HOME: home, TMPDIR: join(root, "tmp"), PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
  XDG_CONFIG_HOME: join(home, ".config"), XDG_DATA_HOME: join(home, ".local/share"),
  XDG_CACHE_HOME: join(home, ".cache"), XDG_STATE_HOME: join(home, ".local/state"),
  CC_PANES_ORCHESTRATOR_PORT: String(port),
};
const children = [];
let interrupted = false;
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => { interrupted = true; });

async function configure({ login, host = "auto", enabled = true }) {
  const settings = [
    "[general]", "autoStart = false", 'language = "en"', "onboardingCompleted = true",
    "dataDir = " + JSON.stringify(data),
    "[terminal]", "fontSize = 14", 'fontFamily = "monospace"', 'cursorStyle = "block"',
    "cursorBlink = true", "scrollback = 5000", "taskQueueEnabled = false", "daemonEnabled = " + enabled,
    "[webAccess]", "enabled = false",
    "[orchestrator]", 'bindMode = "loopback"', "host = " + JSON.stringify(host),
  ];
  if (login !== undefined) settings.push("[orchestrator.background]", "loginStartup = " + login);
  for (const path of configs) await writeFile(path, settings.join("\n") + "\n", { mode: 0o600 });
}

function run(executable = desktopExe, args = [startup]) {
  assert(!interrupted);
  const child = spawn(executable, args, { cwd: root, env, stdio: ["ignore", "ignore", "pipe"] });
  const record = { child, desktop: executable === desktopExe, diagnostics: "", closed: false };
  children.push(record);
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => {
    record.diagnostics = (record.diagnostics + chunk).slice(-2048);
    if (/\[boot\]|WebView/.test(record.diagnostics)) record.gui = true;
  });
  child.on("error", (error) => { record.error = error; });
  child.on("close", () => { record.closed = true; });
  return record;
}

async function wait(label, probe, timeout = 30_000, cleanup = false) {
  const deadline = Date.now() + timeout;
  do {
    if (!cleanup) {
      assert(!interrupted, "Interrupted");
      for (const child of children) {
        if (child.error) throw child.error;
        assert(!child.gui, "Login unexpectedly entered desktop initialization");
      }
    }
    const result = await probe();
    if (result) return result;
    await sleep(100);
  } while (Date.now() < deadline);
  throw Error("Timed out waiting for " + label);
}

async function success(record, label) {
  await wait(label, () => record.closed, 20_000);
  assert.equal(record.child.exitCode, 0, label + " failed: " + record.diagnostics);
}

// Only inspect a specific child or the direct children of a launcher spawned above.
// Never signal an unverified PID from a manifest, even during error handling.
function processInfo(pid) {
  if (!Number.isSafeInteger(pid) || pid <= 1) return null;
  const result = spawnSync("/bin/ps", ["-ww", "-p", String(pid), "-o", "ppid=", "-o", "command="],
    { env, cwd: root, encoding: "utf8", timeout: 2000 });
  const match = result.stdout?.trim().match(/^(\d+)\s+(.+)$/);
  return match && { parent: Number(match[1]), command: match[2] };
}

function ownedBy(pid, record) {
  if (!record?.desktop || record.closed || record.child.exitCode !== null) return false;
  const info = processInfo(pid);
  if (info?.parent !== record.child.pid) return false;
  // The bootstrap passes e.g. Contents/MacOS/../Resources/binaries in argv[0].
  // ps preserves that spelling. Compare its normalized absolute path, not the basename.
  const separator = info.command.indexOf(" --runtime-dir ");
  return separator > 0 && normalize(info.command.slice(0, separator)) === daemonExe &&
    info.command.includes("--data-dir " + data) && info.command.includes("--runtime-dir " + runtime) &&
    configs.some((path) => info.command.includes("--config-path " + path));
}

function daemonChildren(record) {
  if (!record.desktop || record.closed || !record.child.pid) return [];
  const list = spawnSync("/usr/bin/pgrep", ["-P", String(record.child.pid)], { cwd: root, env, encoding: "utf8", timeout: 2000 });
  assert([0, 1].includes(list.status), "Could not enumerate login process children");
  return list.stdout.trim().split(/\s+/).map(Number).filter((pid) => ownedBy(pid, record));
}

async function readManifest() {
  if (!existsSync(manifestPath)) return null;
  const entry = JSON.parse(await readFile(manifestPath, "utf8"));
  const addr = /^127\.0\.0\.1:(\d+)$/.exec(entry.addr);
  assert(addr && Number(addr[1]) > 0 && Number(addr[1]) <= 65535);
  assert(typeof entry.token === "string" && entry.token.length > 0);
  return { ...entry, port: Number(addr[1]) };
}

async function call(record, entry, path, method = "GET") {
  assert(ownedBy(entry.pid, record), "Private endpoint belongs to an unverified PID");
  return new Promise((resolve, reject) => {
    const req = request({
      host: "127.0.0.1", port: entry.port, method, path, agent: false,
      headers: { Authorization: "Bearer " + entry.token },
    }, (response) => {
      let text = "";
      response.setEncoding("utf8");
      response.on("data", (chunk) => { text += chunk; });
      response.on("error", reject);
      response.on("end", () => {
        if (![200, 204].includes(response.statusCode)) return reject(Error("Local daemon returned " + response.statusCode));
        try { resolve(text ? JSON.parse(text) : null); } catch (error) { reject(error); }
      });
    });
    req.on("error", reject);
    req.setTimeout(2500, () => req.destroy(Error("Local daemon request timeout")));
    req.end();
  });
}

async function status(record, entry) {
  const result = await call(record, entry, "/api/daemon/status");
  assert.equal(result.pid, entry.pid);
  assert.equal(result.startedAt, entry.startedAt);
  assert.equal(result.addr, entry.addr);
  assert.equal(result.desktopClientCount, 0, "Login should not connect a desktop UI");
  assert.equal(result.sessionCount, 0, "Fixture must not create any terminal");
  return result;
}

async function stop(record, entry) {
  await status(record, entry);
  await call(record, entry, "/api/daemon/shutdown", "POST");
}

async function cleanup() {
  for (const record of children) {
    if (record.closed || !record.child.pid) continue;
    for (const pid of daemonChildren(record)) {
      const current = await readManifest().catch(() => null);
      if (current?.pid === pid) {
        try {
          await stop(record, current);
          await wait("daemon cleanup", () => record.closed, 12_000, true);
        } catch { /* Revalidate the direct child below. */ }
      }
      if (ownedBy(pid, record)) {
        process.kill(pid, "SIGTERM");
        await wait("test child termination", () => !ownedBy(pid, record), 4000, true);
      }
    }
    if (!record.closed && record.child.exitCode === null && record.child.signalCode === null) {
      record.child.kill("SIGTERM");
      await wait("test launcher termination", () => record.closed, 4000, true);
    }
  }
  await rm(root, { recursive: true, force: true });
}

try {
  for (const dir of [env.TMPDIR, data, ...profiles, dirname(desktopExe), dirname(daemonExe)]) {
    await mkdir(dir, { recursive: true, mode: 0o700 });
  }
  for (const [from, to] of [[app, desktopExe], [daemon, daemonExe]]) {
    await copyFile(from, to, constants.COPYFILE_FICLONE);
    await chmod(to, 0o700);
  }
  await success(run(seed, ["--seed", db]), "isolated database seed");
  assert((await stat(db)).size > 0);

  for (const prefs of [{}, { login: false }, { login: true, host: "desktop" }, { login: true, enabled: false }]) {
    await configure(prefs);
    await success(run(), "disabled login");
    assert(!existsSync(manifestPath) && !existsSync(join(data, "mcp-orchestrator.json")));
  }
  await configure({ login: true });
  const first = run();
  const entry = await wait("owned daemon manifest", async () => {
    assert(!first.closed, "Launcher exited instead of supervising: " + first.diagnostics);
    return readManifest();
  });
  await wait("daemon host", async () => {
    const result = await status(first, entry);
    return result.orchestrator?.host && result.orchestrator.phase === "hosting" && result.orchestrator.port === port;
  });
  assert.deepEqual(daemonChildren(first), [entry.pid]);
  await success(run(), "second login");
  const current = await readManifest();
  assert(current && current.pid === entry.pid && current.startedAt === entry.startedAt && current.token === entry.token,
    "Repeated login replaced the active daemon");
  assert((await status(first, entry)).orchestrator.host);
  assert.deepEqual(daemonChildren(first), [entry.pid]);
  assert(!existsSync(join(home, "Library/LaunchAgents")));
  assert(!existsSync(join(env.XDG_CONFIG_HOME, "autostart")));
  await stop(first, entry);
  await success(first, "launcher after daemon shutdown");
  assert(!processInfo(entry.pid), "The daemon should be reaped by its launcher");
  console.log(JSON.stringify({ login: "passed", daemonPid: entry.pid, port, desktopClients: 0, reused: true, reaped: true }));
} finally {
  await cleanup();
}
