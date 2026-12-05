//! 界面插件（docs/101 方案 A：受信插件，跑在主窗口）。
//!
//! 一个插件是 `<data_dir>/plugins/<id>/` 下带 `plugin.json` 的目录，前端经
//! `ccplugin://` 协议按 ES 模块加载它的 `entries.web`。本服务只管磁盘：
//! 清单校验、安装（先落 `.staging-*` 再 rename）、卸载、启用状态、按插件解析文件路径。
//!
//! 插件拥有和 CC-Panes 主窗口相同的权限，这里的校验只防「装坏」和路径穿越，不是沙盒。

use crate::utils::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use tracing::warn;

/// 宿主支持的最高插件接口版本；清单的 `apiVersion` 比它新时拒绝安装和加载。
/// 2 起新增 `activitybar.view` / `app.background` / `panes.overlay` 挂载点和 data / llm / files 接口。
pub const PLUGIN_HOST_API_VERSION: u32 = 2;
/// 已知权限：`ui` 挂界面，`sessions` 读会话状态，`layout` 读窗格几何，`data` 持久化 JSON 文档，
/// `llm` 调已配置的大模型，`files` 选本地文件 / 导入媒体，`workspaces` 读写工作空间和项目登记，
/// `launch` 开新的 CLI 标签，`fs` 往用户选的 / 插件新建的目录里铺文件。
/// 未知权限一律拒绝，免得清单写了宿主不懂的能力。
pub const KNOWN_PLUGIN_PERMISSIONS: &[&str] = &[
    "ui",
    "sessions",
    "layout",
    "data",
    "llm",
    "files",
    "workspaces",
    "launch",
    "fs",
];

