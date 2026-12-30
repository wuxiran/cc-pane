<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="../../src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>병렬 AI 코딩을 위한 데스크톱 커맨드 센터.</strong><br />
  Claude Code, Codex, Gemini 등 CLI 에이전트를 나란히 실행하고, 마스터와 워커로 조율하며,<br />
  브라우저나 휴대폰에서 모든 세션을 확인하세요.
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="최신 릴리스" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="다운로드 수" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="라이선스: MIT" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="Windows, macOS, Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="GitHub 스타" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.ja.md">日本語</a> | 한국어 | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.pt.md">Português</a></sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>CC-Panes 다운로드</ins></a>
  &nbsp;·&nbsp;
  <a href="../assets/video/cc-panes-tour.mp4"><ins>90초 투어 영상 보기</ins></a>
</h3>

<p align="center">
  <img src="../assets/readme-recordings/readme-hero.gif" alt="CC-Panes 분할 창에서 Claude Code, Codex, Gemini CLI를 나란히 실행하는 모습" width="960" />
</p>

<p align="center"><sub>화면은 데모 워크스페이스에서 실행한 CC-Panes를 녹화한 것이며, 에이전트 출력은 시뮬레이션입니다.</sub></p>

## CC-Panes를 쓰는 이유

- **모든 에이전트를 한 창에서.** Claude Code, Codex, Gemini, Antigravity, Grok, Kimi, Cursor, OpenCode 등을 실제 터미널로, 탭과 분할 창에서 실행합니다.
- **정리된 병렬 작업.** 워크스페이스, 프로젝트, 세션 카드로 실행 중인 것, 끝난 것, 사용자의 확인이 필요한 것을 보여 줍니다.
- **오케스트레이션 내장.** 마스터 세션이 번들된 `ccpanes` MCP로 워커에게 작업을 배분하고, 단계형 워크플로는 단계 사이에서 사용자의 승인을 기다립니다.
- **공유 설정.** 실행 프로필에 CLI, 자격 증명, 모델, MCP 서버, 스킬, YOLO를 묶습니다. 하나의 라이브러리를 모든 에이전트가 사용합니다.
- **자리를 비워도.** 내장 웹 접속과 iPhone, iPad, Android 네이티브 클라이언트로 같은 세션에 접근합니다.
- **로컬 우선, 오픈 소스.** 데이터는 `~/.cc-panes`에 저장되며 MIT 라이선스입니다.

## 기능

<table>
<tr>
<td width="50%" valign="middle">

### 에이전트를 나란히

새 탭 페이지에서 감지된 CLI를 실행하고 창을 가로 또는 세로로 분할합니다. 세션은 상주 데몬 안의 실제 PTY이므로 창을 새로 고쳐도 유지되고 나중에 재개할 수 있습니다.

