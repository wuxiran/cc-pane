//! DeepSeek Harness（dsh）实例托管服务
//!
//! 一个托管 home（`<data>/dsh-home`）、一个 `dsh web` 进程服务所有 dsh 标签，
//! Agent Chat 的 ACP 进程也用同一个 home（会话互通、插件装一次处处可用）。
//! 用户自己的 dsh 环境经一次性询问后与托管 home 双向同步，见 `home` / `sync`。
//! 形态背景与单写者约束见 `models::dsh` 与 docs/91 §12。

mod acp;
mod home;
mod hooks;
mod node_runtime;
mod provider_mapping;
mod sync;

pub use acp::DshAcpLaunch;
pub use home::{detect_user_home, looks_like_dsh_home, DshLinkDecision, DshLinkState};
pub use node_runtime::{resolve_dsh_command, DshCommand};

use crate::models::dsh::{DshInstance, DshLaunchSpec, DshSyncSummary};
use crate::models::provider::Provider;
#[cfg(windows)]
use crate::utils::no_window_command;
use crate::utils::AppPaths;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use sync::HOOK_BRIDGE_PACKAGES;
use tracing::{debug, info, warn};

/// 等待 dsh 打印启动 URL 的上限。实测冷启动 <10s（含 profile 首次初始化）。
const STARTUP_TIMEOUT: Duration = Duration::from_secs(60);

/// SIGTERM 之后等它自己收摊的时长。dsh 给插件树 5 秒 dispose，留一点余量。
const GRACEFUL_STOP_TIMEOUT: Duration = Duration::from_secs(7);

/// 后台同步的节拍。只 stat 白名单里的少量文件，变了才读与写；pnpm 只在清单变化时跑。
const SYNC_TICK: Duration = Duration::from_secs(90);

/// 最近一次 dsh 活动（起 web、准备 ACP）之后多久内后台同步仍保持运转。
const SYNC_ACTIVE_WINDOW: Duration = Duration::from_secs(15 * 60);

/// web 实例在注册表与 orchestrator 里的键。整个托管 home 只有一个 web 进程，
/// 所以它是常量；保留字段只为不改 `dsh:<key>:<session>` 这类既有寻址格式。
pub const SHARED_WEB_KEY: &str = "shared";

/// 注入行的 id 前缀。用同一前缀是为了让 `--dump-config` 里我们插的行一眼可辨，
/// 也便于将来做「只清理我们自己插的行」。
const CCPANES_MCP_ROW_ID: &str = "ccpanes-mcp";
const CCPANES_SKILLS_ROW_ID: &str = "ccpanes-skills";
const CCPANES_HOOKS_ROW_ID: &str = "ccpanes-hooks";

/// dsh 子进程的工作目录。**绝不继承宿主 cwd**。
///
/// dsh 把调用目录当默认工作空间根。继承来的 cwd 是宿主进程的——而 `tauri dev`
/// 从 `src-tauri/` 执行 `cargo run`，于是 dev 下 dsh 的工作空间根变成 `src-tauri`，
/// 恰好是 tauri dev watcher 盯着的目录。实测打开一次 DSH 标签就在 src-tauri 全树
/// 激起 415 个 FS 事件，watcher 判为「文件变了」直接杀进程重建，表现为「一打开
/// 页面就闪退重启」。日志报的是 `build.rs changed`，但那只是目录遍历的第一个
/// 条目（tauri-cli 取 `paths.first()` 打日志），与 build.rs 本身无关——这条误导
/// 曾让排查跑偏很久。
///
/// 与 `spawn_pty` 对无效 cwd 的处理是同一条规矩（见 CLAUDE.md 的 portable-pty
/// gotcha）：静默回退到一个「看着合理」的目录，会让进程在错误的地方干活且无人
/// 察觉。这里宁可落到 `$DSH_HOME` 也不继承。
fn resolve_launch_cwd(spec: &DshLaunchSpec, home: &Path) -> PathBuf {
    let usable = |dir: &String| -> Option<PathBuf> {
        let path = Path::new(dir);
        if path.is_dir() {
            Some(path.to_path_buf())
        } else {
            warn!(dir = %dir, "dsh launch dir is not a directory, skipping");
            None
        }
    };

    if let Some(dir) = spec.project_dir.as_ref().and_then(usable) {
        return dir;
    }
    if let Some(dir) = spec.workspace_path.as_ref().and_then(usable) {
        return dir;
    }

    // `$DSH_HOME` 一定存在（`write_launch_materials` 已建好）且在仓库之外，
    // 是这里唯一安全的兜底。降级必须可见，否则用户只会看到「dsh 的工作空间根
    // 莫名其妙」而无从查起。
    warn!(
        dsh_home = %home.display(),
        "dsh has no usable project_dir or workspace_path; falling back to $DSH_HOME as cwd"
    );
    home.to_path_buf()
}

/// 某个插件包在 profile 里的落点。`dsh plugin add` 经 pnpm 装到这里。
fn hook_package_dir(home: &Path, package: &str) -> PathBuf {
    let mut dir = home.join("profiles").join("web").join("node_modules");
    for segment in package.split('/') {
        dir = dir.join(segment);
    }
    dir
}

/// 要装的包规格：知道 dsh 版本就钉到同版本（见 `ensure_hook_bridge_installed`）。
fn hook_package_spec(package: &str, dsh_version: Option<&str>) -> String {
    match dsh_version {
        Some(version) => format!("{package}@{version}"),
        None => package.to_string(),
    }
}

/// 该包是否已装且（已知 dsh 版本时）版本一致。
fn hook_package_current(home: &Path, package: &str, dsh_version: Option<&str>) -> bool {
    let dir = hook_package_dir(home, package);
    let Some(wanted) = dsh_version else {
        return dir.is_dir();
    };
    std::fs::read_to_string(dir.join("package.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|json| json.get("version")?.as_str().map(str::to_string))
        .is_some_and(|installed| installed == wanted)
}

struct DshRuntime {
    /// 我们 spawn 的进程。接管的（上一次 CC-Panes 留下、仍在跑的）实例没有 `Child`，
    /// 只有 pid。
    child: Option<Child>,
    instance: DshInstance,
    /// 正在看着这个实例的标签。空了才真停进程。
    ///
    /// 所有 dsh 标签共享一个实例，所以停止必须按引用计数，
    /// 否则关掉一个标签就会把其他标签的画面掐掉。
    tabs: std::collections::HashSet<String>,
}

/// 落在 `<data>/dsh-overlay/web-instance.json` 的实例登记，供下一次启动接管。
#[derive(serde::Serialize, serde::Deserialize)]
struct InstanceRecord {
    pid: u32,
    port: u16,
    url: String,
    home: String,
}

pub struct DshService {
    data_dir: PathBuf,
    /// 唯一的托管 `$DSH_HOME`：`<data>/dsh-home`。web 窗格与 Agent Chat 共用。
    managed_home: PathBuf,
    /// CC-Panes 每次启动的注入材料（patch、hooks.json、实例登记）。
    /// **不在任何一个 home 里**——同步因此不可能把它们带进用户的 `~/.dsh`。
    overlay_dir: PathBuf,
    /// 解析好的 dsh 启动方式（含满足 `engines.node` 的 Node），None 表示尚未解析。
    /// 只缓存成功结果：用户装好新 Node 后不必重启 CC-Panes。
    command: Mutex<Option<(Option<String>, DshCommand)>>,
    /// 注册表。只会有一个键（[`SHARED_WEB_KEY`]）：storage-json 是单写者模型，
    /// 一个 home 只能有一个 web 进程（见 `models::dsh`）。保留 map 形态是为了
    /// 「换 key 时回收旧引用」这条防御逻辑仍然成立。
    running: Mutex<HashMap<String, DshRuntime>>,
    /// 启动闸门。**web 实例的启动必须串行**。
    ///
    /// 只靠 `running` 的锁不够：那把锁在「查到没有实例」之后就释放了，spawn
    /// 与回填是无锁段。两个标签同时开会双双查空、各起一个进程，于是同一个
    /// `$DSH_HOME` 被两个进程持有——正是 `storage-json` 单写者模型最怕的场景
    /// （静默丢数据）。实测复现过：同一秒两条 `dsh instance started`。
    ///
    /// 用独立的锁而非扩大 `running` 的持锁范围：spawn 要等 dsh 打印监听地址
    /// （冷启动可达数秒），期间若占着 `running` 的锁，`list`/`get`/`stop` 全被堵住。
    starting: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// 同步一次只跑一轮（启动、停止、后台节拍、手动关联都可能同时触发）。
    sync_gate: Mutex<()>,
    /// 最近一次 dsh 活动，后台同步据此决定要不要醒。
    last_activity: Mutex<Option<Instant>>,
}

/// 把工作空间路径折成一个稳定、可作文件名的键（ACP 的 overlay 按它分文件）。
///
/// 同一路径必须恒等映射，因此先做大小写与分隔符归一，再取哈希前 16 位；
/// 保留一段可读前缀方便排障。
fn workspace_key(workspace_path: Option<&str>) -> String {
    use sha2::{Digest, Sha256};
    let Some(raw) = workspace_path.filter(|p| !p.trim().is_empty()) else {
        return "default".to_string();
    };
    // 顺序要紧：先统一分隔符、再削尾、最后小写。`trim_end_matches` 必须在
    // 分隔符归一**之后**，否则 `...\cc-book`（尾部反斜杠已成 `/`）与
    // `...cc-book/` 会算出两个哈希。
    let normalized = raw.replace('\\', "/");
    let normalized = normalized.trim_end_matches('/').to_lowercase();
    let digest = Sha256::digest(normalized.as_bytes());
    let hash = digest
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let label: String = normalized
        .rsplit('/')
        .find(|seg| !seg.is_empty())
        .unwrap_or("ws")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(24)
        .collect();
    if label.is_empty() {
        hash
    } else {
        format!("{label}-{hash}")
    }
}

/// `.env` 文件里定义了哪些变量名（只认 `NAME=` / `export NAME=`，不取值）。
fn dotenv_names(path: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (name, _) = line.split_once('=')?;
            let name = name.trim();
            (!name.is_empty() && !name.starts_with('#')).then(|| name.to_string())
        })
        .collect()
}