const MANIFEST_FILE: &str = "plugin.json";
const STATE_FILE: &str = "state.json";
const MAX_PLUGIN_FILES: usize = 500;
const MAX_PLUGIN_BYTES: u64 = 20 * 1024 * 1024;
/// 安装时跳过的目录（开发目录里常见，插件运行用不到）。
const SKIPPED_DIRS: &[&str] = &[".git", "node_modules"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PluginLocale {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntries {
    /// ES 模块，导出 `activate(host)`。
    pub web: String,
    #[serde(default)]
    pub styles: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub api_version: u32,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    /// 另一种界面语言下的名字和描述（键为 `en` / `zh`）。
    #[serde(default)]
    pub locales: BTreeMap<String, PluginLocale>,
    pub entries: PluginEntries,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginSource {
    /// 已装在插件目录里。
    Installed,
    /// 随 App 打包的示例，还没装。
    Example,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    /// 目录名；清单读不出来时也有。
    pub id: String,
    pub source: PluginSource,
    pub manifest: Option<PluginManifest>,
    pub enabled: bool,
    /// 清单坏了、接口版本太新等：有值时前端不加载它。
    pub error: Option<String>,
    pub dir: String,
    /// 已装插件随包也带了一份、且版本不同：随包那份的版本（插件页显示「更新」）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundled_version: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PluginState {
    #[serde(default)]
    enabled: BTreeMap<String, bool>,
}

pub struct PluginService {
    root: PathBuf,
    examples: Option<PathBuf>,
    data_root: PathBuf,
    lock: parking_lot::Mutex<()>,
    /// 数据文档读写锁（和安装锁分开，读写数据不用等安装）。
    data_lock: parking_lot::Mutex<()>,
    /// `fs` 权限的授权根目录（插件 id → 目录），只在本次运行内有效。
    grants: parking_lot::Mutex<std::collections::HashMap<String, Vec<PathBuf>>>,
}

impl PluginService {
    /// @param root 插件目录（`<data_dir>/plugins`），用到时才创建。
    /// @param examples 打包的示例 / 官方插件目录；没有时示例区为空。
    /// @param data_root 插件数据目录（`<data_dir>/plugin-data`），用到时才创建。
    pub fn new(root: PathBuf, examples: Option<PathBuf>, data_root: PathBuf) -> Self {
        Self {
            root,
            examples,
            data_root,
            lock: parking_lot::Mutex::new(()),
            data_lock: parking_lot::Mutex::new(()),
            grants: parking_lot::Mutex::new(std::collections::HashMap::new()),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn data_root(&self) -> &Path {
        &self.data_root
    }

    /// 已安装、已启用且清单声明了 `permission` 的插件才放行。后端接口（data / media）都先过这里：
    /// 前端也会检查，这里按磁盘上的清单再核一遍，免得绕过宿主对象直接 invoke。
    pub fn require_permission(&self, id: &str, permission: &str) -> AppResult<PluginManifest> {
        validate_id(id)?;
        let dir = self.root.join(id);
        let manifest =
            read_manifest(&dir).map_err(|_| AppError::from(format!("插件 {id} 没有安装")))?;
        if manifest.id != id {
            return Err(AppError::from(format!("插件 {id} 的清单 id 不一致")));
        }
        if !self.read_state().enabled.get(id).copied().unwrap_or(false) {
            return Err(AppError::from(format!("插件 {id} 没有启用")));
        }
        if !manifest.permissions.iter().any(|p| p == permission) {
            return Err(AppError::from(format!(
                "插件 {id} 没有在 plugin.json 里声明「{permission}」权限"
            )));
        }
        Ok(manifest)
    }

    /// 已装插件 + 还没装的打包示例。已装的按名字排序，示例排在后面。
    pub fn list(&self) -> Vec<PluginInfo> {
        let state = self.read_state();
        let mut installed: Vec<PluginInfo> = list_plugin_dirs(&self.root)
            .into_iter()
            .map(|(id, dir)| {
                let enabled = state.enabled.get(&id).copied().unwrap_or(false);
                describe(id, dir, PluginSource::Installed, enabled)
            })
            .collect();
        installed.sort_by_key(sort_key);
        if let Some(bundled_root) = self.examples.as_deref() {
            for info in installed.iter_mut() {
                let bundled = read_manifest(&bundled_root.join(&info.id)).ok();
                let current = info.manifest.as_ref().map(|m| m.version.as_str());
                info.bundled_version = bundled
                    .filter(|b| Some(b.version.as_str()) != current)
                    .map(|b| b.version);
            }
        }
        let mut examples: Vec<PluginInfo> = self
            .examples
            .as_deref()
            .map(list_plugin_dirs)
            .unwrap_or_default()
            .into_iter()
            .filter(|(id, _)| !installed.iter().any(|p| &p.id == id))
            .map(|(id, dir)| describe(id, dir, PluginSource::Example, false))
            .collect();
        examples.sort_by_key(sort_key);
        installed.extend(examples);
        installed
    }

    /// 读一个待安装目录的清单（安装确认框用），不复制任何东西。
    pub fn inspect(&self, source: &Path) -> AppResult<PluginManifest> {
        let manifest = read_manifest(source)?;
        validate_manifest(&manifest, source)?;
        Ok(manifest)
    }

    /// 从目录安装（或覆盖升级）。新装的默认启用；升级保留原来的开关。
    pub fn install_from_dir(&self, source: &Path) -> AppResult<PluginManifest> {
        let manifest = self.inspect(source)?;
        let _guard = self.lock.lock();
        fs::create_dir_all(&self.root)?;
        let staging = self.root.join(format!(".staging-{}", uuid::Uuid::new_v4()));
        let result = (|| {
            copy_plugin_tree(source, &staging)?;
            // 复制后再校验一遍：源目录在复制途中被改的情况也拦住
            let staged = read_manifest(&staging)?;
            validate_manifest(&staged, &staging)?;
            if staged.id != manifest.id {
                return Err(AppError::from("插件清单在安装过程中被修改"));
            }
            let target = self.root.join(&manifest.id);
            if target.exists() {
                let trash = self.root.join(format!(".trash-{}", uuid::Uuid::new_v4()));
                fs::rename(&target, &trash)?;
                if let Err(err) = fs::remove_dir_all(&trash) {
                    warn!(path = %trash.display(), %err, "plugin: failed to remove replaced plugin dir");
                }
            }
            fs::rename(&staging, &target)?;
            Ok(())
        })();
        if result.is_err() && staging.exists() {
            let _ = fs::remove_dir_all(&staging);
        }
        result?;
        let mut state = self.read_state();
        state.enabled.entry(manifest.id.clone()).or_insert(true);
        self.write_state(&state)?;
        Ok(manifest)
    }

    /// 安装打包的示例插件。
    pub fn install_example(&self, id: &str) -> AppResult<PluginManifest> {
        validate_id(id)?;
        let dir = self
            .examples
            .as_ref()
            .map(|root| root.join(id))
            .filter(|dir| dir.is_dir())
            .ok_or_else(|| AppError::from(format!("没有示例插件 {id}")))?;
        self.install_from_dir(&dir)
    }

    /// 卸载插件。数据目录（`plugin-data/<id>`）默认保留，重装后还能接着用；
    /// `purge_data` 为 true 时一并删除。
    pub fn uninstall(&self, id: &str, purge_data: bool) -> AppResult<()> {
        validate_id(id)?;
        let _guard = self.lock.lock();
        let dir = self.root.join(id);
        if dir.exists() {
            fs::remove_dir_all(&dir)?;
        }
        let mut state = self.read_state();
        if state.enabled.remove(id).is_some() {
            self.write_state(&state)?;
        }
        self.clear_grants(id);
        if purge_data {
            let _data_guard = self.data_lock.lock();
            let data = self.data_root.join(id);
            if data.exists() {
                fs::remove_dir_all(&data)?;
            }
        }
        Ok(())
    }

    pub fn set_enabled(&self, id: &str, enabled: bool) -> AppResult<()> {
        validate_id(id)?;
        let _guard = self.lock.lock();
        if !self.root.join(id).join(MANIFEST_FILE).is_file() {
            return Err(AppError::from(format!("插件 {id} 没有安装")));
        }
        let mut state = self.read_state();
        state.enabled.insert(id.to_string(), enabled);
        if !enabled {
            self.clear_grants(id);
        }
        self.write_state(&state)
    }

    /// `ccplugin://` 协议用：插件目录里的一个普通文件，拒绝 `..`、绝对路径和指到目录外的符号链接。
    pub fn resolve_file(&self, id: &str, relative: &str) -> AppResult<PathBuf> {
        validate_id(id)?;
        let relative = safe_relative(relative)?;
        let dir = self.root.join(id);
        let base = dunce::canonicalize(&dir).map_err(|_| AppError::from("插件不存在"))?;
        let file =
            dunce::canonicalize(dir.join(relative)).map_err(|_| AppError::from("文件不存在"))?;
        if !file.starts_with(&base) || !file.is_file() {
            return Err(AppError::from("文件不存在"));
        }
        Ok(file)
    }

    fn read_state(&self) -> PluginState {
        let path = self.root.join(STATE_FILE);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|err| {
                warn!(path = %path.display(), %err, "plugin: state.json is invalid, treating all plugins as disabled");
                PluginState::default()
            }),
            Err(_) => PluginState::default(),
        }
    }

    fn write_state(&self, state: &PluginState) -> AppResult<()> {
        fs::create_dir_all(&self.root)?;
        let path = self.root.join(STATE_FILE);
        let tmp = self.root.join(format!(".{STATE_FILE}.tmp"));
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(state).map_err(|e| AppError::from(e.to_string()))?,
        )?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }
}

fn sort_key(info: &PluginInfo) -> String {
    info.manifest
        .as_ref()
        .map(|m| m.name.to_lowercase())
        .unwrap_or_else(|| info.id.clone())
}

/// 根目录下的插件子目录（跳过 `.staging-*` 等点开头的目录和不合法的名字）。
fn list_plugin_dirs(root: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            validate_id(&name).ok().map(|_| (name, entry.path()))
        })
        .collect()
}

