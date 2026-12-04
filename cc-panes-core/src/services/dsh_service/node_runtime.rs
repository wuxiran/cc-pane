//! dsh 的 Node 运行时解析
//!
//! dsh 是 npm 分发的 Node 应用，入口 `lib/bin.js` 的 shebang 是 `#!/usr/bin/env node`
//! ——**跑在 PATH 上第一个 `node` 上**。而 CC-Panes（App / daemon）继承的 PATH
//! 往往是另一个 Node：实测本机 daemon 的 PATH 里排第一的是 nvm 的 v24.8.0，
//! 而 dsh 0.2.2 要求 `>=24.9.0`（alpha 已是 `^24.22.3 || >=26.13.1`），
//! 装 dsh 的却是 v26。直接 spawn `dsh` 会在 Node 版本检查处退出，用户只看到
//! 「agent 进程意外退出」。
//!
//! 这里按 dsh 自己 `package.json` 的 `engines.node` 挑一个满足的 Node：
//!
//! 1. 装 dsh 的那个 Node（与 dsh shim 同目录，npm 全局安装的常态）；
//! 2. PATH 上的 `node`；
//! 3. nvm / Volta / fnm / asdf 的版本目录（新版本优先）；
//! 4. Homebrew / 系统安装目录。
//!
//! 选中后两件事一起做：能定位 `lib/bin.js` 就直接 `node <bin.js>`（绕开 shebang
//! 与 Windows `.cmd` shim 自带的 node 探测），并把该 Node 的 bin 目录**前置到
//! 子进程 PATH**——dsh 自己再起的 `pnpm` / stdio MCP 也得用同一个 Node。
//! 一个都不满足时给出明确错误（「dsh 需要 Node ≥ X，当前 Y」），而不是让进程
//! 起来再崩。

use crate::utils::no_window_command;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use tracing::debug;

/// dsh 的 npm 包名，用来在 shim 附近认出它的 `package.json`。
const DSH_PACKAGE: &str = "@deepseek-ai/dsh";

/// 读不到 `package.json` 时的兜底要求（0.2.2 正式版的 `engines.node`）。
const FALLBACK_NODE_RANGE: &str = ">=24.9.0";

/// 一次解析好的 dsh 启动方式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DshCommand {
    /// 实际 spawn 的程序：选中的 `node`，或（找不到 bin.js 时）dsh shim 本身。
    pub program: PathBuf,
    /// 排在 dsh 自身参数之前的参数（`node` 形态时是 bin.js 路径）。
    pub prefix_args: Vec<String>,
    /// 要前置到子进程 PATH 的 Node bin 目录。
    pub node_bin_dir: Option<PathBuf>,
    /// 选中的 Node 版本（`v26.13.1`），排障用。
    pub node_version: Option<String>,
    /// dsh 包版本（读得到 package.json 时）。
    pub dsh_version: Option<String>,
}

impl DshCommand {
    /// 子进程 PATH：选中的 Node bin 目录排第一，其余沿用当前进程 PATH（去重）。
    pub fn child_path(&self) -> Option<OsString> {
        let node_bin = self.node_bin_dir.as_ref()?;
        let current = std::env::var_os("PATH").unwrap_or_default();
        let rest = std::env::split_paths(&current).filter(|dir| dir != node_bin);
        std::env::join_paths(std::iter::once(node_bin.clone()).chain(rest)).ok()
    }

    /// 生成一个已带好程序、前缀参数与 PATH 的 `Command`。
    pub fn command(&self) -> std::process::Command {
        let mut cmd = no_window_command(&self.program);
        cmd.args(&self.prefix_args);
        if let Some(path) = self.child_path() {
            cmd.env("PATH", path);
        }
        cmd
    }
}

/// dsh 的 npm 包元信息（只取我们关心的两项）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct DshPackage {
    dir: PathBuf,
    version: Option<String>,
    node_range: Option<String>,
}

