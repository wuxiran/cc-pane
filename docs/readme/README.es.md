<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="../../src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>El centro de mando de escritorio para programar con IA en paralelo.</strong><br />
  Ejecuta Claude Code, Codex, Gemini y otros agentes CLI uno al lado del otro, coordínalos como maestro y workers,<br />
  y sigue cada sesión desde el navegador o el teléfono.
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="Última versión" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="Descargas" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="Licencia: MIT" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="Windows, macOS y Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="Estrellas en GitHub" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | Español | <a href="README.fr.md">Français</a> | <a href="README.pt.md">Português</a></sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>Descargar CC-Panes</ins></a>
  &nbsp;·&nbsp;
  <a href="../assets/video/cc-panes-tour.mp4"><ins>Ver el recorrido de 90 segundos</ins></a>
</h3>

<p align="center">
  <img src="../assets/readme-recordings/readme-hero.gif" alt="Claude Code, Codex y Gemini CLI ejecutándose uno al lado del otro en paneles divididos de CC-Panes" width="960" />
</p>

<p align="center"><sub>Las capturas se grabaron con CC-Panes funcionando sobre un espacio de trabajo de demostración; la salida de los agentes es simulada.</sub></p>

## Por qué CC-Panes

- **Una ventana para todos los agentes.** Terminales reales para Claude Code, Codex, Gemini, Antigravity, Grok, Kimi, Cursor, OpenCode y más, en pestañas y paneles divididos.
- **Trabajo en paralelo que se mantiene ordenado.** Los espacios de trabajo, proyectos y tarjetas de sesión muestran qué se está ejecutando, qué ha terminado y qué necesita tu atención.
- **Orquestación integrada.** Una sesión maestra reparte trabajo a los workers mediante el MCP `ccpanes` incluido, y los flujos de trabajo por etapas esperan tu aprobación entre etapas.
- **Configuración compartida.** Los perfiles de lanzamiento agrupan CLI, credenciales, modelo, servidores MCP, skills y YOLO; una sola biblioteca sirve a todos los agentes.
- **Lejos del escritorio.** El acceso web integrado y los clientes nativos para iPhone, iPad y Android llegan a las mismas sesiones.
- **Local primero y de código abierto.** Los datos se quedan en `~/.cc-panes`; licencia MIT.

## Funciones

<table>
<tr>
<td width="50%" valign="middle">

### Agentes uno al lado del otro

Inicia cualquier CLI detectada desde la página de nueva pestaña y divide los paneles en horizontal o vertical. Las sesiones son PTY reales en un daemon persistente, así que sobreviven a las recargas de la ventana y pueden reanudarse más tarde.

