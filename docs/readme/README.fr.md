<h1 align="center">
  <a href="https://github.com/wuxiran/cc-pane"><img src="../../src-tauri/icons/icon.png" alt="CC-Panes" width="64" valign="middle" /></a> CC-Panes
</h1>

<p align="center">
  <strong>Le centre de commande de bureau pour coder en parallèle avec l'IA.</strong><br />
  Lancez Claude Code, Codex, Gemini et d'autres agents CLI côte à côte, orchestrez-les en maître et workers,<br />
  et suivez chaque session depuis votre navigateur ou votre téléphone.
</p>

<p align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><img src="https://img.shields.io/github/v/release/wuxiran/cc-pane?display_name=tag&amp;sort=semver" alt="Dernière version" /></a>
  <a href="https://github.com/wuxiran/cc-pane/releases"><img src="https://img.shields.io/github/downloads/wuxiran/cc-pane/total?label=downloads&amp;color=success" alt="Téléchargements" /></a>
  <a href="../../LICENSE"><img src="https://img.shields.io/badge/license-MIT-08C?style=flat" alt="Licence : MIT" /></a>
  <img src="https://img.shields.io/badge/Windows%20%7C%20macOS%20%7C%20Linux-4493F8?style=flat" alt="Windows, macOS et Linux" />
  <a href="https://github.com/wuxiran/cc-pane/stargazers"><img src="https://img.shields.io/github/stars/wuxiran/cc-pane?style=flat" alt="Étoiles GitHub" /></a>
</p>

<p align="center">
  <sub><a href="../../README.md">English</a> | <a href="README.zh-CN.md">简体中文</a> | <a href="README.ja.md">日本語</a> | <a href="README.ko.md">한국어</a> | <a href="README.es.md">Español</a> | Français | <a href="README.pt.md">Português</a></sub>
</p>

<h3 align="center">
  <a href="https://github.com/wuxiran/cc-pane/releases/latest"><ins>Télécharger CC-Panes</ins></a>
  &nbsp;·&nbsp;
  <a href="../assets/video/cc-panes-tour.mp4"><ins>Voir la visite de 90 secondes</ins></a>
</h3>

<p align="center">
  <img src="../assets/readme-recordings/readme-hero.gif" alt="Claude Code, Codex et Gemini CLI exécutés côte à côte dans les panneaux divisés de CC-Panes" width="960" />
</p>

<p align="center"><sub>Les captures proviennent de CC-Panes exécuté sur un espace de travail de démonstration ; la sortie des agents est simulée.</sub></p>

## Pourquoi CC-Panes

- **Une seule fenêtre pour tous les agents.** De vrais terminaux pour Claude Code, Codex, Gemini, Antigravity, Grok, Kimi, Cursor, OpenCode et d'autres, en onglets et en panneaux divisés.
- **Du travail en parallèle qui reste organisé.** Les espaces de travail, projets et cartes de session montrent ce qui tourne, ce qui est terminé et ce qui attend votre intervention.
- **Orchestration intégrée.** Une session maître répartit le travail entre des workers via le MCP `ccpanes` fourni, et les workflows par étapes attendent votre validation entre deux étapes.
- **Configuration partagée.** Les profils de lancement regroupent CLI, identifiants, modèle, serveurs MCP, skills et YOLO ; une seule bibliothèque sert tous les agents.
- **Loin du bureau.** L'accès web intégré et les clients natifs iPhone, iPad et Android rejoignent les mêmes sessions.
- **Local d'abord et open source.** Les données restent dans `~/.cc-panes` ; licence MIT.

## Fonctionnalités

<table>
<tr>
<td width="50%" valign="middle">

### Agents côte à côte

Lancez n'importe quelle CLI détectée depuis la page Nouvel onglet et divisez les panneaux horizontalement ou verticalement. Les sessions sont de vrais PTY dans un daemon persistant : elles survivent aux rechargements de la fenêtre et peuvent être reprises plus tard.

[Terminaux et panneaux →](../guide/05-terminal-and-panes.md)

</td>
<td width="50%">
  <a href="../guide/05-terminal-and-panes.md"><img src="../assets/readme-recordings/terminal-splits.gif" alt="Claude Code, Codex et Gemini lancés dans trois panneaux divisés" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Orchestration maître / worker

Une session maître confie des tâches délimitées à des workers via le MCP `ccpanes`. La vue **Tasks** de la barre latérale regroupe les workers sous leur maître et fait remonter ceux qui vous attendent ; le panneau du dock droit suit l'état de chaque tâche. Les workflows par étapes exécutent les étapes dans l'ordre, rassemblent les sous-tâches parallèles et peuvent se mettre en pause pour validation.