/// 用户自己 patch 层里 `llm-pi-ai` 行的 `providers`（后面的层覆盖前面的，同 dsh）。
///
/// 我们的 Provider 也走 `llm-pi-ai` 行，而 patch 是**整份替换**该行的 `config`——
/// 不合并的话，用户在 dsh 模型页配的网关会在 CC-Panes 启动的实例里消失。
fn user_pi_ai_providers(layers: &[PathBuf]) -> Option<serde_json::Map<String, serde_json::Value>> {
    let mut found = None;
    for layer in layers {
        let Ok(raw) = std::fs::read_to_string(layer) else {
            continue;
        };
        let Ok(serde_yaml::Value::Sequence(entries)) = serde_yaml::from_str(&raw) else {
            continue;
        };
        for entry in entries {
            if entry.get("id").and_then(serde_yaml::Value::as_str) != Some("llm-pi-ai") {
                continue;
            }
            if let Some(config) = entry.get("config") {
                found = config
                    .get("providers")
                    .and_then(|p| serde_json::to_value(p).ok())
                    .and_then(|v| v.as_object().cloned());
            }
        }
    }
    found
}

impl DshService {
    pub fn new(app_paths: &AppPaths) -> Self {
        let data_dir = app_paths.data_dir().to_path_buf();
        Self {
            managed_home: data_dir.join(home::MANAGED_HOME_DIR),
            overlay_dir: data_dir.join(home::OVERLAY_DIR),
            data_dir,
            command: Mutex::new(None),
            running: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashMap::new()),
            sync_gate: Mutex::new(()),
            last_activity: Mutex::new(None),
        }
    }

    /// 托管 `$DSH_HOME`。
    pub fn managed_home(&self) -> &Path {
        &self.managed_home
    }

    // ========== 用户环境关联 ==========

    /// 当前的关联状态与探测结果（供前端决定要不要弹一次性询问）。
    pub fn link_status(&self) -> (Option<PathBuf>, DshLinkDecision) {
        let user = detect_user_home(&self.managed_home);
        let decision = match &user {
            Some(home) => DshLinkState::load(&self.data_dir).decision_for(home),
            None => DshLinkDecision::None,
        };
        (user, decision)
    }

    /// 关联用户的 dsh 环境：记下决定，并立刻同步一轮（即「复制进 CC-Panes」）。
    pub fn link_user_home(&self) -> Result<DshSyncSummary, String> {
        let user = detect_user_home(&self.managed_home)
            .ok_or_else(|| "no DeepSeek Harness environment detected".to_string())?;
        self.record_decision(&user, DshLinkDecision::Linked)?;
        self.touch_activity();
        Ok(self.sync_now())
    }

    /// 用户拒绝关联：记住，不再弹窗。
    pub fn decline_user_home(&self) -> Result<(), String> {
        let user = detect_user_home(&self.managed_home)
            .ok_or_else(|| "no DeepSeek Harness environment detected".to_string())?;
        self.record_decision(&user, DshLinkDecision::Declined)
    }

    fn record_decision(&self, user: &Path, decision: DshLinkDecision) -> Result<(), String> {
        let mut state = DshLinkState::load(&self.data_dir);
        state.decision = decision;
        state.user_home = Some(user.to_string_lossy().into_owned());
        state.decided_at = Some(chrono::Utc::now().to_rfc3339());
        state.save(&self.data_dir)
    }

    /// 已关联的用户 home（且它仍是当前探测到的那个）。
    fn linked_user_home(&self) -> Option<PathBuf> {
        let (user, decision) = self.link_status();
        (decision == DshLinkDecision::Linked)
            .then_some(user)
            .flatten()
    }

    fn touch_activity(&self) {
        *self
            .last_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    }

    /// 托管 home 的一次性准备：旧版每工作空间 home 的会话与凭据并进来。
    fn migrate_legacy_once(&self) {
        let mut state = DshLinkState::load(&self.data_dir);
        if state.legacy_migrated {
            return;
        }
        let report = sync::migrate_legacy(&self.data_dir, &self.managed_home);
        for change in &report.changes {
            info!(change = %change, "dsh legacy home migration");
        }
        for error in &report.errors {
            warn!(%error, "dsh legacy home migration");
        }
        // 有会话正被旧进程写着时下次再来；其余情况算完成（旧目录原样保留）。
        if report.skipped_live.is_empty() {
            state.legacy_migrated = true;
            if let Err(error) = state.save(&self.data_dir) {
                warn!(%error, "failed to record dsh legacy migration");
            }
        }
    }

    /// 同步一轮（未关联时只做旧数据并入）。可从任意线程调用，内部串行。
    pub fn sync_now(&self) -> DshSyncSummary {
        let _gate = self
            .sync_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        self.migrate_legacy_once();
        let Some(user) = self.linked_user_home() else {
            return DshSyncSummary::default();
        };
        let mut baseline = sync::Baseline::load(&self.data_dir);
        let mut report = sync::sync_homes(&self.managed_home, &user, &mut baseline);

        if !report.manifests.is_empty() {
            match self.cached_or_default_command() {
                Ok(command) => {
                    let install =
                        |home: &Path, profile: &str| run_profile_install(&command, home, profile);
                    for update in std::mem::take(&mut report.manifests) {
                        let side = if update.home == self.managed_home {
                            "managed"
                        } else {
                            "user"
                        };
                        match sync::apply_manifest(&update, &install) {
                            Ok(()) => {
                                report
                                    .changes
                                    .push(format!("plugins {} -> {side}", update.profile));
                                baseline.set(update.baseline_key, Some(update.baseline_hash));
                            }
                            Err(error) => report
                                .errors
                                .push(format!("plugins {} -> {side}: {error}", update.profile)),
                        }
                    }
                }
                Err(error) => report
                    .errors
                    .push(format!("plugin sync needs dsh: {error}")),
            }
        }
        if let Err(error) = baseline.save(&self.data_dir) {
            report.errors.push(error);
        }
        for error in &report.errors {
            warn!(%error, "dsh home sync");
        }
        DshSyncSummary {
            user_home: Some(user.to_string_lossy().into_owned()),
            changes: report.changes,
            conflicts: report.conflicts,
            skipped_live: report.skipped_live,
            errors: report.errors,
        }
    }

    /// 后台节拍：已关联且最近有 dsh 活动（web 在跑、或刚准备过 ACP）时每 [`SYNC_TICK`] 同步一轮。
    pub fn start_background_sync(self: &Arc<Self>) {
        let service = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("ccpanes-dsh-sync".to_string())
            .spawn(move || loop {
                std::thread::sleep(SYNC_TICK);
                let Some(service) = service.upgrade() else {
                    return;
                };
                let web_running = !service
                    .running
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_empty();
                let recent = service
                    .last_activity
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_some_and(|at| at.elapsed() < SYNC_ACTIVE_WINDOW);
                if (web_running || recent) && service.linked_user_home().is_some() {
                    service.sync_now();
                }
            });
        if let Err(error) = spawned {
            warn!(%error, "failed to start dsh background sync");
        }
    }

    /// 启动/停止时的一轮同步放后台线程：pnpm 可能要跑几秒，不该卡住窗格。
    fn sync_in_background(self: &Arc<Self>) {
        let service = self.clone();
        let spawned = std::thread::Builder::new()
            .name("ccpanes-dsh-sync-once".to_string())
            .spawn(move || {
                service.sync_now();
            });
        if let Err(error) = spawned {
            warn!(%error, "failed to start dsh sync");
        }
    }

    /// 把 CC-Panes 的 Provider 列表并进启动材料。
    ///
    /// 密钥进 `spec.env`，配置里只留引用名——细节与取舍见 `provider_mapping`。
    /// 用户自己的配置优先，由 [`Self::yield_to_user_config`] 在启动前收口。
    pub fn apply_providers(spec: &mut DshLaunchSpec, providers: &[Provider]) {
        // DeepSeek 官方 key 单独走 dsh 自带的 `deepseek-official` 路由：那条路由
        // 有完整模型目录（ACP 的默认模型就是它），只缺 `DEEPSEEK_API_KEY`。
        if let Some(key) = provider_mapping::deepseek_official_key(providers) {
            spec.env
                .push((provider_mapping::DEEPSEEK_OFFICIAL_KEY_ENV.to_string(), key));
        }
        let Some((routes, env)) = provider_mapping::build_providers(providers) else {
            return;
        };
        spec.providers = Some(routes);
        spec.env.extend(env);
    }

    /// 用户自己的 key 与模型配置优先，CC-Panes 的 Provider 只补空缺。
    ///
    /// dsh 的凭据解析顺序（`dsh-credentials-local`）是
    /// `$DSH_HOME/.credentials.yaml` > 进程环境 > `<cwd>/.env` > `$DSH_HOME/.env`：
    /// - `.credentials.yaml` 里有的，本来就压过我们注入的环境变量，无需处理；
    /// - 两个 `.env` 排在进程环境**之后**——用户写在那里的 key 会被我们的注入盖掉，
    ///   所以同名变量这里直接不注入；
    /// - `llm-pi-ai` 行：patch 整份替换 config，因此把用户 patch 层里的 `providers`
    ///   并进来、同名路由用户的赢。
    fn yield_to_user_config(&self, spec: &mut DshLaunchSpec, profile_layers: &[PathBuf]) {
        let mut taken: Vec<String> = dotenv_names(&self.managed_home.join(".env"));
        if let Some(project) = &spec.project_dir {
            taken.extend(dotenv_names(&Path::new(project).join(".env")));
        }
        if !taken.is_empty() {
            spec.env.retain(|(name, _)| {
                let keep = !taken.contains(name);
                if !keep {
                    info!(env = %name, "user's .env defines this key; not overriding it");
                }
                keep
            });
        }
        if let Some(ours) = spec.providers.as_mut().and_then(|v| v.as_object_mut()) {
            if let Some(theirs) = user_pi_ai_providers(profile_layers) {
                for (route, config) in theirs {
                    ours.insert(route, config);
                }
            }
        }
    }

    /// 某 profile 的用户 patch 层（profile 自己的、再到 home 级的），按 dsh 的应用顺序。
    fn user_patch_layers(&self, profile: &str) -> Vec<PathBuf> {
        vec![
            self.managed_home
                .join("profiles")
                .join(profile)
                .join("cordis.patch.yml"),
            self.managed_home.join("cordis.patch.yml"),
        ]
    }

    /// 生成 hooks.json 并挂进启动材料。
    ///
    /// 只写 `dsh-hooks-claude-code` 桥支持的事件子集，取舍见 `hooks`。
    /// 桥在加载时解析一次 `configPath`，所以文件必须在启动前就位。
    /// 落在 overlay 目录：它是 CC-Panes 的注入，不属于任何一个 dsh home。
    pub fn apply_hooks(&self, spec: &mut DshLaunchSpec, hook_binary: &Path) -> Result<(), String> {
        std::fs::create_dir_all(&self.overlay_dir).map_err(|e| {
            format!(
                "failed to create dsh overlay dir {}: {e}",
                self.overlay_dir.display()
            )
        })?;
        let path = self.overlay_dir.join("hooks.json");
        std::fs::write(&path, hooks::build_hooks_json(hook_binary))
            .map_err(|e| format!("failed to write dsh hooks {}: {e}", path.display()))?;
        spec.hooks_config_path = Some(path.to_string_lossy().to_string());
        Ok(())
    }

    // ========== 注入材料生成 ==========

    /// 生成 `--patch` overlay。
    ///
    /// 用 `insert`（不带 `id`）把新行追加到根层——这是 cordis loader 的插入语法，
    /// 带 `id` 的 patch 是**改已有行**，对不存在的 id 只会 warn 后跳过。
    ///
    /// 内容写成 JSON：YAML 是 JSON 超集，loader 照收，省掉一个 YAML 序列化依赖，
    /// 也避免手写 YAML 的缩进/转义坑。
    fn build_patch(spec: &DshLaunchSpec) -> String {
        let mut rows: Vec<serde_json::Value> = Vec::new();

        if let Some(url) = &spec.mcp_url {
            rows.push(serde_json::json!({
                "id": CCPANES_MCP_ROW_ID,
                "name": "@deepseek-ai/dsh-mcp-client",
                "config": {
                    "serverName": "ccpanes",
                    "transport": "streamable-http",
                    "url": url,
                },
            }));
        }

        if !spec.skill_dirs.is_empty() {
            rows.push(serde_json::json!({
                "id": CCPANES_SKILLS_ROW_ID,
                "name": "@deepseek-ai/dsh-skill-filesystem",
                "config": {
                    "providerName": "ccpanes",
                    // 只看我们给的目录，不扫用户项目里的 .dsh/.agents——
                    // 那些归 dsh 自己的默认 provider 管，我们不去抢。
                    "includeDefaultRoots": false,
                    "customSkillDirs": spec.skill_dirs,
                },
            }));
        }

        if let Some(hooks_path) = &spec.hooks_config_path {
            let mut config = serde_json::Map::new();
            config.insert("configPath".into(), hooks_path.as_str().into());
            if let Some(project_dir) = &spec.project_dir {
                config.insert("projectDir".into(), project_dir.as_str().into());
            }
            rows.push(serde_json::json!({
                "id": CCPANES_HOOKS_ROW_ID,
                "name": "@deepseek-ai/dsh-hooks-claude-code",
                "config": config,
            }));
        }

        // Provider 与上面三行形态不同：`llm-pi-ai` 是合成树里**已存在**的行，
        // 所以走「带 id 的顶层 patch」改它的 config，而不是 insert 一个新行
        // （insert 同 id 会变成两行同名路由）。
        let mut patches: Vec<serde_json::Value> = Vec::new();
        if !rows.is_empty() {
            patches.push(serde_json::json!({ "insert": rows }));
        }
        if let Some(providers) = &spec.providers {
            patches.push(serde_json::json!({
                "id": "llm-pi-ai",
                "name": "@deepseek-ai/dsh-llm-pi-ai",
                "config": { "providers": providers },
            }));
        }

        if patches.is_empty() {
            return "[]".to_string();
        }
        serde_json::json!(patches).to_string()
    }

    /// 把注入材料写进 overlay 目录的 `<name>`，返回 patch 文件路径。
    ///
    /// **只写 overlay 目录，绝不碰任何 dsh home 里的文件**：`settings.yaml`、
    /// profile 的 `cordis.patch.yml`、home 级 `cordis.patch.yml` 都是 dsh（与用户）
    /// 的可读写状态。patch 是我们的地盘，home 是它的。
    fn write_launch_materials(
        overlay_dir: &Path,
        name: &str,
        spec: &DshLaunchSpec,
    ) -> Result<Option<PathBuf>, String> {
        let patch = Self::build_patch(spec);
        if patch == "[]" {
            return Ok(None);
        }
        std::fs::create_dir_all(overlay_dir).map_err(|e| {
            format!(
                "failed to create dsh overlay dir {}: {e}",
                overlay_dir.display()
            )
        })?;
        let patch_path = overlay_dir.join(name);
        sync::write_atomic(&patch_path, patch.as_bytes())?;
        Ok(Some(patch_path))
    }

    // ========== 启动 ==========

    /// 解析 dsh 的启动方式：定位 dsh，并挑一个满足其 `engines.node` 的 Node。
    ///
    /// 不能直接 spawn `dsh`：它的 shebang 是 `env node`，会落到宿主 PATH 上的第一个
    /// Node，而那常常太旧（细节见 `node_runtime`）。
    fn resolve_command(&self, executable_override: Option<&str>) -> Result<DshCommand, String> {
        let wanted = executable_override.map(str::to_string);
        if let Some((cached_for, cached)) = self
            .command
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            if cached_for == wanted {
                return Ok(cached);
            }
        }
        let found = resolve_dsh_command(executable_override)?;
        info!(
            program = %found.program.display(),
            node = found.node_version.as_deref().unwrap_or("?"),
            dsh = found.dsh_version.as_deref().unwrap_or("?"),
            "resolved dsh launcher"
        );
        *self.command.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((wanted, found.clone()));
        Ok(found)
    }

    /// 后台同步用：沿用最近一次启动解析出的命令（含用户的覆盖路径），否则按默认解析。
    fn cached_or_default_command(&self) -> Result<DshCommand, String> {
        let cached = self
            .command
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match cached {
            Some((_, command)) => Ok(command),
            None => self.resolve_command(None),
        }
    }

    /// 确保 hooks 桥及其 peer 依赖已装进托管 home 的 web profile。
    ///
    /// dsh 只把 `dsh-mcp-client` 打进了自己的依赖，hooks 桥要单独装
    /// （`dsh plugin --profile web add`，转发给 pnpm）。而它声明的 peer
    /// **不会被自动安装**，其中 `dsh-hook-protocol` 是 import 时必需的，
    /// 缺了同样崩——所以两个都要探测、都要装。
    ///
    /// **只装在托管 home**：同步比较清单时会剔除这两个包（见 `sync`），它们永远
    /// 不会出现在用户的 `~/.dsh` 里。装到 profile 之外（overlay 目录）行不通：实测从
    /// profile 外按绝对路径加载时，桥的 `@deepseek-ai/*` peer 解析不到
    /// （`ERR_MODULE_NOT_FOUND: @deepseek-ai/dsh-llm`）——peer 只在 profile 的
    /// runtime resolution 内可见。
    ///
    /// **版本必须钉到 dsh 本体的版本**：两个包的 npm `latest` 标签停在
    /// `0.0.1-rc.x`，0.2.x 的 `dsh plugin add` 会做兼容检查直接拒装。两个包与 dsh
    /// 同版本号发布、peer 也是精确版本，所以按 dsh 的版本号装；已装但版本不符的也重装。
    ///
    /// 在一个每天发数版的 developer preview 上这个组合仍可能裂，所以本函数
    /// 允许失败、由调用方降级。
    fn ensure_hook_bridge_installed(
        &self,
        command: &DshCommand,
        home: &Path,
    ) -> Result<(), String> {
        let wanted = command.dsh_version.as_deref();
        let specs: Vec<String> = HOOK_BRIDGE_PACKAGES
            .iter()
            .filter(|package| !hook_package_current(home, package, wanted))
            .map(|package| hook_package_spec(package, wanted))
            .collect();
        if specs.is_empty() {
            return Ok(());
        }
        info!(packages = ?specs, "installing dsh hook bridge packages");
        let output = command
            .command()
            .args(["plugin", "--profile", "web", "add"])
            .args(&specs)
            .env("DSH_HOME", home)
            .current_dir(home)
            .output()
            .map_err(|e| format!("failed to run dsh plugin add: {e}"))?;
        if !output.status.success() {
            // dsh 把真正的原因写进 diagnostics 日志，stderr 只剩「pnpm 不在 PATH」之类
            // 的一句话；两样都给出来。
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "dsh plugin add {} failed: {}",
                specs.join(" "),
                stderr.trim().lines().collect::<Vec<_>>().join(" | ")
            ));
        }
        // pnpm 报成功不等于文件到位（版本解析失败也可能 exit 0），回读确认。
        for package in HOOK_BRIDGE_PACKAGES {
            if !hook_package_current(home, package, wanted) {
                return Err(format!(
                    "dsh plugin add {package} reported success but the package is absent"
                ));
            }
        }
        Ok(())
    }

    /// 上一次（可能是上一个 CC-Panes 进程）登记的 web 实例，仍活着就接管它。
    ///
    /// 一个 home 只能有一个 web 写者：CC-Panes 重启而旧 dsh 没被收掉时（崩溃、
    /// 强退），再 spawn 一个就是两个写者共享 storage-json。
    fn adopt_recorded_instance(&self) -> Option<DshInstance> {
        let path = self.overlay_dir.join("web-instance.json");
        let record: InstanceRecord =
            serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
        let same_home = Path::new(&record.home) == self.managed_home;
        let alive = same_home
            && sync::process_alive(record.pid)
            && std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], record.port)),
                Duration::from_millis(500),
            )
            .is_ok();
        if !alive {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        info!(
            pid = record.pid,
            port = record.port,
            "adopting running dsh web instance"
        );
        Some(DshInstance {
            workspace_key: SHARED_WEB_KEY.to_string(),
            port: record.port,
            pid: record.pid,
            dsh_home: record.home,
            url: record.url,
        })
    }

    fn record_instance(&self, instance: &DshInstance) {
        let record = InstanceRecord {
            pid: instance.pid,
            port: instance.port,
            url: instance.url.clone(),
            home: instance.dsh_home.clone(),
        };
        let written = std::fs::create_dir_all(&self.overlay_dir)
            .map_err(|e| e.to_string())
            .and_then(|_| serde_json::to_vec(&record).map_err(|e| e.to_string()))
            .and_then(|raw| sync::write_atomic(&self.overlay_dir.join("web-instance.json"), &raw));
        if let Err(error) = written {
            warn!(%error, "failed to record dsh web instance");
        }
    }

    /// 启动（或复用）托管 home 的 web 实例并等它打印出监听地址。
    ///
    /// 端口用 `--port 0` 让 OS 挑，再从 stdout 的 `dsh web: http://127.0.0.1:<port>`
    /// 回读——比我们自己扫空闲端口稳（不存在「扫到之后被别人抢走」的竞态）。
    /// 所有 dsh 标签**复用**同一个实例，只登记引用。
    pub fn start(
        self: &Arc<Self>,
        tab_id: &str,
        spec: &DshLaunchSpec,
    ) -> Result<DshInstance, String> {
        let key = SHARED_WEB_KEY.to_string();
        self.touch_activity();

        let gate = {
            let mut starting = self.starting.lock().unwrap_or_else(PoisonError::into_inner);
            starting
                .entry(key.clone())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _gate = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        // 复用检查必须在闸门**之内**再做一次：等到闸门的那个调用方进来时，
        // 前一个调用方可能刚把实例建好。
        {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);

            // 窗格重挂载可能让同一个 tab 以另一个 key 再来一次（历史上 key 按
            // 工作空间分）；先释放旧引用，再走常规路径。
            if let Some(stale_key) = running
                .iter()
                .find(|(k, rt)| *k != &key && rt.tabs.contains(tab_id))
                .map(|(k, _)| k.clone())
            {
                if let Some(entry) = running.get_mut(&stale_key) {
                    entry.tabs.remove(tab_id);
                }
            }

            if let Some(existing) = running.get_mut(&key) {
                existing.tabs.insert(tab_id.to_string());
                info!(
                    tab_id = %tab_id,
                    port = existing.instance.port,
                    "reusing the shared dsh instance"
                );
                return Ok(existing.instance.clone());
            }

            if let Some(instance) = self.adopt_recorded_instance() {
                let mut tabs = std::collections::HashSet::new();
                tabs.insert(tab_id.to_string());
                running.insert(
                    key,
                    DshRuntime {
                        child: None,
                        instance: instance.clone(),
                        tabs,
                    },
                );
                return Ok(instance);
            }
        }

        let command = self.resolve_command(spec.executable_override.as_deref())?;
        let home = self.managed_home.clone();
        std::fs::create_dir_all(&home)
            .map_err(|e| format!("failed to create dsh home {}: {e}", home.display()))?;

        // 起进程之前先同步一轮：用户在自己 dsh 里刚装的插件、刚填的 key 要在
        // 这次启动就生效。进程起来之后再同步交给 HMR 热加载。
        self.sync_now();

        // hooks 桥不在 dsh 的依赖里（只有 mcp-client 是），缺包时**整个进程
        // 起不来**——不是 hook 不生效那么轻。所以启动前先确保它在，装不上就
        // 把 hooks 行摘掉继续走：丢一个 hook 远好过这个标签完全打不开。
        let mut spec = spec.clone();
        // 一个进程服务所有项目：没有「这个实例的项目目录」可言，hooks 的
        // `${CLAUDE_PROJECT_DIR}` 交给 dsh 按会话 cwd 定。
        spec.project_dir = None;
        if spec.hooks_config_path.is_some() {
            if let Err(error) = self.ensure_hook_bridge_installed(&command, &home) {
                warn!(%error, "dsh hook bridge unavailable, starting without hooks");
                spec.hooks_config_path = None;
            }
        }
        self.yield_to_user_config(&mut spec, &self.user_patch_layers("web"));

        let patch_path = Self::write_launch_materials(&self.overlay_dir, "web.patch.json", &spec)?;

        let mut cmd = command.command();
        // 启动器 flag 必须排在 app 子命令**之前**：dsh 的解析器在第一个
        // 不认识的 token 处停下，之后全部原样转交给 app。
        cmd.arg("--profile").arg("web");
        if let Some(patch) = &patch_path {
            cmd.arg("--patch").arg(patch);
        }
        cmd.arg("--port").arg("0");
        // 0.2.x 起 web 启动时默认打开**用户的默认浏览器**——CC-Panes 自己有浏览器
        // 窗格，不能每开一个实例就在系统浏览器里多弹一个标签。
        cmd.arg("--no-open");
        cmd.env("DSH_HOME", &home);
        for (key, value) in &spec.env {
            cmd.env(key, value);
        }
        // 一个进程服务所有工作空间：cwd 落到 home（绝不继承宿主 cwd，见
        // `resolve_launch_cwd`）。项目由 dsh 的工作区列表选，CC-Panes 会把
        // 全部项目推过去。
        cmd.current_dir(resolve_launch_cwd(&spec, &home));

        // stdout 要读端口；stderr 是它唯一的诊断通道，起不来时全靠它——
        // 两个都不能 null 掉。
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn dsh: {e}"))?;
        let pid = child.id();

        if let Some(stderr) = child.stderr.take() {
            if let Err(error) = std::thread::Builder::new()
                .name("ccpanes-dsh-stderr".to_string())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                        warn!("dsh stderr: {line}");
                    }
                })
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed to start dsh stderr reader: {error}"));
            }
        }

        let stdout = match child.stdout.take() {
            Some(stdout) => stdout,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("dsh stdout unavailable".to_string());
            }
        };
        let (tx, rx) = mpsc::channel::<Option<(u16, String)>>();
        if let Err(error) = std::thread::Builder::new()
            .name("ccpanes-dsh-stdout".to_string())
            .spawn(move || {
                let mut reported = false;
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if !reported {
                        if let Some(found) = parse_startup_line(&line) {
                            reported = true;
                            let _ = tx.send(Some(found));
                            continue;
                        }
                    }
                    debug!("dsh stdout: {line}");
                }
                if !reported {
                    // stdout 关闭仍未见 URL：进程早退，别让调用方干等到超时。
                    let _ = tx.send(None);
                }
            })
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("failed to start dsh stdout reader: {error}"));
        }

        let (port, launch_url) = match rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(Some(found)) => found,
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("dsh exited before reporting a listen address".to_string());
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "dsh did not report a listen address within {}s",
                    STARTUP_TIMEOUT.as_secs()
                ));
            }
        };

        let instance = DshInstance {
            workspace_key: key.clone(),
            port,
            pid,
            dsh_home: home.to_string_lossy().to_string(),
            url: launch_url,
        };
        info!(tab_id = %tab_id, port, pid, "dsh instance started");
        self.record_instance(&instance);

        let mut tabs = std::collections::HashSet::new();
        tabs.insert(tab_id.to_string());

        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = running.remove(&key) {
            // 闸门内的复用检查本该拦住；能到这里说明并发形态变了。继承旧引用、
            // 杀掉旧进程（否则同一个 home 两个写者）、响亮记一笔。
            let orphan_pid = previous.instance.pid;
            warn!(
                orphan_pid,
                new_pid = pid,
                inherited_tabs = previous.tabs.len(),
                "replacing a live dsh instance for the same home; killing the orphan"
            );
            tabs.extend(previous.tabs);
            kill_tree(orphan_pid);
        }
        running.insert(
            key,
            DshRuntime {
                child: Some(child),
                instance: instance.clone(),
                tabs,
            },
        );
        drop(running);
        Ok(instance)
    }

    // ========== 停止 ==========

    /// 释放一个标签对实例的引用；**最后一个标签走了才真停进程**。
    ///
    /// 真停时不能一上来就 `kill()`：`Child::kill` 只杀直接子进程，而 dsh 是 node
    /// 进程、可能带着 MCP stdio 子进程。优雅路径让它自己 dispose，兜底走整棵树。
    /// 停完同步一轮，把这段会话写下的东西带回用户的 home。
    pub fn stop(self: &Arc<Self>, tab_id: &str) -> Result<bool, String> {
        let runtime = {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(key) = running
                .iter()
                .find(|(_, rt)| rt.tabs.contains(tab_id))
                .map(|(k, _)| k.clone())
            else {
                return Ok(false);
            };
            let entry = running.get_mut(&key).expect("key came from this map");
            entry.tabs.remove(tab_id);
            if !entry.tabs.is_empty() {
                info!(
                    tab_id = %tab_id,
                    remaining = entry.tabs.len(),
                    "dsh instance still referenced by other tabs, keeping it alive"
                );
                return Ok(false);
            }
            running.remove(&key).expect("key came from this map")
        };
        let _ = std::fs::remove_file(self.overlay_dir.join("web-instance.json"));
        let stopped = stop_runtime(runtime);
        self.touch_activity();
        self.sync_in_background();
        stopped
    }

    /// 当前所有托管实例。
    pub fn list(&self) -> Vec<DshInstance> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|runtime| runtime.instance.clone())
            .collect()
    }

    /// 查某个标签当前挂在哪个实例上。
    pub fn get(&self, tab_id: &str) -> Option<DshInstance> {
        self.running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .find(|runtime| runtime.tabs.contains(tab_id))
            .map(|runtime| runtime.instance.clone())
    }
}