fn describe(id: String, dir: PathBuf, source: PluginSource, enabled: bool) -> PluginInfo {
    let checked = read_manifest(&dir).and_then(|manifest| {
        validate_manifest(&manifest, &dir)?;
        if manifest.id != id {
            return Err(AppError::from(format!(
                "清单里的 id「{}」和目录名「{id}」不一致",
                manifest.id
            )));
        }
        Ok(manifest)
    });
    let (manifest, error) = match checked {
        Ok(manifest) => (Some(manifest), None),
        // 清单能读但校验不过时仍把它交给前端，好显示名字
        Err(err) => (read_manifest(&dir).ok(), Some(err.to_string())),
    };
    PluginInfo {
        id,
        source,
        manifest,
        enabled,
        error,
        dir: dir.to_string_lossy().to_string(),
        bundled_version: None,
    }
}

fn read_manifest(dir: &Path) -> AppResult<PluginManifest> {
    let path = dir.join(MANIFEST_FILE);
    let text = fs::read_to_string(&path)
        .map_err(|_| AppError::from(format!("{} 里没有 plugin.json", dir.display())))?;
    serde_json::from_str(&text)
        .map_err(|err| AppError::from(format!("plugin.json 格式不对：{err}")))
}

pub(crate) fn validate_id(id: &str) -> AppResult<()> {
    let ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-');
    if ok {
        Ok(())
    } else {
        Err(AppError::from(format!(
            "插件 id「{id}」不合法：只能用小写字母、数字和 -"
        )))
    }
}

