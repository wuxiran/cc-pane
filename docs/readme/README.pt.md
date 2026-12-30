<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="../../src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>A central de comando de desktop para programação com IA em paralelo.</strong><br />
  Execute Claude Code, Codex, Gemini e outros agentes CLI lado a lado, orquestre-os como mestre e workers,<br />
  e acompanhe cada sessão pelo navegador ou pelo celular.
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="Última versão" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="Downloads" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="Licença: MIT" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="Windows, macOS e Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="Estrelas no GitHub" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | <a href="README.fr.md">Français</a> | Português</sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>Baixar o CC-Panes</ins></a>
  &nbsp;·&nbsp;
  <a href="../assets/video/cc-panes-tour.mp4"><ins>Assistir ao tour de 90 segundos</ins></a>
</h3>

<p align="center">
  <img src="../assets/readme-recordings/readme-hero.gif" alt="Claude Code, Codex e Gemini CLI rodando lado a lado em painéis divididos do CC-Panes" width="960" />
</p>

<p align="center"><sub>As capturas foram gravadas com o CC-Panes rodando em um workspace de demonstração; a saída dos agentes é simulada.</sub></p>

## Por que o CC-Panes

- **Uma janela para todos os agentes.** Terminais reais para Claude Code, Codex, Gemini, Antigravity, Grok, Kimi, Cursor, OpenCode e outros, em abas e painéis divididos.
- **Trabalho paralelo que continua organizado.** Workspaces, projetos e cartões de sessão mostram o que está rodando, o que terminou e o que precisa de você.
- **Orquestração integrada.** Uma sessão mestre distribui trabalho para workers pelo MCP `ccpanes` incluído, e os fluxos de trabalho em etapas aguardam sua aprovação entre as etapas.
- **Configuração compartilhada.** Os perfis de inicialização reúnem CLI, credenciais, modelo, servidores MCP, skills e YOLO; uma única biblioteca atende todos os agentes.
- **Longe da mesa.** O acesso web integrado e os clientes nativos para iPhone, iPad e Android alcançam as mesmas sessões.
- **Local em primeiro lugar e de código aberto.** Os dados ficam em `~/.cc-panes`; licença MIT.

## Recursos

<table>
<tr>
<td width="50%" valign="middle">

### Agentes lado a lado

Inicie qualquer CLI detectada a partir da página de nova aba e divida os painéis na horizontal ou na vertical. As sessões são PTYs reais em um daemon persistente, então sobrevivem a recarregamentos da janela e podem ser retomadas depois.

