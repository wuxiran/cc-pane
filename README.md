<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>The desktop command center for parallel AI coding.</strong><br />
  Run Claude Code, Codex, Gemini and other CLI agents side by side, orchestrate them as master and workers,<br />
  and keep an eye on every session from your browser or phone.
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="Latest release" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="Downloads" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="Windows, macOS, and Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="GitHub stars" /></a>
</p>

<p align="center">
  <sub>English | <a href="docs/readme/README.zh-CN.md">简体中文</a> | <a href="docs/readme/README.ja.md">日本語</a> | <a href="docs/readme/README.ko.md">한국어</a> | <a href="docs/readme/README.es.md">Español</a> | <a href="docs/readme/README.fr.md">Français</a> | <a href="docs/readme/README.pt.md">Português</a></sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>Download CC-Panes</ins></a>
  &nbsp;·&nbsp;
  <a href="docs/assets/video/cc-panes-tour.mp4"><ins>Watch the 90-second tour</ins></a>
</h3>

<p align="center">
  <img src="docs/assets/readme-recordings/readme-hero.gif" alt="Claude Code, Codex and Gemini CLI running side by side in CC-Panes split panes" width="960" />
</p>

<p align="center"><sub>Captures are recorded from CC-Panes running against a demo workspace; agent output is simulated.</sub></p>

## Why CC-Panes

- **One window for every agent.** Real terminals for Claude Code, Codex, Gemini, Antigravity, Grok, Kimi, Cursor, OpenCode and more, in tabs and split panes.
- **Parallel work that stays organized.** Workspaces, projects and session cards show what is running, what is done and what needs you.
- **Orchestration built in.** A master session dispatches workers over the bundled `ccpanes` MCP, and staged workflows wait for your approval between stages.
- **Shared configuration.** Launch profiles bundle CLI, credentials, model, MCP servers, skills and YOLO; one library serves every agent.
- **Away from the desk.** Built-in web access and native iPhone, iPad and Android clients reach the same sessions.
- **Local-first and open source.** Data stays in `~/.cc-panes`; MIT licensed.

## Features

<table>
<tr>
<td width="50%" valign="middle">

### Agents side by side

Launch any detected CLI from the new-tab page and split panes horizontally or vertically. Sessions are real PTYs in a persistent daemon, so they survive window reloads and can be resumed later.