fn validate_manifest(manifest: &PluginManifest, dir: &Path) -> AppResult<()> {
    validate_id(&manifest.id)?;
    if manifest.name.trim().is_empty() || manifest.version.trim().is_empty() {
        return Err(AppError::from("plugin.json 缺少 name 或 version"));
    }
    if manifest.api_version == 0 || manifest.api_version > PLUGIN_HOST_API_VERSION {
        return Err(AppError::from(format!(
            "插件需要接口版本 {}，当前 CC-Panes 支持到 {PLUGIN_HOST_API_VERSION}，请先升级 CC-Panes",
            manifest.api_version
        )));
    }
    if let Some(unknown) = manifest
        .permissions
        .iter()
        .find(|p| !KNOWN_PLUGIN_PERMISSIONS.contains(&p.as_str()))
    {
        return Err(AppError::from(format!("不认识的权限「{unknown}」")));
    }
    check_entry(dir, &manifest.entries.web, &["js", "mjs"])?;
    for style in &manifest.entries.styles {
        check_entry(dir, style, &["css"])?;
    }
    Ok(())
}

fn check_entry(dir: &Path, entry: &str, extensions: &[&str]) -> AppResult<()> {
    let relative = safe_relative(entry)?;
    let ext_ok = relative
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.contains(&e));
    if !ext_ok {
        return Err(AppError::from(format!("入口文件「{entry}」类型不对")));
    }
    if !dir.join(&relative).is_file() {
        return Err(AppError::from(format!("缺少入口文件「{entry}」")));
    }
    Ok(())
}

/// 只允许普通的相对路径分段。
pub(crate) fn safe_relative(path: &str) -> AppResult<PathBuf> {
    let candidate = Path::new(path);
    let mut out = PathBuf::new();
    for component in candidate.components() {
        match component {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            _ => return Err(AppError::from(format!("路径「{path}」不合法"))),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(AppError::from("路径为空"));
    }
    Ok(out)
}

/// 复制插件目录：不跟随符号链接，跳过 `.git` / `node_modules`，限制文件数和总大小。
fn copy_plugin_tree(source: &Path, target: &Path) -> AppResult<()> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    copy_dir(source, target, &mut files, &mut bytes)
}

fn copy_dir(source: &Path, target: &Path, files: &mut usize, bytes: &mut u64) -> AppResult<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        let meta = fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if SKIPPED_DIRS.iter().any(|skip| name == *skip) {
                continue;
            }
            copy_dir(&entry.path(), &target.join(&name), files, bytes)?;
        } else if meta.is_file() {
            *files += 1;
            *bytes += meta.len();
            if *files > MAX_PLUGIN_FILES || *bytes > MAX_PLUGIN_BYTES {
                return Err(AppError::from(format!(
                    "插件太大：最多 {MAX_PLUGIN_FILES} 个文件、{} MB",
                    MAX_PLUGIN_BYTES / 1024 / 1024
                )));
            }
            fs::copy(entry.path(), target.join(&name))?;
        }
    }
    Ok(())
}

#[path = "plugin_data.rs"]
mod data;
pub use data::{PluginMediaFile, MAX_PLUGIN_DOC_BYTES, MAX_PLUGIN_MEDIA_BYTES};

#[path = "plugin_fs.rs"]
mod plugin_fs;
pub use plugin_fs::{resolve_user_path, PluginTreeFile, PluginTreeReport};

#[cfg(test)]
#[path = "plugin_service_tests.rs"]
mod tests;
