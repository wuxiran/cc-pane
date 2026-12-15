// Isolated native menu + WebKit + Route B desktop status and reconnect smoke.
// Intentionally never runs the full application setup or a production binary.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomBytes, createHash } from "node:crypto";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { existsSync } from "node:fs";
import { copyFile, mkdir, mkdtemp, readFile, realpath, rm, unlink, writeFile } from "node:fs/promises";
import { setTimeout as sleep } from "node:timers/promises";

assert.equal(process.platform, "darwin", "macOS only");
const root = fileURLToPath(new URL("../", import.meta.url));
const fixture = join(root, "scripts/fixtures/route-b-gui");
const modules = resolve(process.env.RB_GUI_MODULES || join(root, "node_modules"));
const esbuild = createRequire(import.meta.url)(join(modules, "esbuild"));
const identifier = "org.ccpanes.rbgui" + randomBytes(8).toString("hex");
const socket = "/tmp/" + identifier.replaceAll(".", "_") + "_si.sock";
const target = resolve(process.env.CARGO_TARGET_DIR || join(tmpdir(), "ccpanes-gui-scratch-target"));
const name = "route_b_gui_fixture";
const entry = join(root, "src-tauri/examples/" + name + ".rs");
assert(!existsSync(socket) && !existsSync(entry), "fixture already present");
const dir = await realpath(await mkdtemp(join(tmpdir(), "ccpanes-gui-")));
const home = join(dir, "home");
const data = join(dir, "data");
const config = join(dir, "config");
const runtime = join(dir, "runtime");
const cli = join(dir, "bin/codex");
const project = join(dir, "project");
const children = new Set();
const servers = [];
const readJson = async file => JSON.parse(await readFile(file, "utf8"));
let generated = false;
let daemon;

async function listen(handler) {
  const server = createServer(handler);
  servers.push(server);
  await new Promise((resolve,reject) => server.once("error",reject).listen(0,"127.0.0.1",resolve));
  const {port} = server.address();
  assert(![14200,47821,47822,18080].includes(port));
  return {server, port, url:"http://127.0.0.1:" + port + "/"};
}
function start(file, args, env, cwd = dir) {
  const child = spawn(file,args,{ env, cwd, stdio:["ignore","pipe","pipe"] });
  children.add(child);
  const result = {child, out:"", err:""};
  child.stdout.on("data", chunk => {result.out += chunk;});
  child.stderr.on("data", chunk => {
    result.err = (result.err + chunk).slice(-12000);
    if (file === "cargo") process.stderr.write(chunk);
  });
  result.done = new Promise((resolve, reject) => {
    child.on("error", reject);
    child.on("close", (code,signal) => {
      children.delete(child);
      if (code === 0) resolve(result);
      else reject(new Error(file + " exited " + (code ?? signal) + "\n" + result.err));
    });
  });
  result.done.catch(() => {});
  return result;
}
async function until(label, probe, timeout = 30000) {
  const deadline = Date.now()+timeout;
  while (Date.now()<deadline) {
    assert(daemon?.child.exitCode == null, "fixture daemon stopped");
    const value = await probe();
    if (value) return value;
    await sleep(150);
  }
  throw Error("Timed out waiting for " + label);
}
async function http(base, path, token, body) {
  const response = await fetch(base + path, {
    method:body?"POST":"GET", redirect:"error", signal:AbortSignal.timeout(10000),
    headers:{authorization:"Bearer " + token, "content-type":"application/json"},
    body:body ? JSON.stringify(body):undefined,
  });
  assert(response.ok, path + " returned HTTP " + response.status);
  return response.status===204 ? null:response.json();
}