[Terminals and panes →](docs/guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="docs/guide/05-terminal-and-panes.md"><img src="docs/assets/readme-recordings/terminal-splits.gif" alt="Claude Code, Codex and Gemini launched into three split panes" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Master / worker orchestration

A master session dispatches bounded tasks to workers through the `ccpanes` MCP. The sidebar **Tasks** view nests workers under their master and lifts the ones waiting for you; the right-dock panel tracks each task's status. Staged workflows run stages in order, join parallel subtasks and can pause for approval.

[Orchestration guide →](docs/guide/mcp-orchestration.md) · [Staged workflows →](docs/114-staged-workflow.md)

</td>
<td width="50%">
  <a href="docs/guide/mcp-orchestration.md"><img src="docs/assets/readme-recordings/agent-orchestration.gif" alt="Tasks view with two workers nested under a master session" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Launch profiles and providers

A launch profile picks the CLI's own login, an OAuth account or a relay, plus model, reasoning effort, YOLO, MCP servers and skills. Keys live in the system keychain; providers can be imported from cc-switch or Magpie.

[Settings guide →](docs/guide/10-settings.md)

</td>
<td width="50%">
  <a href="docs/guide/10-settings.md"><img src="docs/assets/readme-recordings/provider-profiles.gif" alt="Editing a Claude launch profile: MCP delivery, custom MCP servers and saving" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub, skills and plugins

Register shared MCP servers once and assign them per profile, either directly or through **MCP Hub**, a single `ccpanes-hub` entry that loads tools on demand. Install skills from a folder or Git repository; they are mounted natively for each CLI. UI plugins extend the desktop app.

[Skills →](docs/guide/18-skills.md) · [MCP Hub →](docs/113-mcp-hub.md) · [Plugins →](docs/plugins.md)

</td>
<td width="50%">
  <a href="docs/guide/18-skills.md"><img src="docs/assets/readme-recordings/skills-and-mcp.gif" alt="Shared MCP servers and importing a folder of skills into the library" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Home and resume

The home page lists detected agents and their versions, active sessions across workspaces and recent projects. Pick a session to jump back in, or resume an earlier Claude or Codex conversation from the new-tab page.

[Resume guide →](docs/guide/14-resume.md)

</td>
<td width="50%">
  <a href="docs/guide/14-resume.md"><img src="docs/assets/readme-recordings/resume-remote.gif" alt="Home page with detected agents and active sessions" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Files and editor

Browse the project, edit in Monaco, and preview Markdown side by side, next to the agents that are changing the same files.

[Files and editor →](docs/guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="docs/guide/06-files-and-editor.md"><img src="docs/assets/readme-recordings/files-editor.gif" alt="Explorer, Monaco editor and Markdown preview" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git and review

Review working-tree or branch diffs across every repository in a workspace, see branches in the right dock, and manage worktrees. Labeled local-history snapshots let you restore files the agents touched.

[Git and worktrees →](docs/guide/07-git-worktree.md) · [Local history →](docs/guide/08-local-history.md)

</td>
<td width="50%">
  <a href="docs/guide/07-git-worktree.md"><img src="docs/assets/readme-recordings/git-history.gif" alt="Review changes view with diffs and the Git panel" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Todos, memory and search

Project todos (importable from GitHub issues), plans, specs and shared memory sit next to the sessions. `Ctrl+K` searches sessions, workspaces, commands and settings.

[Todo, journal and memory →](docs/guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="docs/guide/09-todo-journal-memory.md"><img src="docs/assets/readme-recordings/planning-surfaces.gif" alt="TodoList with a focus task and the Ctrl+K search panel" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Themes and appearance

Ten color themes in dark and light, wallpapers, system material and terminal fonts.

[Settings guide →](docs/guide/10-settings.md)

</td>
<td width="50%">
  <a href="docs/guide/10-settings.md"><img src="docs/assets/readme-recordings/background-settings.gif" alt="Switching between color themes in Settings" width="100%" /></a>
</td>
</tr>
</table>

**Also included:** a task orb and desktop pet that show which session needs you, Agent Chat over ACP and the Codex App Server, Bots reachable from Telegram, a built-in browser tab, WSL and SSH runtimes, GitHub PR and CI tools for agents, worktree setup scripts, keep-awake while agents work, and usage statistics.

## Mobile and remote access

<p align="center">
  <img src="docs/assets/readme-recordings/mobile-companion.gif" alt="iPhone app in demo mode: workspace list, orchestration view and an Agent chat" width="900" />
</p>

The phone and the desktop share the same sessions. The native iPhone client:

- **Reflows the terminal** to the phone's width without resizing the desktop terminal, and shows the newest output first.
- **Syncs offline** so active sessions stay readable without a connection (1 GB cap by default).
- **Queues messages** while the CLI is busy or the phone is offline, and sends them after reconnecting.
- **Notifies you** when a session finishes or needs input, and supports **voice input**, **favorite conversations**, image and file upload, and an orchestration view.

Ways to connect: the built-in web service (same UI in any browser), LAN discovery over Bonjour with QR-code pairing, and Tailscale (optional one-click Tailscale Serve, credentials kept in the system keychain).

| Client | Status |
| --- | --- |
| Browser | Built in. Enable it in **Settings → Devices & Access**; it binds to `127.0.0.1` unless you allow LAN devices. |
| iPhone / iPad | Native SwiftUI clients in [`cc-panes-ios/`](cc-panes-ios/README.md), built with Xcode; an App Store release is in preparation. A built-in demo mode works without a computer. |
| Android | APK on the [releases page](https://github.com/wuxiran/cc-pane/releases/latest); a native Kotlin client lives in [`cc-panes-android/`](cc-panes-android/). |

[Web and mobile guide →](docs/guide/16-web-and-mobile.md) · [Multi-device design →](docs/111-multi-device.md)

<sub>The phone recording uses the app's demo mode with sample data; the app UI is currently in Chinese.</sub>

## Supported CLIs

CC-Panes runs any terminal CLI. First-class adapters add the integrations below where the CLI supports them.

| CLI | Command | MCP injection | Resume | YOLO | Orchestrated worker |
| --- | --- | :-: | :-: | :-: | :-: |
| Claude Code | `claude` | ✓ | ✓ | ✓ | ✓ |
| Codex CLI | `codex` | ✓ | ✓ | ✓ | ✓ |
| Gemini CLI | `gemini` | ✓ | | ✓ | |
| Antigravity | `agy` | ✓ | ✓ | ✓ | ✓ |
| Grok CLI | `grok` | ✓ | ✓ | ✓ | ✓ |
| Kimi CLI | `kimi` | ✓ | | ✓ | |
| Cursor CLI | `cursor-agent` | ✓ | ✓ | ✓ | ✓ |
| OpenCode | `opencode` | ✓ | ✓ | ✓ | ✓ |
| Pi / Oh My Pi | `pi` / `omp` | ✓ | ✓ | `omp` | `pi` |
| Jcode | `jcode` | ✓ | | | |
| Freehand | `freehand` | | ✓ | | |
| Kiro CLI, Muse Code, fx | `kiro-cli`, `muse`, `fx` | | | | |

Kiro CLI, Muse Code and fx have plain-launch adapters that have not yet been verified on real installs. Any other CLI works as a plain terminal.

## Quick start

1. **[Download the latest release](https://github.com/wuxiran/cc-pane/releases/latest)**: `.dmg` for macOS, `-setup.exe` or portable `.zip` for Windows, `.AppImage` or `.deb` for Linux. Stable releases update in-app.
2. Install at least one CLI agent and sign in to it as usual; CC-Panes uses your existing logins.
3. Open CC-Panes, create a workspace, add a project, and start a session from the new-tab page.
4. Split the pane for a second agent, or ask a master session to dispatch workers.

New to it? Read the [user guide](docs/guide/README.md), starting with [Getting started in 5 steps](docs/guide/04-getting-started-5-steps.md).

## Architecture

```mermaid
flowchart LR
  UI["React UI<br/>(web/)"] --> Desktop["Desktop app<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>web service and mobile bridge"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>workspaces, profiles, MCP, tasks"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>persistent PTYs"]
  Core --> Adapters["cc-cli-adapters<br/>Claude, Codex, Gemini, ..."]
  Daemon --> CLIs["CLI agents"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

The React UI runs both inside the Tauri desktop app and in the browser. Terminal sessions live in a separate daemon, so they outlive the window. Agents talk back to CC-Panes through the bundled `ccpanes` MCP server and `cc-panes-ctl`.

## FAQ

<details>
<summary><strong>Does CC-Panes replace Claude Code or Codex?</strong></summary>

No. It runs the CLIs you have installed, with their own logins, configuration and session history. CC-Panes adds layout, orchestration, shared MCP and skills, and remote access around them.
</details>

<details>
<summary><strong>Where is my data stored? Is anything sent to a server?</strong></summary>

Everything is stored locally in `~/.cc-panes` (dev builds use `~/.cc-panes-dev`). Provider keys go to the system keychain. The web service binds to `127.0.0.1` by default. **Settings → Privacy** can turn off agent telemetry, hide account details for screenshots, and redact secrets before requests leave the machine.
</details>

<details>
<summary><strong>Can I use it with WSL or a remote machine?</strong></summary>

Yes. Launch profiles target local, WSL or SSH runtimes. The Devices view connects to CC-Panes running on another computer, and SSH terminals can forward `localhost` ports into the built-in browser. See [WSL and SSH](docs/guide/15-wsl-ssh.md).
</details>

<details>
<summary><strong>How do I get the iPhone app?</strong></summary>

For now, build it from [`cc-panes-ios/`](cc-panes-ios/README.md) with Xcode; an App Store release is being prepared. Pair it with your computer over the LAN or Tailscale.
</details>

<details>
<summary><strong>More questions</strong></summary>

See the [FAQ appendix](docs/guide/appendix-c-faq.md) and [data and troubleshooting](docs/guide/appendix-a-data-and-troubleshooting.md).
</details>

## Community and support

- **Issues:** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions:** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **WeChat:** add `yemaofeng66` and mention `CC-Panes chat` or `CC-Panes bug feedback`.

<p>
  <img src="docs/assets/images/wechat-group-cc-pane.jpg" alt="CC-Panes WeChat chat group" width="160" />
  <img src="docs/assets/images/wechat-bug-feedback.png" alt="CC-Panes bug feedback WeChat group" width="160" />
</p>

<sub>Left: chat group · Right: bug feedback group. Group QR codes rotate periodically; if one has expired, add `yemaofeng66` instead.</sub>

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

Useful checks:

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev` uses `com.ccpanes.dev` and `~/.cc-panes-dev/`. Release builds use `com.ccpanes.app` and `~/.cc-panes/`.

## License

CC-Panes is free and open source under the [MIT license](LICENSE).

## Acknowledgements

Community and support: [Linux.do](https://linux.do) | [Sponsor relay hub](https://hub.nocannobb.com)

Built with: [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