/// 解析 dsh 的启动方式。
///
/// `executable_override` 来自 `[cliLaunchers.overrides.dsh] command = "..."`：
/// 可以是绝对路径，也可以是 PATH 上的名字。
pub fn resolve_dsh_command(executable_override: Option<&str>) -> Result<DshCommand, String> {
    let shim = locate_dsh(executable_override)?;
    let package = find_package(&shim);
    let range = package
        .as_ref()
        .and_then(|pkg| pkg.node_range.clone())
        .unwrap_or_else(|| FALLBACK_NODE_RANGE.to_string());

    let candidates = node_candidates(&shim);
    let mut path_node_version: Option<String> = None;
    let mut chosen: Option<(PathBuf, String)> = None;
    for candidate in &candidates {
        let Some(version) = candidate.version() else {
            continue;
        };
        if candidate.origin == NodeOrigin::Path && path_node_version.is_none() {
            path_node_version = Some(version.clone());
        }
        match satisfies(&version, &range) {
            Some(true) | None => {
                chosen = Some((candidate.node.clone(), version));
                break;
            }
            Some(false) => {
                debug!(node = %candidate.node.display(), %version, %range, "node does not satisfy dsh engines.node")
            }
        }
    }

    let Some((node, version)) = chosen else {
        let current = path_node_version
            .or_else(|| candidates.iter().find_map(NodeCandidate::version))
            .unwrap_or_else(|| "未找到 node".to_string());
        return Err(format!(
            "dsh 需要 Node {range}，当前 {current}（已检查 PATH、dsh 安装目录、nvm/Volta/fnm/asdf 与 Homebrew 下的 {} 个 Node，均不满足）。\
             请安装满足要求的 Node（例如 `nvm install 26`）后重试。 / dsh requires Node {range}, found {current}.",
            candidates.len()
        ));
    };

    let node_bin_dir = node.parent().map(Path::to_path_buf);
    let bin_js = package
        .as_ref()
        .map(|pkg| pkg.dir.join("lib").join("bin.js"))
        .filter(|path| path.is_file());
    let (program, prefix_args) = match bin_js {
        Some(bin_js) => (node, vec![bin_js.to_string_lossy().into_owned()]),
        // 认不出包结构（pnpm / Volta shim 等）：照常跑 shim，靠前置 PATH 让它的
        // `env node` 落到选中的 Node 上。
        None => (shim, Vec::new()),
    };
    Ok(DshCommand {
        program,
        prefix_args,
        node_bin_dir,
        node_version: Some(version),
        dsh_version: package.and_then(|pkg| pkg.version),
    })
}

fn locate_dsh(executable_override: Option<&str>) -> Result<PathBuf, String> {
    if let Some(raw) = executable_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let path = Path::new(raw);
        if path.is_absolute() {
            return if path.is_file() {
                Ok(path.to_path_buf())
            } else {
                Err(format!("dsh launcher override does not exist: {raw}"))
            };
        }
        return cc_cli_adapters::resolve_executable(raw)
            .map_err(|_| format!("dsh launcher override not found on PATH: {raw}"));
    }
    cc_cli_adapters::resolve_executable("dsh").map_err(|_| {
        "dsh not found on PATH — install it with `npm i -g @deepseek-ai/dsh`".to_string()
    })
}

/// 从 shim 找到 dsh 包目录。
///
/// - Unix npm：`<prefix>/bin/dsh` → 软链到 `<prefix>/lib/node_modules/@deepseek-ai/dsh/lib/bin.js`；
/// - Windows npm：`<prefix>\dsh.cmd`，包在 `<prefix>\node_modules\@deepseek-ai\dsh`。
fn find_package(shim: &Path) -> Option<DshPackage> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(real) = std::fs::canonicalize(shim) {
        roots.extend(real.ancestors().skip(1).take(4).map(Path::to_path_buf));
    }
    if let Some(dir) = shim.parent() {
        let scoped = |base: PathBuf| base.join("@deepseek-ai").join("dsh");
        roots.push(scoped(dir.join("node_modules")));
        if let Some(prefix) = dir.parent() {
            roots.push(scoped(prefix.join("lib").join("node_modules")));
        }
    }
    roots.into_iter().find_map(|dir| read_package(&dir))
}