[Terminais e painéis →](../guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="../guide/05-terminal-and-panes.md"><img src="../assets/readme-recordings/terminal-splits.gif" alt="Claude Code, Codex e Gemini iniciados em três painéis divididos" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Orquestração mestre / worker

Uma sessão mestre distribui tarefas delimitadas para workers pelo MCP `ccpanes`. A visão **Tasks** da barra lateral agrupa os workers sob o seu mestre e destaca os que estão esperando por você; o painel do dock direito acompanha o status de cada tarefa. Os fluxos de trabalho em etapas executam as etapas em ordem, juntam subtarefas paralelas e podem pausar para aprovação.

[Guia de orquestração →](../guide/mcp-orchestration.md) · [Fluxos de trabalho em etapas →](../114-staged-workflow.md)

</td>
<td width="50%">
  <a href="../guide/mcp-orchestration.md"><img src="../assets/readme-recordings/agent-orchestration.gif" alt="Visão Tasks com dois workers agrupados sob uma sessão mestre" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Perfis de inicialização e provedores

Um perfil de inicialização escolhe o login próprio da CLI, uma conta OAuth ou um relay, além de modelo, esforço de raciocínio, YOLO, servidores MCP e skills. As chaves ficam no chaveiro do sistema; os provedores podem ser importados do cc-switch ou do Magpie.

[Guia de configurações →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/provider-profiles.gif" alt="Edição de um perfil de inicialização do Claude: entrega de MCP, servidores MCP personalizados e salvamento" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub, skills e plugins

Registre servidores MCP compartilhados uma única vez e atribua-os por perfil, diretamente ou pelo **MCP Hub**, uma única entrada `ccpanes-hub` que carrega as ferramentas sob demanda. Instale skills a partir de uma pasta ou de um repositório Git; elas são montadas de forma nativa em cada CLI. Plugins de UI estendem o aplicativo de desktop.

[Skills →](../guide/18-skills.md) · [MCP Hub →](../113-mcp-hub.md) · [Plugins →](../plugins.md)

</td>
<td width="50%">
  <a href="../guide/18-skills.md"><img src="../assets/readme-recordings/skills-and-mcp.gif" alt="Servidores MCP compartilhados e importação de uma pasta de skills para a biblioteca" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Início e retomada

A página inicial lista os agentes detectados e suas versões, as sessões ativas em todos os workspaces e os projetos recentes. Escolha uma sessão para voltar a ela, ou retome uma conversa anterior do Claude ou do Codex a partir da página de nova aba.

[Guia de retomada →](../guide/14-resume.md)

</td>
<td width="50%">
  <a href="../guide/14-resume.md"><img src="../assets/readme-recordings/resume-remote.gif" alt="Página inicial com agentes detectados e sessões ativas" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Arquivos e editor

Navegue pelo projeto, edite no Monaco e visualize Markdown lado a lado, ao lado dos agentes que estão alterando os mesmos arquivos.

[Arquivos e editor →](../guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="../guide/06-files-and-editor.md"><img src="../assets/readme-recordings/files-editor.gif" alt="Explorador, editor Monaco e pré-visualização de Markdown" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git e revisão

Revise diffs da árvore de trabalho ou de branches em todos os repositórios de um workspace, veja as branches no dock direito e gerencie worktrees. Snapshots rotulados do histórico local permitem restaurar os arquivos que os agentes alteraram.

[Git e worktrees →](../guide/07-git-worktree.md) · [Histórico local →](../guide/08-local-history.md)

</td>
<td width="50%">
  <a href="../guide/07-git-worktree.md"><img src="../assets/readme-recordings/git-history.gif" alt="Visão de revisão de alterações com diffs e o painel Git" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Tarefas, memória e busca

As tarefas do projeto (importáveis de issues do GitHub), planos, specs e memória compartilhada ficam ao lado das sessões. `Ctrl+K` busca sessões, workspaces, comandos e configurações.

[Tarefas, diário e memória →](../guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="../guide/09-todo-journal-memory.md"><img src="../assets/readme-recordings/planning-surfaces.gif" alt="TodoList com uma tarefa em foco e o painel de busca Ctrl+K" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Temas e aparência

Dez temas de cores em modo escuro e claro, papéis de parede, material do sistema e fontes de terminal.

[Guia de configurações →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/background-settings.gif" alt="Alternando entre temas de cores em Settings" width="100%" /></a>
</td>
</tr>
</table>

**Também inclui:** um orbe de tarefas e um pet de desktop que mostram qual sessão precisa de você, Agent Chat via ACP e Codex App Server, Bots acessíveis pelo Telegram, uma aba de navegador integrada, ambientes WSL e SSH, ferramentas de PR e CI do GitHub para agentes, scripts de configuração de worktree, manter o computador acordado enquanto os agentes trabalham e estatísticas de uso.

## Acesso móvel e remoto

<p align="center">
  <img src="../assets/readme-recordings/mobile-companion.gif" alt="App de iPhone em modo demo: lista de workspaces, visão de orquestração e um chat de Agent" width="900" />
</p>

O celular e o desktop compartilham as mesmas sessões. O cliente nativo para iPhone:

- **Reajusta o terminal** à largura do celular sem redimensionar o terminal do desktop, e mostra primeiro a saída mais recente.
- **Sincroniza offline** para que as sessões ativas continuem legíveis sem conexão (limite de 1 GB por padrão).
- **Coloca mensagens na fila** enquanto a CLI está ocupada ou o celular está offline, e as envia após reconectar.
- **Notifica você** quando uma sessão termina ou precisa de entrada, e oferece **entrada por voz**, **conversas favoritas**, envio de imagens e arquivos e uma visão de orquestração.

Formas de conexão: o serviço web integrado (a mesma UI em qualquer navegador), descoberta na LAN via Bonjour com pareamento por QR code, e Tailscale (Tailscale Serve opcional com um clique, credenciais guardadas no chaveiro do sistema).

| Cliente | Status |
| --- | --- |
| Navegador | Integrado. Ative em **Settings → Devices & Access**; ele escuta em `127.0.0.1`, a menos que você permita dispositivos da LAN. |
| iPhone / iPad | Clientes nativos em SwiftUI em [`cc-panes-ios/`](../../cc-panes-ios/README.md), compilados com o Xcode; uma versão na App Store está em preparação. O modo demo integrado funciona sem computador. |
| Android | APK na [página de releases](https://github.com/wuxiran/cc-pane/releases/latest); há um cliente nativo em Kotlin em [`cc-panes-android/`](../../cc-panes-android/). |

[Guia web e mobile →](../guide/16-web-and-mobile.md) · [Design multidispositivo →](../111-multi-device.md)

<sub>A gravação do celular usa o modo demo do app com dados de exemplo; a UI do app está atualmente em chinês.</sub>

## CLIs compatíveis

O CC-Panes executa qualquer CLI de terminal. Adaptadores de primeira classe adicionam as integrações abaixo quando a CLI oferece suporte.

| CLI | Comando | Injeção de MCP | Retomada | YOLO | Worker orquestrado |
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

Kiro CLI, Muse Code e fx têm adaptadores de inicialização simples que ainda não foram verificados em instalações reais. Qualquer outra CLI funciona como um terminal comum.

## Início rápido

1. **[Baixe a versão mais recente](https://github.com/wuxiran/cc-pane/releases/latest)**: `.dmg` para macOS, `-setup.exe` ou `.zip` portátil para Windows, `.AppImage` ou `.deb` para Linux. As versões estáveis são atualizadas dentro do app.
2. Instale pelo menos um agente CLI e faça login como de costume; o CC-Panes usa os logins que você já tem.
3. Abra o CC-Panes, crie um workspace, adicione um projeto e inicie uma sessão a partir da página de nova aba.
4. Divida o painel para um segundo agente, ou peça a uma sessão mestre que distribua trabalho para workers.

Primeira vez? Leia o [guia do usuário](../guide/README.md), começando por [Primeiros passos em 5 etapas](../guide/04-getting-started-5-steps.md).

## Arquitetura

```mermaid
flowchart LR
  UI["React UI<br/>(web/)"] --> Desktop["App de desktop<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>serviço web e ponte mobile"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>workspaces, perfis, MCP, tarefas"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>PTYs persistentes"]
  Core --> Adapters["cc-cli-adapters<br/>Claude, Codex, Gemini, ..."]
  Daemon --> CLIs["Agentes CLI"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

A UI em React roda tanto dentro do app de desktop Tauri quanto no navegador. As sessões de terminal ficam em um daemon separado, então sobrevivem ao fechamento da janela. Os agentes se comunicam com o CC-Panes pelo servidor MCP `ccpanes` incluído e pelo `cc-panes-ctl`.

## Perguntas frequentes

<details>
<summary><strong>O CC-Panes substitui o Claude Code ou o Codex?</strong></summary>

Não. Ele executa as CLIs que você já instalou, com seus próprios logins, configurações e histórico de sessões. O CC-Panes adiciona ao redor delas layout, orquestração, MCP e skills compartilhados, e acesso remoto.
</details>

<details>
<summary><strong>Onde meus dados são armazenados? Algo é enviado para um servidor?</strong></summary>

Tudo é armazenado localmente em `~/.cc-panes` (builds de desenvolvimento usam `~/.cc-panes-dev`). As chaves dos provedores vão para o chaveiro do sistema. O serviço web escuta em `127.0.0.1` por padrão. Em **Settings → Privacy** é possível desativar a telemetria dos agentes, ocultar dados da conta para capturas de tela e ocultar segredos antes que as requisições saiam da máquina.
</details>

<details>
<summary><strong>Posso usar com WSL ou com uma máquina remota?</strong></summary>

Sim. Os perfis de inicialização podem ter como alvo ambientes locais, WSL ou SSH. A visão Devices se conecta ao CC-Panes rodando em outro computador, e os terminais SSH podem encaminhar portas de `localhost` para o navegador integrado. Veja [WSL e SSH](../guide/15-wsl-ssh.md).
</details>

<details>
<summary><strong>Como obtenho o app para iPhone?</strong></summary>

Por enquanto, compile-o a partir de [`cc-panes-ios/`](../../cc-panes-ios/README.md) com o Xcode; uma versão na App Store está sendo preparada. Pareie o app com o seu computador pela LAN ou pelo Tailscale.
</details>

<details>
<summary><strong>Mais perguntas</strong></summary>

Veja o [apêndice de perguntas frequentes](../guide/appendix-c-faq.md) e [dados e solução de problemas](../guide/appendix-a-data-and-troubleshooting.md).
</details>

## Comunidade e suporte

- **Issues:** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions:** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **WeChat:** adicione `yemaofeng66` e mencione `CC-Panes chat` ou `CC-Panes bug feedback`.

<p>
  <img src="../assets/images/wechat-group-cc-pane.jpg" alt="Grupo de conversa do CC-Panes no WeChat" width="160" />
  <img src="../assets/images/wechat-bug-feedback.png" alt="Grupo do CC-Panes no WeChat para relatar bugs" width="160" />
</p>

<sub>Esquerda: grupo de conversa · Direita: grupo de relato de bugs. Os QR codes dos grupos mudam periodicamente; se algum tiver expirado, adicione `yemaofeng66`.</sub>

## Contribuindo

Contribuições são bem-vindas. Veja [CONTRIBUTING.md](../../CONTRIBUTING.md) e o [Código de Conduta](../../CODE_OF_CONDUCT.md).

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

Verificações úteis:

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev` usa `com.ccpanes.dev` e `~/.cc-panes-dev/`. Builds de release usam `com.ccpanes.app` e `~/.cc-panes/`.

## Licença

O CC-Panes é software livre e de código aberto sob a [licença MIT](../../LICENSE).

## Agradecimentos

Comunidade e suporte: [Linux.do](https://linux.do) | [Relay hub patrocinador](https://hub.nocannobb.com)

Feito com: [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