try {
  for (const path of [home,data,config,runtime,project,dirname(cli),join(dir,"tmp")]) {
    await mkdir(path,{recursive:true,mode:0o700});
  }
  await writeFile(join(dir,"fixture-id"),identifier);
  await writeFile(cli,'#!/bin/sh\nprintf ready > "$HOME/mock-started"\nexec /bin/cat\n',{mode:0o700});
  const bundle = await esbuild.build({
    entryPoints: [join(fixture,"page.tsx")], bundle:true, write:false, jsx:"automatic",
    platform:"browser", nodePaths:[modules], define:{"process.env.NODE_ENV":'"production"'},
    alias:{"@":join(root,"web")},
    plugins:[{ name:"isolated-services", setup(build) {
      build.onResolve({filter:/^@\/services$/}, () => ({path:join(root,"web/services/mcpService.ts")}));
      build.onResolve({filter:/^@\/lib\/feedback$/}, () => ({path:"feedback",namespace:"fixture"}));
      build.onLoad({filter:/.*/, namespace:"fixture"}, () => ({
        contents:'export function toastErr(){throw Error("read-only")};export const toastOk=toastErr;',
      }));
    }}],
  });
  const js = bundle.outputFiles[0].contents;
  const web = await listen((req,res) => {
    const script = req.url === "/fixture.js";
    if (!script && !["/","/index.html"].includes(req.url)) return res.writeHead(404).end();
    res.writeHead(200,{"content-type":script?"text/javascript":"text/html; charset=utf-8",
      "cache-control":"no-store",
      "content-security-policy":"default-src 'none'; style-src 'unsafe-inline'; script-src 'self'; connect-src ipc: http://ipc.localhost; img-src data:"});
    res.end(script ? js:'<!doctype html><meta charset="utf-8"><div id="root"></div><script src="/fixture.js"></script>');
  });
  const publicPort = await listen((_,res)=>res.writeHead(404).end());
  const overlay = JSON.stringify({
    identifier, productName:"CC-Panes Route B Fixture",
    app:{windows:[]}, build:{devUrl:web.url}, bundle:{active:false},
  });
  const localEnv = {
    HOME:home, CFFIXED_USER_HOME:home, TMPDIR:join(dir,"tmp"), USERPROFILE:home,
    PATH:join(dir,"bin")+":/usr/bin:/bin", SHELL:"/bin/sh", CODEX_HOME:join(home,".codex"),
    CLAUDE_CONFIG_DIR:join(home,".claude"), CCPANES_CONFIG_DIR:config,
    CC_PANES_ORCHESTRATOR_PORT:String(publicPort.port),
    RB_GUI_ROOT:dir, RB_GUI_IDENTIFIER:identifier, RB_GUI_URL:web.url, TAURI_CONFIG:overlay,
    NO_PROXY:"*", no_proxy:"*", RUST_LOG:"warn",
  };
  // Resolve the production module paths at source level. Expanding lib.rs
  // through include! makes module names ambiguous with glob re-exports.
  const desktopSource = (await readFile(join(root,"src-tauri/src/lib.rs"),"utf8"))
    .replace(/^fn main_context/m, "#[cfg(any())]\nfn main_context")
    .replace(/^pub fn run\(\) \{/m, "#[cfg(any())]\npub fn run() {")
    .replace(/^#\[path = "/gm, '#[path = "../src/')
    .replace(/^(pub )?mod (\w+);/gm, (line, _, mod) => {
      if (["ccchan_commands","ccchan_service"].includes(mod)) return line;
      const file = existsSync(join(root,"src-tauri/src",mod+".rs")) ? mod+".rs" : mod+"/mod.rs";
      return '#[path = "../src/' + file + '"]\n' + line;
    });
  const template = await readFile(join(fixture,"entry.rs"),"utf8");
  await writeFile(entry,template.replace('include!("../src/lib.rs");', () => desktopSource),{flag:"wx"});
  generated=true;
  const build = await start("cargo",["build","--locked","--offline","--message-format=json-render-diagnostics",
    "-p","cc-panes","-p","cc-panes-daemon","--example",name,"--bin","cc-panes-daemon"],
    {...process.env, CARGO_TARGET_DIR:target, TAURI_CONFIG:overlay},root).done;
  await unlink(entry);
  generated=false;
  const binaries = new Map(build.out.trim().split(/\r?\n/).map(line=>JSON.parse(line))
    .filter(row=>row.reason==="compiler-artifact" && row.executable).map(row=>[row.target.name,row.executable]));
  const gui = binaries.get(name);
  const exe = binaries.get("cc-panes-daemon");
  assert(gui && exe);
  const app = join(dir, "Fixture.app/Contents");
  await mkdir(join(app,"MacOS"),{recursive:true});
  const entrypoint=join(app,"MacOS","Fixture");
  await copyFile(gui,entrypoint);
  await writeFile(join(app,"Info.plist"),`<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>${identifier}</string>
<key>CFBundleExecutable</key><string>Fixture</string><key>CFBundleName</key><string>Route B Fixture</string>
<key>CFBundlePackageType</key><string>APPL</string><key>LSUIElement</key><true/></dict></plist>`);
  await start(entrypoint,["--seed"],localEnv).done;
  console.log("Isolated preflight passed",identifier,"WebKit incognito",web.port,publicPort.port);
  await new Promise(resolve => publicPort.server.close(resolve));
  daemon = start(exe,["--host","127.0.0.1","--port","0","--runtime-dir",runtime,"--data-dir",data,
    "--cwd",project,"--config-path",join(config,"config.toml"),"--orchestrator-host","--orchestrator-bind-mode","loopback",
    "--orchestrator-port", String(publicPort.port)],localEnv);
  const file = join(runtime,"daemon-manifest.json");
  const manifest = await until("private manifest",()=>existsSync(file)&&readJson(file));
  assert.equal(manifest.pid,daemon.child.pid);
  assert(/^127\.0\.0\.1:\d+$/.test(manifest.addr));
  const base="http://"+manifest.addr;
  const status=()=>http(base,"/api/daemon/status",manifest.token);
  const first = await until("hosting",async()=>{
    const s=await status();
    assert.equal(s.pid,daemon.child.pid);
    return s.orchestrator?.phase==="hosting" && s;
  });
  assert.equal(first.orchestrator.port,publicPort.port);
  assert.equal(first.binarySha256,createHash("sha256").update(await readFile(exe)).digest("hex"));
  const orch = await readJson(join(data,"mcp-orchestrator.json"));
  assert.equal(orch.pid,manifest.pid);
  const token=orch.mcpServers.ccpanes.headers.Authorization.slice(7);
  const launch=await http(publicPort.url.slice(0,-1),"/api/launch-task",token,
    {projectPath:project, cliTool:"codex", resumeId:"temporary-fixture", providerSelection:"none"});
  assert(launch.sessionId);
  await until("mock CLI",()=>existsSync(join(home,"mock-started")));
  for (let attempt=1;attempt<=2;attempt++) {
    const receipt=join(dir,"receipt-"+attempt+".json");
    assert(!existsSync(socket));
    const child=start(entrypoint,[],{...localEnv, RB_GUI_RECEIPT:receipt, RB_GUI_SESSION:launch.sessionId,
      RB_GUI_DAEMON_PID:String(manifest.pid)});
    await child.done;
    const proof=await readJson(receipt);
    assert.equal(proof.desktopPid,child.child.pid);
    assert.equal(proof.daemonPid,manifest.pid);
    assert.equal(proof.session,launch.sessionId);
    assert.equal(proof.epoch,first.orchestrator.leaseEpoch);
    assert(proof.rendered && proof.nativeMenu && !proof.persistentWebKit);
    await until("desktop disconnect",async()=>{
      const s=await status();
      return !s.desktopClientCount && s.sessionCount===1 && !existsSync(socket);
    });
    console.log("Verified desktop pass",attempt,JSON.stringify(proof));
  }
  await http(base,"/api/daemon/shutdown",manifest.token,{});
  await daemon.done;
  console.log("Isolated macOS GUI reconnect passed");
} finally {
  for (const child of children) child.kill("SIGTERM");
  for (const server of servers) server.close();
  if (generated) await unlink(entry);
  await rm(dir,{recursive:true,force:true,maxRetries:3});
}