/// 停一个实例：SIGTERM → 等 → 树杀。接管来的实例没有 `Child`，按 pid 轮询。
fn stop_runtime(mut runtime: DshRuntime) -> Result<bool, String> {
    let pid = runtime.instance.pid;
    request_graceful_stop(pid);
    let deadline = Instant::now() + GRACEFUL_STOP_TIMEOUT;
    loop {
        let exited = match runtime.child.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(status) => status.is_some(),
                Err(e) => return Err(format!("failed to poll dsh process: {e}")),
            },
            None => !sync::process_alive(pid),
        };
        if exited {
            info!(pid, "dsh instance stopped gracefully");
            return Ok(true);
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    warn!(pid, "dsh did not stop gracefully, killing process tree");
    kill_tree(pid);
    if let Some(child) = runtime.child.as_mut() {
        let _ = child.wait();
    }
    Ok(true)
}

/// 在某个 home 的某个 profile 里跑 `pnpm install`（经 `dsh plugin`，与用户手动
/// `dsh plugin --profile <p> install` 等价：同一把 profile 清单锁、同一套兼容检查）。
fn run_profile_install(command: &DshCommand, home: &Path, profile: &str) -> Result<(), String> {
    let output = command
        .command()
        .args(["plugin", "--profile", profile, "install"])
        .env("DSH_HOME", home)
        .current_dir(home.join("profiles").join(profile))
        .output()
        .map_err(|e| format!("failed to run dsh plugin install: {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "dsh plugin --profile {profile} install failed: {}",
        stderr.trim().lines().collect::<Vec<_>>().join(" | ")
    ))
}