fn read_package(dir: &Path) -> Option<DshPackage> {
    let raw = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if json.get("name").and_then(|v| v.as_str()) != Some(DSH_PACKAGE) {
        return None;
    }
    Some(DshPackage {
        dir: dir.to_path_buf(),
        version: json
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        node_range: json
            .pointer("/engines/node")
            .and_then(|v| v.as_str())
            .map(str::to_string),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeOrigin {
    /// 与 dsh shim 同目录（装 dsh 的那个 Node）。
    Sibling,
    Path,
    /// 版本管理器目录：版本号可从目录名直接读出，不必起进程。
    Managed,
    System,
}

#[derive(Debug, Clone)]
struct NodeCandidate {
    node: PathBuf,
    origin: NodeOrigin,
    /// 从目录名推出的版本（nvm `v26.13.1` / Volta `26.13.1`）。
    dir_version: Option<String>,
}

impl NodeCandidate {
    fn version(&self) -> Option<String> {
        if let Some(version) = &self.dir_version {
            return Some(version.clone());
        }
        let output = no_window_command(&self.node)
            .arg("--version")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        parse_version(&text).map(|_| text)
    }
}

fn node_file_name() -> &'static str {
    if cfg!(windows) {
        "node.exe"
    } else {
        "node"
    }
}

/// 按优先级列出候选 Node（去重）。
fn node_candidates(shim: &Path) -> Vec<NodeCandidate> {
    let mut out: Vec<NodeCandidate> = Vec::new();
    let mut push = |node: PathBuf, origin: NodeOrigin, dir_version: Option<String>| {
        if !node.is_file() {
            return;
        }
        let identity = std::fs::canonicalize(&node).unwrap_or_else(|_| node.clone());
        if out.iter().any(|existing| {
            std::fs::canonicalize(&existing.node).unwrap_or_else(|_| existing.node.clone())
                == identity
        }) {
            return;
        }
        out.push(NodeCandidate {
            node,
            origin,
            dir_version,
        });
    };

    if let Some(dir) = shim.parent() {
        push(dir.join(node_file_name()), NodeOrigin::Sibling, None);
    }
    if let Ok(node) = which::which("node") {
        push(node, NodeOrigin::Path, None);
    }
    for (bin, version) in managed_node_dirs() {
        push(bin.join(node_file_name()), NodeOrigin::Managed, version);
    }
    for bin in system_node_dirs() {
        push(bin.join(node_file_name()), NodeOrigin::System, None);
    }
    out
}

/// 版本目录 → 该版本的 bin 目录。
type BinOf = fn(&Path) -> PathBuf;

/// 版本管理器装的 Node：(bin 目录, 目录名推出的版本)，新版本在前。
fn managed_node_dirs() -> Vec<(PathBuf, Option<String>)> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let nvm = std::env::var_os("NVM_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".nvm"));
    let roots: Vec<(PathBuf, BinOf)> = vec![
        (nvm.join("versions").join("node"), |v| v.join("bin")),
        (
            home.join(".volta").join("tools").join("image").join("node"),
            |v| {
                if cfg!(windows) {
                    v.to_path_buf()
                } else {
                    v.join("bin")
                }
            },
        ),
        (
            std::env::var_os("FNM_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".local").join("share").join("fnm"))
                .join("node-versions"),
            |v| v.join("installation").join("bin"),
        ),
        (home.join(".asdf").join("installs").join("nodejs"), |v| {
            v.join("bin")
        }),
    ];
    for (root, bin_of) in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut versions: Vec<(PathBuf, String)> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter_map(|path| {
                let name = path.file_name()?.to_string_lossy().into_owned();
                parse_version(&name)?;
                Some((path, name))
            })
            .collect();
        versions.sort_by(|a, b| cc_cli_adapters::compare_version_dir_names(&b.1, &a.1));
        for (dir, name) in versions {
            out.push((bin_of(&dir), Some(name)));
        }
    }
    out
}

fn system_node_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(not(windows))]
    {
        for prefix in ["/opt/homebrew", "/usr/local"] {
            dirs.push(PathBuf::from(prefix).join("bin"));
            // `brew install node@24` 是 keg-only，不进 bin/。
            if let Ok(entries) = std::fs::read_dir(PathBuf::from(prefix).join("opt")) {
                let mut kegs: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| {
                        path.file_name()
                            .is_some_and(|name| name.to_string_lossy().starts_with("node"))
                    })
                    .collect();
                kegs.sort();
                kegs.reverse();
                dirs.extend(kegs.into_iter().map(|keg| keg.join("bin")));
            }
        }
        dirs.push(PathBuf::from("/usr/bin"));
    }
    #[cfg(windows)]
    {
        if let Some(program_files) = std::env::var_os("ProgramFiles") {
            dirs.push(PathBuf::from(program_files).join("nodejs"));
        }
        if let Some(nvm_home) = std::env::var_os("NVM_HOME") {
            if let Ok(entries) = std::fs::read_dir(PathBuf::from(nvm_home)) {
                let mut versions: Vec<PathBuf> = entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect();
                versions.sort();
                versions.reverse();
                dirs.extend(versions);
            }
        }
    }
    dirs
}

// ========== 版本与范围 ==========