[터미널과 분할 창 →](../guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="../guide/05-terminal-and-panes.md"><img src="../assets/readme-recordings/terminal-splits.gif" alt="세 개의 분할 창에서 실행된 Claude Code, Codex, Gemini" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 마스터 / 워커 오케스트레이션

마스터 세션은 `ccpanes` MCP를 통해 범위가 정해진 작업을 워커에게 배분합니다. 사이드바의 **Tasks** 뷰는 워커를 마스터 아래에 묶고 사용자를 기다리는 항목을 위로 올리며, 오른쪽 도크 패널은 각 작업의 상태를 추적합니다. 단계형 워크플로는 단계를 순서대로 실행하고, 병렬 하위 작업을 합류시키며, 승인을 위해 일시 정지할 수 있습니다.

[오케스트레이션 가이드 →](../guide/mcp-orchestration.md) · [단계형 워크플로 →](../114-staged-workflow.md)

</td>
<td width="50%">
  <a href="../guide/mcp-orchestration.md"><img src="../assets/readme-recordings/agent-orchestration.gif" alt="마스터 세션 아래에 두 워커가 묶여 있는 Tasks 뷰" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 실행 프로필과 프로바이더

실행 프로필은 CLI 자체 로그인, OAuth 계정, 릴레이 중 하나를 고르고 모델, 추론 강도, YOLO, MCP 서버, 스킬을 지정합니다. 키는 시스템 키체인에 저장되며, 프로바이더는 cc-switch나 Magpie에서 가져올 수 있습니다.

[설정 가이드 →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/provider-profiles.gif" alt="Claude 실행 프로필 편집: MCP 전달 방식, 사용자 지정 MCP 서버, 저장" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub, 스킬, 플러그인

공유 MCP 서버를 한 번 등록하고 프로필별로 할당합니다. 직접 할당하거나, 도구를 필요할 때 불러오는 단일 `ccpanes-hub` 항목인 **MCP Hub**를 통해 할당할 수 있습니다. 스킬은 폴더나 Git 저장소에서 설치하며 각 CLI에 네이티브 방식으로 마운트됩니다. UI 플러그인으로 데스크톱 앱을 확장할 수 있습니다.

[스킬 →](../guide/18-skills.md) · [MCP Hub →](../113-mcp-hub.md) · [플러그인 →](../plugins.md)

</td>
<td width="50%">
  <a href="../guide/18-skills.md"><img src="../assets/readme-recordings/skills-and-mcp.gif" alt="공유 MCP 서버와 스킬 폴더를 라이브러리로 가져오는 모습" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 홈과 재개

홈 페이지에는 감지된 에이전트와 버전, 워크스페이스 전체의 활성 세션, 최근 프로젝트가 표시됩니다. 세션을 골라 바로 돌아가거나, 새 탭 페이지에서 이전 Claude 또는 Codex 대화를 재개할 수 있습니다.

[재개 가이드 →](../guide/14-resume.md)

</td>
<td width="50%">
  <a href="../guide/14-resume.md"><img src="../assets/readme-recordings/resume-remote.gif" alt="감지된 에이전트와 활성 세션이 표시된 홈 페이지" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 파일과 편집기

같은 파일을 수정하는 에이전트 바로 옆에서 프로젝트를 탐색하고, Monaco로 편집하고, Markdown을 나란히 미리 봅니다.

[파일과 편집기 →](../guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="../guide/06-files-and-editor.md"><img src="../assets/readme-recordings/files-editor.gif" alt="탐색기, Monaco 편집기, Markdown 미리 보기" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git과 리뷰

워크스페이스의 모든 저장소에 대해 작업 트리 또는 브랜치 diff를 리뷰하고, 오른쪽 도크에서 브랜치를 보고, worktree를 관리합니다. 레이블이 붙은 로컬 히스토리 스냅샷으로 에이전트가 건드린 파일을 복원할 수 있습니다.

[Git과 worktree →](../guide/07-git-worktree.md) · [로컬 히스토리 →](../guide/08-local-history.md)

</td>
<td width="50%">
  <a href="../guide/07-git-worktree.md"><img src="../assets/readme-recordings/git-history.gif" alt="diff가 표시된 변경 사항 리뷰 뷰와 Git 패널" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 할 일, 메모리, 검색

프로젝트 할 일(GitHub 이슈에서 가져오기 가능), 계획, 스펙, 공유 메모리가 세션 바로 옆에 있습니다. `Ctrl+K`로 세션, 워크스페이스, 명령, 설정을 검색합니다.

[할 일, 저널, 메모리 →](../guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="../guide/09-todo-journal-memory.md"><img src="../assets/readme-recordings/planning-surfaces.gif" alt="포커스 작업이 있는 TodoList와 Ctrl+K 검색 패널" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 테마와 외관

다크와 라이트를 지원하는 10가지 컬러 테마, 배경 화면, 시스템 머티리얼, 터미널 글꼴.

[설정 가이드 →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/background-settings.gif" alt="Settings에서 컬러 테마를 전환하는 모습" width="100%" /></a>
</td>
</tr>
</table>

**그 밖에:** 어떤 세션이 사용자를 필요로 하는지 알려 주는 작업 오브와 데스크톱 펫, ACP와 Codex App Server 기반 Agent Chat, Telegram에서 사용할 수 있는 Bot, 내장 브라우저 탭, WSL 및 SSH 런타임, 에이전트용 GitHub PR·CI 도구, worktree 설정 스크립트, 에이전트 작업 중 절전 방지, 사용량 통계.

## 모바일과 원격 접속

<p align="center">
  <img src="../assets/readme-recordings/mobile-companion.gif" alt="데모 모드의 iPhone 앱: 워크스페이스 목록, 오케스트레이션 뷰, Agent 채팅" width="900" />
</p>

휴대폰과 데스크톱은 같은 세션을 공유합니다. 네이티브 iPhone 클라이언트는 다음을 지원합니다.

- **터미널을 다시 배치**하여 휴대폰 폭에 맞춥니다. 데스크톱 터미널 크기는 바뀌지 않으며 최신 출력을 먼저 보여 줍니다.
- **오프라인 동기화**로 연결이 없어도 활성 세션을 읽을 수 있습니다(기본 상한 1 GB).
- CLI가 작업 중이거나 휴대폰이 오프라인일 때 **메시지를 대기열에 넣고**, 다시 연결되면 보냅니다.
- 세션이 끝나거나 입력이 필요할 때 **알림**을 보내며, **음성 입력**, **즐겨찾는 대화**, 이미지·파일 업로드, 오케스트레이션 뷰를 지원합니다.

연결 방법: 내장 웹 서비스(어느 브라우저에서나 같은 UI), Bonjour 기반 LAN 검색과 QR 코드 페어링, Tailscale(선택 사항인 원클릭 Tailscale Serve, 자격 증명은 시스템 키체인에 보관).

| 클라이언트 | 상태 |
| --- | --- |
| 브라우저 | 내장. **Settings → Devices & Access**에서 켭니다. LAN 기기를 허용하지 않으면 `127.0.0.1`에 바인딩됩니다. |
| iPhone / iPad | [`cc-panes-ios/`](../../cc-panes-ios/README.md)의 네이티브 SwiftUI 클라이언트로, Xcode로 빌드합니다. App Store 출시를 준비 중입니다. 내장 데모 모드는 컴퓨터 없이 동작합니다. |
| Android | [릴리스 페이지](https://github.com/wuxiran/cc-pane/releases/latest)에 APK가 있으며, 네이티브 Kotlin 클라이언트는 [`cc-panes-android/`](../../cc-panes-android/)에 있습니다. |

[웹과 모바일 가이드 →](../guide/16-web-and-mobile.md) · [멀티 디바이스 설계 →](../111-multi-device.md)

<sub>휴대폰 녹화는 앱의 데모 모드와 샘플 데이터를 사용했습니다. 앱 UI는 현재 중국어입니다.</sub>

## 지원 CLI

CC-Panes는 모든 터미널 CLI를 실행합니다. 1급 어댑터는 CLI가 지원하는 범위에서 아래 통합 기능을 추가합니다.

| CLI | 명령 | MCP 주입 | 재개 | YOLO | 오케스트레이션 워커 |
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

Kiro CLI, Muse Code, fx에는 단순 실행 어댑터가 있지만 실제 설치 환경에서는 아직 검증되지 않았습니다. 그 밖의 CLI도 일반 터미널로 동작합니다.

## 빠른 시작

1. **[최신 릴리스 다운로드](https://github.com/wuxiran/cc-pane/releases/latest)**: macOS는 `.dmg`, Windows는 `-setup.exe` 또는 포터블 `.zip`, Linux는 `.AppImage` 또는 `.deb`. 안정 릴리스는 앱 안에서 업데이트됩니다.
2. CLI 에이전트를 하나 이상 설치하고 평소처럼 로그인합니다. CC-Panes는 기존 로그인을 그대로 사용합니다.
3. CC-Panes를 열고 워크스페이스를 만든 뒤 프로젝트를 추가하고, 새 탭 페이지에서 세션을 시작합니다.
4. 창을 분할해 두 번째 에이전트를 실행하거나, 마스터 세션에 워커 배분을 요청합니다.

처음이라면 [사용자 가이드](../guide/README.md)를 읽어 보세요. [5단계로 시작하기](../guide/04-getting-started-5-steps.md)부터 시작하면 됩니다.

## 아키텍처

```mermaid
flowchart LR
  UI["React UI<br/>(web/)"] --> Desktop["데스크톱 앱<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>웹 서비스와 모바일 브리지"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>워크스페이스, 프로필, MCP, 작업"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>상주 PTY"]
  Core --> Adapters["cc-cli-adapters<br/>Claude, Codex, Gemini, ..."]
  Daemon --> CLIs["CLI 에이전트"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

React UI는 Tauri 데스크톱 앱 안과 브라우저 양쪽에서 실행됩니다. 터미널 세션은 별도 데몬에 있으므로 창보다 오래 유지됩니다. 에이전트는 번들된 `ccpanes` MCP 서버와 `cc-panes-ctl`을 통해 CC-Panes와 통신합니다.

## FAQ

<details>
<summary><strong>CC-Panes가 Claude Code나 Codex를 대체하나요?</strong></summary>

아니요. 설치된 CLI를 각자의 로그인, 설정, 세션 기록 그대로 실행합니다. CC-Panes는 그 위에 레이아웃, 오케스트레이션, 공유 MCP와 스킬, 원격 접속을 더합니다.
</details>

<details>
<summary><strong>데이터는 어디에 저장되나요? 서버로 전송되는 것이 있나요?</strong></summary>

모든 데이터는 `~/.cc-panes`에 로컬로 저장됩니다(개발 빌드는 `~/.cc-panes-dev`). 프로바이더 키는 시스템 키체인에 저장됩니다. 웹 서비스는 기본적으로 `127.0.0.1`에 바인딩됩니다. **Settings → Privacy**에서 에이전트 텔레메트리를 끄고, 스크린샷용으로 계정 정보를 숨기고, 요청이 기기를 떠나기 전에 비밀 값을 가릴 수 있습니다.
</details>

<details>
<summary><strong>WSL이나 원격 머신에서 쓸 수 있나요?</strong></summary>

네. 실행 프로필은 로컬, WSL, SSH 런타임을 대상으로 할 수 있습니다. Devices 뷰는 다른 컴퓨터에서 실행 중인 CC-Panes에 연결하며, SSH 터미널은 `localhost` 포트를 내장 브라우저로 포워딩할 수 있습니다. [WSL과 SSH](../guide/15-wsl-ssh.md)를 참고하세요.
</details>

<details>
<summary><strong>iPhone 앱은 어떻게 받나요?</strong></summary>

현재는 [`cc-panes-ios/`](../../cc-panes-ios/README.md)에서 Xcode로 빌드해야 합니다. App Store 출시를 준비 중입니다. LAN 또는 Tailscale로 컴퓨터와 페어링하세요.
</details>

<details>
<summary><strong>더 많은 질문</strong></summary>

[FAQ 부록](../guide/appendix-c-faq.md)과 [데이터 및 문제 해결](../guide/appendix-a-data-and-troubleshooting.md)을 참고하세요.
</details>

## 커뮤니티와 지원

- **Issues:** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions:** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **WeChat:** `yemaofeng66`을 추가하고 `CC-Panes chat` 또는 `CC-Panes bug feedback`이라고 적어 주세요.

<p>
  <img src="../assets/images/wechat-group-cc-pane.jpg" alt="CC-Panes WeChat 소통 그룹" width="160" />
  <img src="../assets/images/wechat-bug-feedback.png" alt="CC-Panes 버그 제보 WeChat 그룹" width="160" />
</p>

<sub>왼쪽: 소통 그룹 · 오른쪽: 버그 제보 그룹. 그룹 QR 코드는 주기적으로 바뀝니다. 만료되었다면 `yemaofeng66`을 추가하세요.</sub>

## 기여하기

기여를 환영합니다. [CONTRIBUTING.md](../../CONTRIBUTING.md)와 [행동 강령](../../CODE_OF_CONDUCT.md)을 참고하세요.

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

유용한 검사:

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev`는 `com.ccpanes.dev`와 `~/.cc-panes-dev/`를 사용합니다. 릴리스 빌드는 `com.ccpanes.app`과 `~/.cc-panes/`를 사용합니다.

## 라이선스

CC-Panes는 [MIT 라이선스](../../LICENSE)에 따른 무료 오픈 소스 소프트웨어입니다.

## 감사의 말

커뮤니티와 지원: [Linux.do](https://linux.do) | [후원 릴레이 허브](https://hub.nocannobb.com)

사용 기술: [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