[Terminales y paneles →](../guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="../guide/05-terminal-and-panes.md"><img src="../assets/readme-recordings/terminal-splits.gif" alt="Claude Code, Codex y Gemini iniciados en tres paneles divididos" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Orquestación maestro / worker

Una sesión maestra reparte tareas acotadas a los workers mediante el MCP `ccpanes`. La vista **Tasks** de la barra lateral agrupa los workers bajo su maestro y destaca los que te están esperando; el panel del dock derecho sigue el estado de cada tarea. Los flujos de trabajo por etapas ejecutan las etapas en orden, unen subtareas paralelas y pueden pausarse para pedir aprobación.

[Guía de orquestación →](../guide/mcp-orchestration.md) · [Flujos de trabajo por etapas →](../114-staged-workflow.md)

</td>
<td width="50%">
  <a href="../guide/mcp-orchestration.md"><img src="../assets/readme-recordings/agent-orchestration.gif" alt="Vista Tasks con dos workers agrupados bajo una sesión maestra" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Perfiles de lanzamiento y proveedores

Un perfil de lanzamiento elige el inicio de sesión propio de la CLI, una cuenta OAuth o un relay, además del modelo, el esfuerzo de razonamiento, YOLO, los servidores MCP y las skills. Las claves se guardan en el llavero del sistema; los proveedores pueden importarse desde cc-switch o Magpie.

[Guía de ajustes →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/provider-profiles.gif" alt="Edición de un perfil de lanzamiento de Claude: entrega de MCP, servidores MCP personalizados y guardado" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub, skills y plugins

Registra los servidores MCP compartidos una sola vez y asígnalos por perfil, directamente o a través de **MCP Hub**, una única entrada `ccpanes-hub` que carga las herramientas bajo demanda. Instala skills desde una carpeta o un repositorio Git; se montan de forma nativa en cada CLI. Los plugins de UI amplían la aplicación de escritorio.

[Skills →](../guide/18-skills.md) · [MCP Hub →](../113-mcp-hub.md) · [Plugins →](../plugins.md)

</td>
<td width="50%">
  <a href="../guide/18-skills.md"><img src="../assets/readme-recordings/skills-and-mcp.gif" alt="Servidores MCP compartidos e importación de una carpeta de skills a la biblioteca" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Inicio y reanudación

La página de inicio muestra los agentes detectados y sus versiones, las sesiones activas de todos los espacios de trabajo y los proyectos recientes. Elige una sesión para volver a ella, o reanuda una conversación anterior de Claude o Codex desde la página de nueva pestaña.

[Guía de reanudación →](../guide/14-resume.md)

</td>
<td width="50%">
  <a href="../guide/14-resume.md"><img src="../assets/readme-recordings/resume-remote.gif" alt="Página de inicio con agentes detectados y sesiones activas" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Archivos y editor

Explora el proyecto, edita en Monaco y previsualiza Markdown en paralelo, junto a los agentes que están modificando esos mismos archivos.

[Archivos y editor →](../guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="../guide/06-files-and-editor.md"><img src="../assets/readme-recordings/files-editor.gif" alt="Explorador, editor Monaco y vista previa de Markdown" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git y revisión

Revisa los diffs del árbol de trabajo o de ramas en todos los repositorios de un espacio de trabajo, consulta las ramas en el dock derecho y gestiona worktrees. Las instantáneas etiquetadas del historial local te permiten restaurar los archivos que tocaron los agentes.

[Git y worktrees →](../guide/07-git-worktree.md) · [Historial local →](../guide/08-local-history.md)

</td>
<td width="50%">
  <a href="../guide/07-git-worktree.md"><img src="../assets/readme-recordings/git-history.gif" alt="Vista de revisión de cambios con diffs y el panel de Git" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Tareas pendientes, memoria y búsqueda

Las tareas pendientes del proyecto (importables desde issues de GitHub), los planes, las specs y la memoria compartida están junto a las sesiones. `Ctrl+K` busca sesiones, espacios de trabajo, comandos y ajustes.

[Tareas, diario y memoria →](../guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="../guide/09-todo-journal-memory.md"><img src="../assets/readme-recordings/planning-surfaces.gif" alt="TodoList con una tarea en foco y el panel de búsqueda Ctrl+K" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Temas y apariencia

Diez temas de color en modo oscuro y claro, fondos de pantalla, material del sistema y fuentes de terminal.

[Guía de ajustes →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/background-settings.gif" alt="Cambio entre temas de color en Settings" width="100%" /></a>
</td>
</tr>
</table>

**También incluye:** un orbe de tareas y una mascota de escritorio que indican qué sesión te necesita, Agent Chat sobre ACP y Codex App Server, Bots accesibles desde Telegram, una pestaña de navegador integrada, entornos WSL y SSH, herramientas de PR y CI de GitHub para agentes, scripts de configuración de worktrees, mantener el equipo despierto mientras trabajan los agentes y estadísticas de uso.

## Acceso móvil y remoto

<p align="center">
  <img src="../assets/readme-recordings/mobile-companion.gif" alt="App de iPhone en modo demo: lista de espacios de trabajo, vista de orquestación y un chat de Agent" width="900" />
</p>

El teléfono y el escritorio comparten las mismas sesiones. El cliente nativo para iPhone:

- **Reajusta el terminal** al ancho del teléfono sin cambiar el tamaño del terminal del escritorio, y muestra primero la salida más reciente.
- **Sincroniza sin conexión** para que las sesiones activas sigan siendo legibles sin red (límite de 1 GB por defecto).
- **Pone en cola los mensajes** mientras la CLI está ocupada o el teléfono está sin conexión, y los envía al reconectarse.
- **Te avisa** cuando una sesión termina o necesita una respuesta, y admite **entrada por voz**, **conversaciones favoritas**, subida de imágenes y archivos, y una vista de orquestación.

Formas de conectarse: el servicio web integrado (la misma UI en cualquier navegador), descubrimiento en LAN mediante Bonjour con emparejamiento por código QR, y Tailscale (Tailscale Serve opcional con un clic, credenciales guardadas en el llavero del sistema).

| Cliente | Estado |
| --- | --- |
| Navegador | Integrado. Actívalo en **Settings → Devices & Access**; escucha en `127.0.0.1` salvo que permitas dispositivos de la LAN. |
| iPhone / iPad | Clientes nativos en SwiftUI en [`cc-panes-ios/`](../../cc-panes-ios/README.md), compilados con Xcode; se está preparando una versión para la App Store. El modo demo integrado funciona sin ordenador. |
| Android | APK en la [página de versiones](https://github.com/wuxiran/cc-pane/releases/latest); hay un cliente nativo en Kotlin en [`cc-panes-android/`](../../cc-panes-android/). |

[Guía web y móvil →](../guide/16-web-and-mobile.md) · [Diseño multidispositivo →](../111-multi-device.md)

<sub>La grabación del teléfono usa el modo demo de la app con datos de ejemplo; la UI de la app está actualmente en chino.</sub>

## CLI compatibles

CC-Panes ejecuta cualquier CLI de terminal. Los adaptadores de primera clase añaden las integraciones siguientes cuando la CLI las admite.

| CLI | Comando | Inyección de MCP | Reanudar | YOLO | Worker orquestado |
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

Kiro CLI, Muse Code y fx tienen adaptadores de lanzamiento simple que todavía no se han verificado en instalaciones reales. Cualquier otra CLI funciona como un terminal normal.

## Inicio rápido

1. **[Descarga la última versión](https://github.com/wuxiran/cc-pane/releases/latest)**: `.dmg` para macOS, `-setup.exe` o `.zip` portátil para Windows, `.AppImage` o `.deb` para Linux. Las versiones estables se actualizan desde la propia app.
2. Instala al menos un agente CLI e inicia sesión como siempre; CC-Panes usa tus inicios de sesión existentes.
3. Abre CC-Panes, crea un espacio de trabajo, añade un proyecto e inicia una sesión desde la página de nueva pestaña.
4. Divide el panel para un segundo agente, o pide a una sesión maestra que reparta trabajo entre workers.

¿Es tu primera vez? Lee la [guía de usuario](../guide/README.md), empezando por [Primeros pasos en 5 pasos](../guide/04-getting-started-5-steps.md).

## Arquitectura

```mermaid
flowchart LR
  UI["React UI<br/>(web/)"] --> Desktop["App de escritorio<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>servicio web y puente móvil"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>espacios de trabajo, perfiles, MCP, tareas"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>PTY persistentes"]
  Core --> Adapters["cc-cli-adapters<br/>Claude, Codex, Gemini, ..."]
  Daemon --> CLIs["Agentes CLI"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

La UI de React se ejecuta tanto dentro de la app de escritorio Tauri como en el navegador. Las sesiones de terminal viven en un daemon independiente, así que sobreviven a la ventana. Los agentes se comunican con CC-Panes a través del servidor MCP `ccpanes` incluido y de `cc-panes-ctl`.

## Preguntas frecuentes

<details>
<summary><strong>¿CC-Panes sustituye a Claude Code o a Codex?</strong></summary>

No. Ejecuta las CLI que tienes instaladas, con sus propios inicios de sesión, configuración e historial de sesiones. CC-Panes añade a su alrededor diseño de paneles, orquestación, MCP y skills compartidos, y acceso remoto.
</details>

<details>
<summary><strong>¿Dónde se guardan mis datos? ¿Se envía algo a un servidor?</strong></summary>

Todo se guarda localmente en `~/.cc-panes` (las compilaciones de desarrollo usan `~/.cc-panes-dev`). Las claves de los proveedores van al llavero del sistema. El servicio web escucha en `127.0.0.1` por defecto. En **Settings → Privacy** puedes desactivar la telemetría de los agentes, ocultar los datos de la cuenta para capturas de pantalla y ocultar secretos antes de que las peticiones salgan del equipo.
</details>

<details>
<summary><strong>¿Puedo usarlo con WSL o con una máquina remota?</strong></summary>

Sí. Los perfiles de lanzamiento pueden apuntar a entornos locales, WSL o SSH. La vista Devices se conecta a CC-Panes ejecutándose en otro ordenador, y los terminales SSH pueden reenviar puertos de `localhost` al navegador integrado. Consulta [WSL y SSH](../guide/15-wsl-ssh.md).
</details>

<details>
<summary><strong>¿Cómo consigo la app para iPhone?</strong></summary>

Por ahora, compílala desde [`cc-panes-ios/`](../../cc-panes-ios/README.md) con Xcode; se está preparando una versión para la App Store. Empareja la app con tu ordenador por LAN o Tailscale.
</details>

<details>
<summary><strong>Más preguntas</strong></summary>

Consulta el [apéndice de preguntas frecuentes](../guide/appendix-c-faq.md) y [datos y solución de problemas](../guide/appendix-a-data-and-troubleshooting.md).
</details>

## Comunidad y soporte

- **Issues:** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions:** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **WeChat:** añade a `yemaofeng66` e indica `CC-Panes chat` o `CC-Panes bug feedback`.

<p>
  <img src="../assets/images/wechat-group-cc-pane.jpg" alt="Grupo de conversación de CC-Panes en WeChat" width="160" />
  <img src="../assets/images/wechat-bug-feedback.png" alt="Grupo de WeChat de CC-Panes para reportar errores" width="160" />
</p>

<sub>Izquierda: grupo de conversación · Derecha: grupo para reportar errores. Los códigos QR de los grupos cambian periódicamente; si uno ha caducado, añade a `yemaofeng66`.</sub>

## Contribuir

Las contribuciones son bienvenidas. Consulta [CONTRIBUTING.md](../../CONTRIBUTING.md) y el [Código de conducta](../../CODE_OF_CONDUCT.md).

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

Comprobaciones útiles:

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev` usa `com.ccpanes.dev` y `~/.cc-panes-dev/`. Las compilaciones de release usan `com.ccpanes.app` y `~/.cc-panes/`.

## Licencia

CC-Panes es software libre y de código abierto bajo la [licencia MIT](../../LICENSE).

## Agradecimientos

Comunidad y soporte: [Linux.do](https://linux.do) | [Relay hub patrocinador](https://hub.nocannobb.com)

Construido con: [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