[Guide d'orchestration →](../guide/mcp-orchestration.md) · [Workflows par étapes →](../114-staged-workflow.md)

</td>
<td width="50%">
  <a href="../guide/mcp-orchestration.md"><img src="../assets/readme-recordings/agent-orchestration.gif" alt="Vue Tasks avec deux workers regroupés sous une session maître" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Profils de lancement et fournisseurs

Un profil de lancement choisit la connexion propre à la CLI, un compte OAuth ou un relais, ainsi que le modèle, l'effort de raisonnement, YOLO, les serveurs MCP et les skills. Les clés sont stockées dans le trousseau du système ; les fournisseurs peuvent être importés depuis cc-switch ou Magpie.

[Guide des paramètres →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/provider-profiles.gif" alt="Modification d'un profil de lancement Claude : distribution MCP, serveurs MCP personnalisés et enregistrement" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### MCP Hub, skills et plugins

Enregistrez une seule fois les serveurs MCP partagés et attribuez-les par profil, directement ou via **MCP Hub**, une entrée `ccpanes-hub` unique qui charge les outils à la demande. Installez des skills depuis un dossier ou un dépôt Git ; ils sont montés nativement pour chaque CLI. Les plugins d'interface étendent l'application de bureau.

[Skills →](../guide/18-skills.md) · [MCP Hub →](../113-mcp-hub.md) · [Plugins →](../plugins.md)

</td>
<td width="50%">
  <a href="../guide/18-skills.md"><img src="../assets/readme-recordings/skills-and-mcp.gif" alt="Serveurs MCP partagés et import d'un dossier de skills dans la bibliothèque" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Accueil et reprise

La page d'accueil liste les agents détectés et leurs versions, les sessions actives de tous les espaces de travail et les projets récents. Choisissez une session pour y revenir, ou reprenez une ancienne conversation Claude ou Codex depuis la page Nouvel onglet.

[Guide de reprise →](../guide/14-resume.md)

</td>
<td width="50%">
  <a href="../guide/14-resume.md"><img src="../assets/readme-recordings/resume-remote.gif" alt="Page d'accueil avec les agents détectés et les sessions actives" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Fichiers et éditeur

Parcourez le projet, éditez dans Monaco et prévisualisez le Markdown côte à côte, à côté des agents qui modifient ces mêmes fichiers.

[Fichiers et éditeur →](../guide/06-files-and-editor.md)

</td>
<td width="50%">
  <a href="../guide/06-files-and-editor.md"><img src="../assets/readme-recordings/files-editor.gif" alt="Explorateur, éditeur Monaco et aperçu Markdown" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Git et revue

Passez en revue les diffs de l'arbre de travail ou des branches dans tous les dépôts d'un espace de travail, consultez les branches dans le dock droit et gérez les worktrees. Des instantanés d'historique local étiquetés permettent de restaurer les fichiers modifiés par les agents.

[Git et worktrees →](../guide/07-git-worktree.md) · [Historique local →](../guide/08-local-history.md)

</td>
<td width="50%">
  <a href="../guide/07-git-worktree.md"><img src="../assets/readme-recordings/git-history.gif" alt="Vue de revue des modifications avec les diffs et le panneau Git" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Tâches, mémoire et recherche

Les tâches du projet (importables depuis les issues GitHub), les plans, les specs et la mémoire partagée se trouvent à côté des sessions. `Ctrl+K` recherche dans les sessions, les espaces de travail, les commandes et les paramètres.

[Tâches, journal et mémoire →](../guide/09-todo-journal-memory.md)

</td>
<td width="50%">
  <a href="../guide/09-todo-journal-memory.md"><img src="../assets/readme-recordings/planning-surfaces.gif" alt="TodoList avec une tâche en focus et le panneau de recherche Ctrl+K" width="100%" /></a>
</td>
</tr>
<tr>
<td width="50%" valign="middle">

### Thèmes et apparence

Dix thèmes de couleur en sombre et en clair, fonds d'écran, matériau système et polices de terminal.

[Guide des paramètres →](../guide/10-settings.md)

</td>
<td width="50%">
  <a href="../guide/10-settings.md"><img src="../assets/readme-recordings/background-settings.gif" alt="Changement de thème de couleur dans Settings" width="100%" /></a>
</td>
</tr>
</table>

**Également inclus :** un orbe de tâches et un compagnon de bureau qui indiquent quelle session a besoin de vous, Agent Chat via ACP et Codex App Server, des Bots accessibles depuis Telegram, un onglet de navigateur intégré, les environnements WSL et SSH, des outils GitHub PR et CI pour les agents, des scripts de configuration de worktree, le maintien en éveil pendant que les agents travaillent et des statistiques d'utilisation.

## Accès mobile et à distance

<p align="center">
  <img src="../assets/readme-recordings/mobile-companion.gif" alt="App iPhone en mode démo : liste des espaces de travail, vue d'orchestration et chat Agent" width="900" />
</p>

Le téléphone et l'ordinateur partagent les mêmes sessions. Le client iPhone natif :

- **Remet en forme le terminal** à la largeur du téléphone sans redimensionner le terminal du bureau, et affiche d'abord la sortie la plus récente.
- **Synchronise hors ligne** pour que les sessions actives restent lisibles sans connexion (plafond de 1 Go par défaut).
- **Met les messages en file d'attente** lorsque la CLI est occupée ou que le téléphone est hors ligne, et les envoie après la reconnexion.
- **Vous avertit** lorsqu'une session se termine ou attend une saisie, et prend en charge la **saisie vocale**, les **conversations favorites**, l'envoi d'images et de fichiers, ainsi qu'une vue d'orchestration.

Moyens de connexion : le service web intégré (la même interface dans n'importe quel navigateur), la découverte sur le réseau local via Bonjour avec appairage par QR code, et Tailscale (Tailscale Serve en un clic en option, identifiants conservés dans le trousseau du système).

| Client | État |
| --- | --- |
| Navigateur | Intégré. Activez-le dans **Settings → Devices & Access** ; il écoute sur `127.0.0.1` sauf si vous autorisez les appareils du réseau local. |
| iPhone / iPad | Clients SwiftUI natifs dans [`cc-panes-ios/`](../../cc-panes-ios/README.md), compilés avec Xcode ; une version App Store est en préparation. Un mode démo intégré fonctionne sans ordinateur. |
| Android | APK sur la [page des versions](https://github.com/wuxiran/cc-pane/releases/latest) ; un client Kotlin natif se trouve dans [`cc-panes-android/`](../../cc-panes-android/). |

[Guide web et mobile →](../guide/16-web-and-mobile.md) · [Conception multi-appareils →](../111-multi-device.md)

<sub>L'enregistrement du téléphone utilise le mode démo de l'app avec des données d'exemple ; l'interface de l'app est actuellement en chinois.</sub>

## CLI prises en charge

CC-Panes exécute n'importe quelle CLI de terminal. Les adaptateurs de premier plan ajoutent les intégrations ci-dessous lorsque la CLI les prend en charge.

| CLI | Commande | Injection MCP | Reprise | YOLO | Worker orchestré |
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

Kiro CLI, Muse Code et fx disposent d'adaptateurs de lancement simple qui n'ont pas encore été vérifiés sur de vraies installations. Toute autre CLI fonctionne comme un terminal ordinaire.

## Démarrage rapide

1. **[Téléchargez la dernière version](https://github.com/wuxiran/cc-pane/releases/latest)** : `.dmg` pour macOS, `-setup.exe` ou `.zip` portable pour Windows, `.AppImage` ou `.deb` pour Linux. Les versions stables se mettent à jour dans l'application.
2. Installez au moins un agent CLI et connectez-vous comme d'habitude ; CC-Panes utilise vos connexions existantes.
3. Ouvrez CC-Panes, créez un espace de travail, ajoutez un projet et démarrez une session depuis la page Nouvel onglet.
4. Divisez le panneau pour un deuxième agent, ou demandez à une session maître de répartir le travail entre des workers.

Vous débutez ? Lisez le [guide utilisateur](../guide/README.md), en commençant par [Démarrer en 5 étapes](../guide/04-getting-started-5-steps.md).

## Architecture

```mermaid
flowchart LR
  UI["React UI<br/>(web/)"] --> Desktop["Application de bureau<br/>Tauri 2 (src-tauri)"]
  UI --> Web["cc-panes-web<br/>service web et passerelle mobile"]
  Phone["iPhone / iPad / Android"] --> Web
  Desktop --> Core["cc-panes-core<br/>espaces de travail, profils, MCP, tâches"]
  Web --> Core
  Core --> Daemon["cc-panes-daemon<br/>PTY persistants"]
  Core --> Adapters["cc-cli-adapters<br/>Claude, Codex, Gemini, ..."]
  Daemon --> CLIs["Agents CLI"]
  Adapters --> CLIs
  CLIs -. "ccpanes MCP" .-> Core
```

L'interface React s'exécute à la fois dans l'application de bureau Tauri et dans le navigateur. Les sessions de terminal vivent dans un daemon distinct et survivent donc à la fenêtre. Les agents communiquent avec CC-Panes via le serveur MCP `ccpanes` fourni et `cc-panes-ctl`.

## FAQ

<details>
<summary><strong>CC-Panes remplace-t-il Claude Code ou Codex ?</strong></summary>

Non. Il exécute les CLI que vous avez installées, avec leurs propres connexions, configuration et historique de sessions. CC-Panes ajoute autour d'elles la disposition, l'orchestration, le MCP et les skills partagés, et l'accès à distance.
</details>

<details>
<summary><strong>Où sont stockées mes données ? Quelque chose est-il envoyé à un serveur ?</strong></summary>

Tout est stocké localement dans `~/.cc-panes` (les builds de développement utilisent `~/.cc-panes-dev`). Les clés des fournisseurs vont dans le trousseau du système. Le service web écoute sur `127.0.0.1` par défaut. **Settings → Privacy** permet de désactiver la télémétrie des agents, de masquer les informations de compte pour les captures d'écran et de masquer les secrets avant que les requêtes ne quittent la machine.
</details>

<details>
<summary><strong>Puis-je l'utiliser avec WSL ou une machine distante ?</strong></summary>

Oui. Les profils de lancement peuvent cibler des environnements locaux, WSL ou SSH. La vue Devices se connecte à CC-Panes exécuté sur un autre ordinateur, et les terminaux SSH peuvent rediriger des ports `localhost` vers le navigateur intégré. Voir [WSL et SSH](../guide/15-wsl-ssh.md).
</details>

<details>
<summary><strong>Comment obtenir l'app iPhone ?</strong></summary>

Pour l'instant, compilez-la depuis [`cc-panes-ios/`](../../cc-panes-ios/README.md) avec Xcode ; une version App Store est en préparation. Appairez-la avec votre ordinateur via le réseau local ou Tailscale.
</details>

<details>
<summary><strong>Autres questions</strong></summary>

Consultez l'[annexe FAQ](../guide/appendix-c-faq.md) et [données et dépannage](../guide/appendix-a-data-and-troubleshooting.md).
</details>

## Communauté et support

- **Issues :** [github.com/wuxiran/cc-pane/issues](https://github.com/wuxiran/cc-pane/issues)
- **Discussions :** [github.com/wuxiran/cc-pane/discussions](https://github.com/wuxiran/cc-pane/discussions)
- **WeChat :** ajoutez `yemaofeng66` en mentionnant `CC-Panes chat` ou `CC-Panes bug feedback`.

<p>
  <img src="../assets/images/wechat-group-cc-pane.jpg" alt="Groupe de discussion WeChat de CC-Panes" width="160" />
  <img src="../assets/images/wechat-bug-feedback.png" alt="Groupe WeChat de CC-Panes pour signaler des bugs" width="160" />
</p>

<sub>À gauche : groupe de discussion · À droite : groupe de signalement de bugs. Les QR codes des groupes changent régulièrement ; si l'un a expiré, ajoutez plutôt `yemaofeng66`.</sub>

## Contribuer

Les contributions sont les bienvenues. Consultez [CONTRIBUTING.md](../../CONTRIBUTING.md) et le [Code de conduite](../../CODE_OF_CONDUCT.md).

```bash
git clone https://github.com/wuxiran/cc-pane.git
cd cc-pane
npm install
npm run tauri:dev
```

Vérifications utiles :

```bash
npx tsc --noEmit
npm run build
npm run test:run
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

`npm run tauri:dev` utilise `com.ccpanes.dev` et `~/.cc-panes-dev/`. Les builds de release utilisent `com.ccpanes.app` et `~/.cc-panes/`.

## Licence

CC-Panes est un logiciel libre et open source sous [licence MIT](../../LICENSE).

## Remerciements

Communauté et support : [Linux.do](https://linux.do) | [Relay hub sponsor](https://hub.nocannobb.com)

Construit avec : [Claude Code](https://docs.anthropic.com/en/docs/claude-code) | [Tauri](https://tauri.app/) | [xterm.js](https://xtermjs.org/) | [portable-pty](https://github.com/wez/wezterm/tree/main/pty) | [Allotment](https://github.com/johnwalley/allotment) | [shadcn/ui](https://ui.shadcn.com/)
