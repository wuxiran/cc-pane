<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="../../src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>並列 AI コーディングのためのデスクトップコマンドセンター。</strong><br />
  Claude Code、Codex、Gemini などの CLI エージェントを並べて実行し、マスターとワーカーとして連携させ、<br />
  ブラウザやスマートフォンからすべてのセッションを見守れます。
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="最新リリース" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="ダウンロード数" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="ライセンス: MIT" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="Windows、macOS、Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="GitHub スター" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | 日本語 | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | <a href="README.pt.md">Português</a></sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>CC-Panes をダウンロード</ins></a>
  &nbsp;·&nbsp;
  <a href="../assets/video/cc-panes-tour.mp4"><ins>90 秒のツアー動画を見る</ins></a>
</h3>

<p align="center">
  <img src="../assets/readme-recordings/readme-hero.gif" alt="CC-Panes の分割ペインで Claude Code、Codex、Gemini CLI を並べて実行している様子" width="960" />
</p>

<p align="center"><sub>画面はデモワークスペースで動作する CC-Panes から録画しています。エージェントの出力はシミュレーションです。</sub></p>

## CC-Panes を選ぶ理由

- **すべてのエージェントを 1 つのウィンドウに。** Claude Code、Codex、Gemini、Antigravity、Grok、Kimi、Cursor、OpenCode などの本物のターミナルを、タブと分割ペインで扱えます。
- **並列作業でも散らからない。** ワークスペース、プロジェクト、セッションカードで、実行中のもの、完了したもの、あなたの対応が必要なものが分かります。
- **オーケストレーションを内蔵。** マスターセッションが同梱の `ccpanes` MCP を通じてワーカーに作業を割り振り、段階的ワークフローはステージ間であなたの承認を待ちます。
- **設定を共有。** 起動プロファイルに CLI、認証情報、モデル、MCP サーバー、Skill、YOLO をまとめられます。1 つのライブラリをすべてのエージェントで使えます。
- **デスクを離れても。** 内蔵の Web アクセスと、iPhone・iPad・Android のネイティブクライアントから同じセッションにアクセスできます。
- **ローカルファーストでオープンソース。** データは `~/.cc-panes` に保存され、MIT ライセンスです。

## 機能

<table>
<tr>
<td width="50%" valign="middle">

### エージェントを並べて実行

新規タブページから検出済みの任意の CLI を起動し、ペインを水平または垂直に分割できます。セッションは常駐デーモン上の本物の PTY なので、ウィンドウを再読み込みしても残り、後から再開できます。