/// 从 dsh 的启动行里取端口与完整地址。
///
/// 0.1.x 打印 `dsh web: http://127.0.0.1:31801`；0.2.x 起带一次性进程 token：
/// `dsh web: http://127.0.0.1:53943/?token=…`。**token 必须原样保留**——裸地址
/// 实测一律 401，浏览器窗格得先用带 token 的地址换到会话 cookie（303 回落到根）。
fn parse_startup_line(line: &str) -> Option<(u16, String)> {
    let idx = line.find("http://")?;
    let url = line[idx..].split_whitespace().next()?;
    let after_scheme = url.strip_prefix("http://")?;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let port = authority.rsplit_once(':')?.1.parse().ok()?;
    Some((port, url.to_string()))
}

#[cfg(test)]
fn parse_startup_port(line: &str) -> Option<u16> {
    parse_startup_line(line).map(|(port, _)| port)
}

/// 请求进程自行退出（Unix 发 SIGTERM；Windows 没有等价物，留给后续树杀兜底）。
fn request_graceful_stop(pid: u32) {
    #[cfg(unix)]
    {
        // SIGTERM 是 dsh 文档里的正常停止请求，任何平面都退 0。
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    #[cfg(windows)]
    {
        // Windows 上无法给无控制台的子进程发等价信号：既没有 SIGTERM，
        // GenerateConsoleCtrlEvent 又要求共享控制台（我们恰恰用
        // CREATE_NO_WINDOW 起的）。因此这里不做事，由调用方的超时兜底走树杀。
        let _ = pid;
    }
}

/// 杀掉整棵进程树。
fn kill_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        let _ = no_window_command("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .output();
    }
    #[cfg(unix)]
    {
        unsafe {
            // 负 pid = 杀整个进程组；失败再退回单进程。
            if libc::kill(-(pid as i32) as libc::pid_t, libc::SIGKILL) != 0 {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_in_one_tab_does_not_poison_every_other_dsh_tab() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
        let service = Arc::new(DshService::new(&paths));
        let poisoner = service.clone();
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.running.lock().unwrap();
            panic!("simulated panic while holding the dsh registry");
        })
        .join();
        assert!(service.running.is_poisoned());
        assert_eq!(service.stop("other-tab"), Ok(false));
    }

    #[test]
    fn parses_the_startup_line_dsh_actually_prints() {
        assert_eq!(
            parse_startup_port("dsh web: http://127.0.0.1:31801"),
            Some(31801)
        );
    }

    #[test]
    fn keeps_the_launch_token_that_0_2_prints() {
        // 实测 0.2.2-rc.5 的启动行；裸地址会被 401 拒掉。
        let line = "dsh web: http://127.0.0.1:53943/?token=x2Q7Ba0wV-ohrTBsjbBUM";
        assert_eq!(
            parse_startup_line(line),
            Some((
                53943,
                "http://127.0.0.1:53943/?token=x2Q7Ba0wV-ohrTBsjbBUM".to_string()
            ))
        );
        // 第二行「opening the default browser」不带地址，不能被误认。
        assert_eq!(
            parse_startup_line("dsh web: opening the default browser; pass --no-open to disable"),
            None
        );
    }

    #[test]
    fn ignores_lines_without_a_url() {
        assert_eq!(parse_startup_port("booting profile web"), None);
        assert_eq!(parse_startup_port(""), None);
    }

    #[test]
    fn tolerates_trailing_path_and_whitespace() {
        assert_eq!(
            parse_startup_port("  dsh web: http://127.0.0.1:8080/  "),
            Some(8080)
        );
    }

    #[test]
    fn empty_spec_produces_no_patch_file() {
        let spec = DshLaunchSpec::default();
        assert_eq!(DshService::build_patch(&spec), "[]");
    }

    #[test]
    fn patch_uses_insert_so_rows_are_added_not_matched() {
        // 带 id 的顶层 patch 是「改已有行」，对不存在的 id 只会 warn 后跳过；
        // 插入必须走 insert。这条断言就是拦「顺手改成 id 形态」的。
        let spec = DshLaunchSpec {
            mcp_url: Some("http://127.0.0.1:5173/mcp?token=x".into()),
            ..Default::default()
        };
        let patch: serde_json::Value =
            serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
        let rows = patch.as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].get("id").is_none());
        let inserted = rows[0]["insert"].as_array().unwrap();
        assert_eq!(inserted[0]["id"], CCPANES_MCP_ROW_ID);
        assert_eq!(inserted[0]["name"], "@deepseek-ai/dsh-mcp-client");
        assert_eq!(inserted[0]["config"]["transport"], "streamable-http");
    }

    #[test]
    fn skill_rows_opt_out_of_default_roots() {
        // includeDefaultRoots 必须是 false：默认根会扫用户项目里的
        // .dsh/.agents，那不归我们管，混进来会让「CC-Panes 注入了哪些 skill」
        // 变得不可解释。
        let spec = DshLaunchSpec {
            skill_dirs: vec!["D:/managed/skills".into()],
            ..Default::default()
        };
        let patch: serde_json::Value =
            serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
        let row = &patch[0]["insert"][0];
        assert_eq!(row["id"], CCPANES_SKILLS_ROW_ID);
        assert_eq!(row["config"]["includeDefaultRoots"], false);
        assert_eq!(row["config"]["customSkillDirs"][0], "D:/managed/skills");
    }

    #[test]
    fn hooks_row_omits_project_dir_when_absent() {
        let spec = DshLaunchSpec {
            hooks_config_path: Some("D:/managed/hooks.json".into()),
            ..Default::default()
        };
        let patch: serde_json::Value =
            serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
        let config = &patch[0]["insert"][0]["config"];
        assert_eq!(config["configPath"], "D:/managed/hooks.json");
        assert!(config.get("projectDir").is_none());
    }

    #[test]
    fn launch_materials_live_outside_every_dsh_home() {
        // hooks.json 与 patch 是 CC-Panes 的注入：落在 overlay 目录，托管 home 里
        // 一个都没有——同步因此不可能把它们带进用户的 ~/.dsh。
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
        let service = DshService::new(&paths);
        let mut spec = DshLaunchSpec {
            workspace_path: Some("D:/ws/demo".into()),
            mcp_url: Some("http://127.0.0.1:1/mcp".into()),
            ..Default::default()
        };
        service
            .apply_hooks(&mut spec, Path::new("D:/bin/hook.exe"))
            .unwrap();
        let hooks = PathBuf::from(spec.hooks_config_path.as_deref().unwrap());
        assert!(hooks.starts_with(&service.overlay_dir), "{hooks:?}");
        assert!(!hooks.starts_with(service.managed_home()));
        let patch =
            DshService::write_launch_materials(&service.overlay_dir, "web.patch.json", &spec)
                .unwrap()
                .unwrap();
        assert!(patch.starts_with(&service.overlay_dir));
        assert!(!service.managed_home().exists());
    }

    #[test]
    fn user_env_files_and_provider_routes_win_over_ours() {
        let temp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(Some(temp.path().to_string_lossy().into_owned()));
        let service = DshService::new(&paths);
        let home = service.managed_home().to_path_buf();
        std::fs::create_dir_all(home.join("profiles/web")).unwrap();
        std::fs::write(
            home.join(".env"),
            "# mine\nexport DEEPSEEK_API_KEY=sk-user\n",
        )
        .unwrap();
        std::fs::write(
            home.join("profiles/web/cordis.patch.yml"),
            "- id: llm-pi-ai\n  config:\n    providers:\n      acme:\n        api: user-owned\n      mine:\n        api: x\n",
        )
        .unwrap();
        let mut spec = DshLaunchSpec {
            env: vec![
                ("DEEPSEEK_API_KEY".into(), "sk-ccpanes".into()),
                ("CCPANES_ACME_API_KEY".into(), "sk-acme".into()),
            ],
            providers: Some(serde_json::json!({
                "acme": { "api": "ccpanes" },
                "ccpanes-only": { "api": "y" },
            })),
            ..Default::default()
        };
        service.yield_to_user_config(&mut spec, &service.user_patch_layers("web"));
        let names: Vec<_> = spec.env.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            ["CCPANES_ACME_API_KEY"],
            "用户 .env 里的 key 不被我们盖掉"
        );
        let providers = spec.providers.unwrap();
        assert_eq!(providers["acme"]["api"], "user-owned");
        assert_eq!(providers["mine"]["api"], "x");
        assert_eq!(providers["ccpanes-only"]["api"], "y");
    }

    #[test]
    fn same_workspace_maps_to_one_key_regardless_of_spelling() {
        // 同一路径必须恒等映射，否则同一工作空间会开出两个实例——
        // API key 与会话历史又退化成「每个标签各一份」。
        let a = workspace_key(Some(r"D:\04_workspace_rust\cc-book"));
        let b = workspace_key(Some("d:/04_workspace_rust/cc-book/"));
        assert_eq!(a, b, "分隔符/大小写/尾斜杠差异不该分裂实例");
        assert!(a.starts_with("cc-book-"), "键应带可读前缀便于排障: {a}");
    }

    #[test]
    fn different_workspaces_do_not_collide() {
        let a = workspace_key(Some("D:/ws/alpha"));
        let b = workspace_key(Some("D:/ws/beta"));
        assert_ne!(a, b);
    }

    #[test]
    fn tabs_without_a_workspace_share_one_default_instance() {
        // 不是「各开各的」：否则未归属工作空间的标签又退化成每标签一个实例。
        assert_eq!(workspace_key(None), "default");
        assert_eq!(workspace_key(Some("   ")), "default");
    }

    #[test]
    fn launch_materials_never_touch_the_settings_file() {
        // settings.yaml 是 **dsh 自己的**可读写状态文件（它往里存
        // ui-onboarding 等用户设置）。我们曾整份覆盖它——用户在 dsh UI 里
        // 改的东西会在下次开标签时被抹掉。Provider 因此改走 patch 的
        // llm-pi-ai 行。这条测试就是那个边界的守卫。
        let dir = std::env::temp_dir().join(format!(
            "ccpanes-dsh-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = dir.join("settings.yaml");
        std::fs::write(
            &settings,
            "ui-onboarding:
  welcomeNoticeVersion: keep-me
",
        )
        .unwrap();

        let spec = DshLaunchSpec {
            providers: Some(serde_json::json!({ "acme": { "api": "openai-completions" } })),
            ..Default::default()
        };
        DshService::write_launch_materials(&dir, "ccpanes.patch.yml", &spec).unwrap();

        assert_eq!(
            std::fs::read_to_string(&settings).unwrap(),
            "ui-onboarding:
  welcomeNoticeVersion: keep-me
",
            "settings.yaml 归 dsh 所有，我们不得写入"
        );
        let patch = std::fs::read_to_string(dir.join("ccpanes.patch.yml")).unwrap();
        assert!(
            patch.contains("llm-pi-ai"),
            "provider 应落在 patch 里: {patch}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn provider_patch_targets_the_existing_row_instead_of_inserting() {
        // llm-pi-ai 是合成树里**已存在**的行：insert 一个同 id 的新行会变成
        // 两条同名路由。必须走「带 id 的顶层 patch」改它。
        let spec = DshLaunchSpec {
            providers: Some(serde_json::json!({ "acme": { "api": "openai-completions" } })),
            ..Default::default()
        };
        let patch: serde_json::Value =
            serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
        let rows = patch.as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], "llm-pi-ai");
        assert!(rows[0].get("insert").is_none(), "provider 不该走 insert");
        assert_eq!(
            rows[0]["config"]["providers"]["acme"]["api"],
            "openai-completions"
        );
    }

    #[test]
    fn dropping_hooks_leaves_the_other_injections_intact() {
        // 降级路径的形状：hooks 桥装不上时，start() 把 hooks_config_path 摘掉
        // 再生成 patch。MCP 与 skills 必须原样保留——它们零额外依赖，
        // 不该被 hooks 的失败连累。
        let mut spec = DshLaunchSpec {
            mcp_url: Some("http://127.0.0.1:1/mcp".into()),
            skill_dirs: vec!["D:/s".into()],
            hooks_config_path: Some("D:/h.json".into()),
            ..Default::default()
        };
        spec.hooks_config_path = None;
        let patch: serde_json::Value =
            serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
        let inserted = patch[0]["insert"].as_array().unwrap();
        assert_eq!(inserted.len(), 2);
        assert_eq!(inserted[0]["id"], CCPANES_MCP_ROW_ID);
        assert_eq!(inserted[1]["id"], CCPANES_SKILLS_ROW_ID);
    }

    #[test]
    fn hook_packages_resolve_under_the_profile_node_modules() {
        let dir = hook_package_dir(Path::new("D:/home"), "@deepseek-ai/dsh-hooks-claude-code");
        // scope 与包名必须是两级目录，拼成一级找不到（探测恒为 false →
        // 每次启动都重装一遍）。
        assert!(
            dir.ends_with("@deepseek-ai/dsh-hooks-claude-code"),
            "{dir:?}"
        );
        assert!(dir
            .to_string_lossy()
            .replace('\\', "/")
            .contains("profiles/web/node_modules/"));
    }

    #[test]
    fn hook_packages_are_pinned_to_the_dsh_version() {
        // npm `latest` 停在 0.0.1-rc.x，被 dsh 0.2.x 的兼容检查拒装（实测）。
        assert_eq!(
            hook_package_spec("@deepseek-ai/dsh-hooks-claude-code", Some("0.2.2-rc.5")),
            "@deepseek-ai/dsh-hooks-claude-code@0.2.2-rc.5"
        );
        assert_eq!(
            hook_package_spec("@deepseek-ai/dsh-hook-protocol", None),
            "@deepseek-ai/dsh-hook-protocol"
        );
    }

    #[test]
    fn stale_hook_package_counts_as_missing() {
        let home = tempfile::tempdir().unwrap();
        let package = "@deepseek-ai/dsh-hook-protocol";
        assert!(!hook_package_current(home.path(), package, None));
        let dir = hook_package_dir(home.path(), package);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"version":"0.0.1-rc.1"}"#).unwrap();
        assert!(hook_package_current(home.path(), package, None));
        assert!(!hook_package_current(
            home.path(),
            package,
            Some("0.2.2-rc.5")
        ));
        assert!(hook_package_current(
            home.path(),
            package,
            Some("0.0.1-rc.1")
        ));
    }

    #[test]
    fn all_three_injections_share_one_insert_row() {
        let spec = DshLaunchSpec {
            mcp_url: Some("http://127.0.0.1:1/mcp".into()),
            skill_dirs: vec!["D:/s".into()],
            hooks_config_path: Some("D:/h.json".into()),
            project_dir: Some("D:/proj".into()),
            ..Default::default()
        };
        let patch: serde_json::Value =
            serde_json::from_str(&DshService::build_patch(&spec)).unwrap();
        assert_eq!(patch.as_array().unwrap().len(), 1);
        assert_eq!(patch[0]["insert"].as_array().unwrap().len(), 3);
        assert_eq!(patch[0]["insert"][2]["config"]["projectDir"], "D:/proj");
    }

    fn spec_with_dirs(project_dir: Option<&str>, workspace_path: Option<&str>) -> DshLaunchSpec {
        DshLaunchSpec {
            mcp_url: None,
            skill_dirs: Vec::new(),
            hooks_config_path: None,
            project_dir: project_dir.map(str::to_string),
            workspace_path: workspace_path.map(str::to_string),
            env: Vec::new(),
            providers: None,
            executable_override: None,
        }
    }

    #[test]
    fn launch_cwd_prefers_project_dir_then_workspace() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let workspace = tempfile::tempdir().unwrap();

        let spec = spec_with_dirs(
            Some(project.path().to_str().unwrap()),
            Some(workspace.path().to_str().unwrap()),
        );
        assert_eq!(resolve_launch_cwd(&spec, home.path()), project.path());

        // project_dir 不可用时降到 workspace_path，而不是继承宿主 cwd。
        let spec = spec_with_dirs(
            Some("D:/definitely/not/here"),
            Some(workspace.path().to_str().unwrap()),
        );
        assert_eq!(resolve_launch_cwd(&spec, home.path()), workspace.path());
    }

    /// 回归守卫：两个目录都不可用时必须落到 `$DSH_HOME`，**绝不能继承宿主 cwd**。
    ///
    /// 旧实现在这里什么都不做，于是 dsh 继承了宿主的 cwd；`tauri dev` 从
    /// `src-tauri/` 起进程，dsh 便把 `src-tauri` 当工作空间根，在 tauri watcher
    /// 盯着的目录上激起全树 FS 事件，dev 被反复杀掉重建。
    #[test]
    fn launch_cwd_never_inherits_host_cwd() {
        let home = tempfile::tempdir().unwrap();

        for spec in [
            spec_with_dirs(None, None),
            spec_with_dirs(Some("D:/definitely/not/here"), None),
            spec_with_dirs(Some("D:/nope"), Some("D:/also/nope")),
        ] {
            let cwd = resolve_launch_cwd(&spec, home.path());
            assert_eq!(
                cwd,
                home.path(),
                "无可用目录时必须落到 $DSH_HOME，而不是继承宿主 cwd"
            );
            assert_ne!(
                cwd,
                std::env::current_dir().unwrap(),
                "绝不能解析成宿主进程的 cwd"
            );
        }
    }

    /// 本机联调：真实 dsh + 假的用户 home（`DSH_HOME` 指过去，探测即命中它）。
    ///
    /// ```text
    /// DSH_HOME=<假用户 home> DSH_LIVE_DATA=<空数据目录> DSH_LIVE_ACP_OUT=<json> \
    ///   [DSH_LIVE_HOOK_BIN=<hook 二进制>] [DSH_LIVE_STEP=start|stop|sync] \
    ///   cargo test -p cc-panes-core live_shared_home -- --ignored --nocapture
    /// ```
    ///
    /// 关联 → 起 web（两个标签 + 模拟重启后的第二个服务）→ 准备 ACP → 停。
    /// 每步打印，供 docs/91 §12 的实测记录用。
    #[test]
    #[ignore = "needs a real dsh install"]
    fn live_shared_home() {
        let data = std::env::var("DSH_LIVE_DATA").expect("DSH_LIVE_DATA");
        let paths = AppPaths::new(Some(data.clone()));
        let service = Arc::new(DshService::new(&paths));
        let project = PathBuf::from(&data).join("project");
        std::fs::create_dir_all(&project).unwrap();
        let (user, decision) = service.link_status();
        println!("detected user home: {user:?} decision: {decision:?}");
        let step = std::env::var("DSH_LIVE_STEP").unwrap_or_else(|_| "all".into());
        if step == "sync" {
            println!("{:#?}", service.sync_now());
            return;
        }
        if step == "stop" {
            // 接管上一步留下的实例并停掉它（停止后会同步一轮，在后台线程；这里再同步一次等它落定）。
            let adopted = service
                .start("tab-stop", &DshLaunchSpec::default())
                .expect("adopt");
            println!("adopted pid {}", adopted.pid);
            assert_eq!(service.stop("tab-stop"), Ok(true));
            println!("final sync: {:#?}", service.sync_now());
            return;
        }
        let summary = service.link_user_home().expect("link");
        println!("link summary: {summary:#?}");

        let mut spec = DshLaunchSpec {
            mcp_url: Some("http://127.0.0.1:9/mcp?token=probe".into()),
            project_dir: Some(project.to_string_lossy().into_owned()),
            workspace_path: Some(project.to_string_lossy().into_owned()),
            ..Default::default()
        };
        if let Ok(hook) = std::env::var("DSH_LIVE_HOOK_BIN") {
            service.apply_hooks(&mut spec, Path::new(&hook)).unwrap();
        }
        let first = service.start("tab-a", &spec).expect("dsh web start");
        let second = service.start("tab-b", &spec).expect("second tab");
        assert_eq!(first.pid, second.pid, "second tab must reuse the process");
        // 模拟 CC-Panes 重启：新的服务实例必须接管而不是再起一个写者。
        let restarted = Arc::new(DshService::new(&paths));
        let adopted = restarted.start("tab-c", &spec).expect("adopt");
        assert_eq!(
            adopted.pid, first.pid,
            "a restarted CC-Panes must adopt, not spawn"
        );
        println!("web instance: {first:#?}");
        println!(
            "hooks bridge installed in managed web profile: {}",
            HOOK_BRIDGE_PACKAGES
                .iter()
                .all(|pkg| hook_package_dir(service.managed_home(), pkg).is_dir())
        );

        let acp = service.prepare_acp(&spec).expect("prepare acp");
        if let Ok(out) = std::env::var("DSH_LIVE_ACP_OUT") {
            let json = serde_json::json!({
                "profile": acp.profile,
                "program": acp.program,
                "args": acp.args,
                "env": acp.env.iter().cloned().collect::<HashMap<_, _>>(),
                "dshHome": acp.dsh_home,
                "webPid": first.pid,
                "webUrl": first.url,
            });
            std::fs::write(out, serde_json::to_string_pretty(&json).unwrap()).unwrap();
        }
        if step == "start" {
            println!("leaving the web instance running (pid {})", first.pid);
            return;
        }
        drop(restarted);
        // 释放两个引用：第一个不该真停。
        assert_eq!(service.stop("tab-a"), Ok(false));
        assert_eq!(service.stop("tab-b"), Ok(true));
        println!("final sync: {:#?}", service.sync_now());
    }
}