/// `v26.13.1` / `26.13.1` / `24.22.3-rc.1` → (26, 13, 1)。预发布后缀忽略。
pub(crate) fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V', '=']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    let patch = parts.next().map_or(Some(0), |p| p.parse().ok())?;
    Some((major, minor, patch))
}

/// 部分版本（`24` / `24.9`），缺的段返回 None，用于 `^24` 这类写法。
fn parse_partial(raw: &str) -> Option<(u64, Option<u64>, Option<u64>)> {
    let trimmed = raw.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let wild = |p: &str| matches!(p, "x" | "X" | "*");
    let major = parts.next()?.parse().ok()?;
    let mut next = || -> Option<Option<u64>> {
        match parts.next() {
            None => Some(None),
            Some(p) if wild(p) => Some(None),
            Some(p) => p.parse().ok().map(Some),
        }
    };
    let minor = next()?;
    let patch = if minor.is_some() { next()? } else { None };
    Some((major, minor, patch))
}

/// npm 风格范围判定（`>=24.9.0`、`^24.22.3 || >=26.13.1`、`>=20 <23` …）。
///
/// 返回 None 表示范围写法看不懂——调用方按「不拦」处理：误放一个能跑的 Node
/// 远好过因为我们的解析器不全而把 dsh 整个禁掉。
pub(crate) fn satisfies(version: &str, range: &str) -> Option<bool> {
    let version = parse_version(version)?;
    let mut any = false;
    for alternative in range.split("||") {
        let comparators: Vec<&str> = alternative.split_whitespace().collect();
        if comparators.is_empty() {
            return Some(true);
        }
        let mut all = true;
        for comparator in comparators {
            if !comparator_matches(version, comparator)? {
                all = false;
            }
        }
        any |= all;
    }
    Some(any)
}