[ターミナルとペイン →](../guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="../guide/05-terminal-and-panes.md"><img src="../assets/readme-recordings/terminal-splits.gif" alt="3 つの分割ペインで起動した Claude Code、Codex、Gemini" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### マスター / ワーカーのオーケストレーション

マスターセッションは `ccpanes` MCP を通じて、範囲を区切ったタスクをワーカーに割り振ります。サイドバーの **Tasks** ビューではワーカーがマスターの下にまとめられ、あなたの対応を待っているものが上に表示されます。右ドックのパネルでは各タスクの状態を追跡できます。段階的ワークフローはステージを順番に実行し、並列サブタスクの完了を待ち合わせ、承認のために一時停止することもできます。

[オーケストレーションガイド →](../guide/mcp-orchestration.md) · [段階的ワークフロー →](../114-staged-workflow.md)

</td>
<td width="50%">
  <a href="../guide/mcp-orchestration.md"><img src="../assets/readme-recordings/agent-orchestration.gif" alt="マスターセッションの下に 2 つのワーカーが並ぶ Tasks ビュー" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### 起動プロファイルとプロバイダー

起動プロファイルでは、CLI 自身のログイン、OAuth アカウント、リレーのいずれかを選び、さらにモデル、推論の強度、YOLO、MCP サーバー、Skill を指定します。キーはシステムのキーチェーンに保存され、プロバイダーは cc-switch や Magpie からインポートできます。

[設定ガイド →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/provider-profiles.gif" alt="Claude 起動プロファイルの編集：MCP の配信方法、カスタム MCP サーバー、保存" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub、Skill、プラグイン

共有 MCP サーバーを一度登録すれば、プロファイルごとに割り当てられます。直接割り当てるか、ツールを必要なときに読み込む単一の `ccpanes-hub` エントリである **MCP Hub** を経由するかを選べます。Skill はフォルダーや Git リポジトリからインストールでき、各 CLI にネイティブな形でマウントされます。UI プラグインでデスクトップアプリを拡張できます。

[Skill →](../guide/18-skills.md) · [MCP Hub →](../113-mcp-hub.md) · [プラグイン →](../plugins.md)

</td>
<td width="50%">
  <a href="../guide/18-skills.md"><img src="../assets/readme-recordings/skills-and-mcp.gif" alt="共有 MCP サーバーと、Skill のフォルダーをライブラリにインポートする様子" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### ホームと再開

ホームページには、検出されたエージェントとそのバージョン、ワークスペースをまたいだアクティブなセッション、最近のプロジェクトが表示されます。セッションを選んで作業に戻るか、新規タブページから以前の Claude や Codex の会話を再開できます。

[再開ガイド →](../guide/14-resume.md)

</td>
<td width="50%">
  <a href="../guide/14-resume.md"><img src="../assets/readme-recordings/resume-remote.gif" alt="検出されたエージェントとアクティブなセッションを表示するホームページ" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### ファイルとエディター

同じファイルを変更しているエージェントのすぐ隣で、プロジェクトを閲覧し、Monaco で編集し、Markdown を並べてプレビューできます。

[ファイルとエディター →](../guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="../guide/06-files-and-editor.md"><img src="../assets/readme-recordings/files-editor.gif" alt="エクスプローラー、Monaco エディター、Markdown プレビュー" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git とレビュー

ワークスペース内のすべてのリポジトリについて、作業ツリーやブランチの差分をレビューし、右ドックでブランチを確認し、worktree を管理できます。ラベル付きのローカル履歴スナップショットで、エージェントが触れたファイルを復元できます。

[Git と worktree →](../guide/07-git-worktree.md) · [ローカル履歴 →](../guide/08-local-history.md)

</td>
<td width="50%">
  <a href="../guide/07-git-worktree.md"><img src="../assets/readme-recordings/git-history.gif" alt="差分を表示する変更レビュー画面と Git パネル" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Todo、メモリ、検索

プロジェクトの Todo（GitHub Issue からインポート可能）、計画、Spec、共有メモリがセッションのすぐ隣にあります。`Ctrl+K` でセッション、ワークスペース、コマンド、設定を検索できます。

[Todo、ジャーナル、メモリ →](../guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="../guide/09-todo-journal-memory.md"><img src="../assets/readme-recordings/planning-surfaces.gif" alt="フォーカスタスクのある TodoList と Ctrl+K 検索パネル" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### テーマと外観

ダークとライトに対応した 10 種類のカラーテーマ、壁紙、システムマテリアル、ターミナルフォント。

[設定ガイド →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/background-settings.gif" alt="Settings でカラーテーマを切り替える様子" width="100%" /></a>
</td>
</tr>
</table>

**その他の機能:** どのセッションが対応を必要としているかを示すタスクオーブとデスクトップペット、ACP と Codex App Server による Agent Chat、Telegram から使える Bot、内蔵ブラウザタブ、WSL と SSH のランタイム、エージェント向けの GitHub PR・CI ツール、worktree セットアップスクリプト、エージェント作業中のスリープ防止、利用統計。

## モバイルとリモートアクセス

<p align="center">
  <img src="../assets/readme-recordings/mobile-companion.gif" alt="デモモードの iPhone アプリ：ワークスペース一覧、オーケストレーションビュー、Agent チャット" width="900" />
</p>

スマートフォンとデスクトップは同じセッションを共有します。ネイティブの iPhone クライアントは次のことができます。

- **ターミナルを再レイアウト** してスマートフォンの幅に合わせます。デスクトップ側のターミナルのサイズは変わらず、最新の出力が先頭に表示されます。
- **オフライン同期** により、接続がなくてもアクティブなセッションを読めます（既定の上限は 1 GB）。
- **メッセージをキューに入れ**、CLI が処理中のときやスマートフォンがオフラインのときも、再接続後に送信します。
- セッションが完了したときや入力を必要とするときに **通知** し、**音声入力**、**お気に入りの会話**、画像・ファイルのアップロード、オーケストレーションビューにも対応します。

接続方法: 内蔵 Web サービス（どのブラウザでも同じ UI）、Bonjour による LAN 検出と QR コードでのペアリング、Tailscale（ワンクリックの Tailscale Serve をオプションで利用可能、認証情報はシステムのキーチェーンに保存）。

| クライアント | 状況 |
| --- | --- |
| ブラウザ | 内蔵。**Settings → Devices & Access** で有効にします。LAN デバイスを許可しない限り `127.0.0.1` にバインドされます。 |
| iPhone / iPad | [`cc-panes-ios/`](../../cc-panes-ios/README.md) にあるネイティブ SwiftUI クライアントで、Xcode でビルドします。App Store 版は準備中です。内蔵のデモモードはコンピューターなしで動作します。 |
| Android | [リリースページ](https://github.com/wuxiran/cc-pane/releases/latest) に APK があります。ネイティブ Kotlin クライアントは [`cc-panes-android/`](../../cc-panes-android/) にあります。 |

[Web とモバイルのガイド →](../guide/16-web-and-mobile.md) · [マルチデバイス設計 →](../111-multi-device.md)

<sub>スマートフォンの録画はアプリのデモモードとサンプルデータを使用しています。アプリの UI は現在中国語です。</sub>

## 対応 CLI

CC-Panes はあらゆるターミナル CLI を実行できます。ファーストクラスのアダプターは、CLI が対応している範囲で以下の連携を追加します。

| CLI | コマンド | MCP 注入 | 再開 | YOLO | オーケストレーションのワーカー |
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

Kiro CLI、Muse Code、fx には単純起動用のアダプターがありますが、実際のインストール環境ではまだ検証されていません。その他の CLI も通常のターミナルとして動作します。

## クイックスタート

1. **[最新リリースをダウンロード](https://github.com/wuxiran/cc-pane/releases/latest)**: macOS は `.dmg`、Windows は `-setup.exe` またはポータブル版 `.zip`、Linux は `.AppImage` または `.deb`。安定版はアプリ内で更新されます。
2. CLI エージェントを少なくとも 1 つインストールし、通常どおりサインインします。CC-Panes は既存のログインを使用します。
3. CC-Panes を開き、ワークスペースを作成し、プロジェクトを追加して、新規タブページからセッションを開始します。
4. ペインを分割して 2 つ目のエージェントを起動するか、マスターセッションにワーカーへの割り振りを依頼します。

初めての方は [ユーザーガイド](../guide/README.md) を、まずは [5 ステップで始める](../guide/04-getting-started-5-steps.md) からお読みください。

## アーキテクチャ

```mermaid
flowchart LR
  UI["React UI<br/>(web/)"] --> Desktop["デスクトップアプリ<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>Web サービスとモバイルブリッジ"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>ワークスペース、プロファイル、MCP、タスク"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>常駐 PTY"]
  Core --> Adapters["cc-cli-adapters<br/>Claude, Codex, Gemini, ..."]
  Daemon --> CLIs["CLI エージェント"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

React UI は Tauri デスクトップアプリ内とブラウザの両方で動作します。ターミナルセッションは別のデーモンで動くため、ウィンドウを閉じても残ります。エージェントは同梱の `ccpanes` MCP サーバーと `cc-panes-ctl` を通じて CC-Panes とやり取りします。

## FAQ

<details>
<summary><strong>CC-Panes は Claude Code や Codex の代わりになりますか？</strong></summary>

いいえ。インストール済みの CLI を、それぞれのログイン、設定、セッション履歴のまま実行します。CC-Panes はその周りにレイアウト、オーケストレーション、共有 MCP と Skill、リモートアクセスを加えます。
</details>

<details>
<summary><strong>データはどこに保存されますか？サーバーに送信されるものはありますか？</strong></summary>

すべて `~/.cc-panes` にローカル保存されます（開発ビルドは `~/.cc-panes-dev`）。プロバイダーのキーはシステムのキーチェーンに保存されます。Web サービスは既定で `127.0.0.1` にバインドされます。**Settings → Privacy** では、エージェントのテレメトリをオフにしたり、スクリーンショット用にアカウント情報を隠したり、リクエストがマシンを離れる前にシークレットを伏せ字にしたりできます。
</details>

<details>
<summary><strong>WSL やリモートマシンで使えますか？</strong></summary>

はい。起動プロファイルはローカル、WSL、SSH のランタイムを対象にできます。Devices ビューは別のコンピューターで動いている CC-Panes に接続でき、SSH ターミナルは `localhost` のポートを内蔵ブラウザに転送できます。[WSL と SSH](../guide/15-wsl-ssh.md) を参照してください。
</details>

<details>
<summary><strong>iPhone アプリはどうやって入手しますか？</strong></summary>

現時点では [`cc-panes-ios/`](../../cc-panes-ios/README.md) から Xcode でビルドしてください。App Store 版は準備中です。LAN または Tailscale 経由でコンピューターとペアリングします。
</details>

<details>
<summary><strong>その他の質問</strong></summary>

[FAQ 付録](../guide/appendix-c-faq.md) と [データとトラブルシューティング](../guide/appendix-a-data-and-troubleshooting.md) を参照してください。
</details>

## コミュニティとサポート

- **Issues:** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions:** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **WeChat:** `yemaofeng66` を追加し、`CC-Panes chat` または `CC-Panes bug feedback` と伝えてください。

<p>
  <img src="../assets/images/wechat-group-cc-pane.jpg" alt="CC-Panes WeChat 交流グループ" width="160" />
  <img src="../assets/images/wechat-bug-feedback.png" alt="CC-Panes バグ報告 WeChat グループ" width="160" />
</p>

<sub>左: 交流グループ · 右: バグ報告グループ。グループの QR コードは定期的に変わります。期限切れの場合は `yemaofeng66` を追加してください。</sub>

## コントリビュート

コントリビューションを歓迎します。[CONTRIBUTING.md](../../CONTRIBUTING.md) と [行動規範](../../CODE_OF_CONDUCT.md) を参照してください。

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

便利なチェック:

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev` は `com.ccpanes.dev` と `~/.cc-panes-dev/` を使用します。リリースビルドは `com.ccpanes.app` と `~/.cc-panes/` を使用します。

## ライセンス

CC-Panes は [MIT ライセンス](../../LICENSE) の下で無料のオープンソースソフトウェアとして提供されています。

## 謝辞

コミュニティとサポート: [Linux.do](https://linux.do) | [スポンサーのリレーハブ](https://hub.nocannobb.com)

使用技術: [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