fn comparator_matches(v: (u64, u64, u64), comparator: &str) -> Option<bool> {
    if matches!(comparator, "*" | "x" | "X") {
        return Some(true);
    }
    let (op, rest) = ["^", "~", ">=", "<=", ">", "<", "="]
        .iter()
        .find_map(|op| comparator.strip_prefix(op).map(|rest| (*op, rest)))
        .unwrap_or(("", comparator));
    let (major, minor, patch) = parse_partial(rest)?;
    let floor = (major, minor.unwrap_or(0), patch.unwrap_or(0));
    Some(match op {
        ">=" => v >= floor,
        ">" => match (minor, patch) {
            (None, _) => v.0 > major,
            (Some(m), None) => (v.0, v.1) > (major, m),
            _ => v > floor,
        },
        "<=" => match (minor, patch) {
            (None, _) => v.0 <= major,
            (Some(m), None) => (v.0, v.1) <= (major, m),
            _ => v <= floor,
        },
        "<" => v < floor,
        "^" => {
            let ceiling = if major > 0 || minor.is_none() {
                (major + 1, 0, 0)
            } else if minor.unwrap_or(0) > 0 || patch.is_none() {
                (0, minor.unwrap_or(0) + 1, 0)
            } else {
                (0, 0, patch.unwrap_or(0) + 1)
            };
            v >= floor && v < ceiling
        }
        "~" => {
            let ceiling = match minor {
                None => (major + 1, 0, 0),
                Some(m) => (major, m + 1, 0),
            };
            v >= floor && v < ceiling
        }
        // 裸版本 / `=`：部分版本按前缀匹配（`24` = 24.x.x）。
        _ => v.0 == major && minor.is_none_or(|m| v.1 == m) && patch.is_none_or(|p| v.2 == p),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_node_version_output() {
        assert_eq!(parse_version("v26.13.1"), Some((26, 13, 1)));
        assert_eq!(parse_version("24.22.3-rc.1"), Some((24, 22, 3)));
        assert_eq!(parse_version("node"), None);
    }

    #[test]
    fn rc_range_rejects_the_node_that_shadowed_it_on_path() {
        // 实测：daemon PATH 上排第一的是 v24.8.0，dsh 0.2.2-rc.5 要 >=24.9.0。
        assert_eq!(satisfies("v24.8.0", ">=24.9.0"), Some(false));
        assert_eq!(satisfies("v24.9.0", ">=24.9.0"), Some(true));
        assert_eq!(satisfies("v26.13.1", ">=24.9.0"), Some(true));
    }

    #[test]
    fn alpha_range_with_caret_and_alternatives() {
        let range = "^24.22.3 || >=26.13.1";
        assert_eq!(satisfies("v24.22.3", range), Some(true));
        assert_eq!(satisfies("v24.30.0", range), Some(true));
        assert_eq!(satisfies("v24.22.2", range), Some(false));
        assert_eq!(satisfies("v25.0.0", range), Some(false));
        assert_eq!(satisfies("v26.13.0", range), Some(false));
        assert_eq!(satisfies("v26.13.1", range), Some(true));
        assert_eq!(satisfies("v28.0.0", range), Some(true));
    }

    #[test]
    fn conjunctions_tilde_and_partials() {
        assert_eq!(satisfies("v22.1.0", ">=20 <23"), Some(true));
        assert_eq!(satisfies("v23.0.0", ">=20 <23"), Some(false));
        assert_eq!(satisfies("v20.19.5", "~20.19.0"), Some(true));
        assert_eq!(satisfies("v20.20.0", "~20.19.0"), Some(false));
        assert_eq!(satisfies("v24.1.0", "24"), Some(true));
        assert_eq!(satisfies("v24.1.0", "24.x"), Some(true));
        assert_eq!(satisfies("v25.1.0", "24.x"), Some(false));
        assert_eq!(satisfies("v24.1.0", "*"), Some(true));
    }

    #[test]
    fn unreadable_range_does_not_block() {
        assert_eq!(satisfies("v24.1.0", ">=banana"), None);
    }

    #[cfg(unix)]
    #[test]
    fn finds_package_through_the_npm_bin_symlink() {
        let root = tempfile::tempdir().unwrap();
        let pkg = root.path().join("lib/node_modules/@deepseek-ai/dsh");
        std::fs::create_dir_all(pkg.join("lib")).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","version":"0.2.2-rc.5","engines":{"node":">=24.9.0"}}"#,
        )
        .unwrap();
        std::fs::write(pkg.join("lib/bin.js"), "#!/usr/bin/env node\n").unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(
            "../lib/node_modules/@deepseek-ai/dsh/lib/bin.js",
            bin.join("dsh"),
        )
        .unwrap();

        let found = find_package(&bin.join("dsh")).expect("package");
        assert_eq!(found.version.as_deref(), Some("0.2.2-rc.5"));
        assert_eq!(found.node_range.as_deref(), Some(">=24.9.0"));
        assert!(found.dir.ends_with("@deepseek-ai/dsh"));
    }

    #[cfg(unix)]
    #[test]
    fn no_qualifying_node_is_a_clear_error_not_a_crash_later() {
        let root = tempfile::tempdir().unwrap();
        let pkg = root.path().join("lib/node_modules/@deepseek-ai/dsh");
        std::fs::create_dir_all(pkg.join("lib")).unwrap();
        std::fs::write(
            pkg.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","engines":{"node":">=99.0.0"}}"#,
        )
        .unwrap();
        std::fs::write(pkg.join("lib/bin.js"), "").unwrap();
        let bin = root.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(
            "../lib/node_modules/@deepseek-ai/dsh/lib/bin.js",
            bin.join("dsh"),
        )
        .unwrap();
        let shim = bin.join("dsh");
        let error = resolve_dsh_command(Some(shim.to_str().unwrap())).unwrap_err();
        assert!(error.contains("dsh 需要 Node >=99.0.0，当前"), "{error}");
    }

    #[test]
    fn foreign_package_json_is_not_mistaken_for_dsh() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("package.json"), r#"{"name":"other"}"#).unwrap();
        assert_eq!(read_package(root.path()), None);
    }

    #[test]
    fn child_path_puts_the_chosen_node_first_without_duplicates() {
        let node_bin = PathBuf::from(if cfg!(windows) {
            r"C:\node26"
        } else {
            "/opt/node26/bin"
        });
        let command = DshCommand {
            program: node_bin.join(node_file_name()),
            prefix_args: vec!["bin.js".into()],
            node_bin_dir: Some(node_bin.clone()),
            node_version: Some("v26.13.1".into()),
            dsh_version: None,
        };
        let path = command.child_path().unwrap();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(dirs[0], node_bin);
        assert_eq!(dirs.iter().filter(|d| **d == node_bin).count(), 1);
    }

    /// 本机实测：`cargo test -p cc-panes-core live_dsh_resolution -- --ignored --nocapture`。
    #[test]
    #[ignore = "needs a real dsh install"]
    fn live_dsh_resolution() {
        println!("{:#?}", resolve_dsh_command(None));
    }
}
