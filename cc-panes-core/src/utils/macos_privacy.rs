//! macOS 隐私保护（TCC）的两件事：①探测本进程是否已有「完全磁盘访问权限」；
//! ②查询某个进程的 responsible process（TCC 把权限记在谁名下）。
//!
//! 归属规则（实测，见 CLAUDE.md Known Gotchas 的 TCC 条）：子进程默认继承父进程的
//! responsible pid，`setsid` / 进程组 / 被 launchd 收养都不改变它；只有 posix_spawn
//! 带 `responsibility_spawnattrs_setdisclaim` 或由 launchd 直接拉起才会让子进程自立。
//! 但 responsible 进程**退出后**，它名下仍活着的后代（以及这些后代之后再 spawn 的
//! 进程）都会被当成「自己负责自己」——daemon 跨 app 重启存活时，会话里的 CLI 弹窗
//! 就会落在 node / claude 等二进制名下，给 CC-Panes 授权对它们无效。
//!
//! 完全磁盘访问权限探测不会触发系统弹窗（FDA 从不弹窗，只会 EPERM）。探测结果反映的
//! 是**本进程的 responsible app** 的授权——这正是本进程拉起的 CLI 会话会得到的授权。

use serde::{Deserialize, Serialize};

/// 完全磁盘访问权限的探测结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FullDiskAccess {
    Granted,
    Denied,
    /// 探针文件都不存在或报了非权限类错误：无法判断，调用方不应提示。
    Unknown,
}

/// 对外（Tauri 命令 / cc-panes-web `/api/device/info`）暴露的状态。
/// 非 macOS 平台整体缺失（`None`），旧客户端按缺失兼容。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacPrivacyStatus {
    pub full_disk_access: FullDiskAccess,
}

/// 单个探针的结论。`None` = 这个探针给不出结论，继续试下一个。
fn classify_probe(result: std::io::Result<()>) -> Option<FullDiskAccess> {
    match result {
        Ok(()) => Some(FullDiskAccess::Granted),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Some(FullDiskAccess::Denied)
        }
        Err(_) => None,
    }
}

/// 依次跑探针，取第一个有结论的。纯函数，供测试。
fn first_conclusive(probes: impl IntoIterator<Item = std::io::Result<()>>) -> FullDiskAccess {
    probes
        .into_iter()
        .find_map(classify_probe)
        .unwrap_or(FullDiskAccess::Unknown)
}

/// 探测完全磁盘访问权限。非 macOS 返回 `None`。
pub fn probe_mac_privacy() -> Option<MacPrivacyStatus> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let home = dirs::home_dir()?;
    // TCC.db 与 ~/Library/Safari 都只受 FDA 保护：没授权时 EPERM，且不会弹窗。
    let tcc_db = home.join("Library/Application Support/com.apple.TCC/TCC.db");
    let safari = home.join("Library/Safari");
    let probes = [
        std::fs::File::open(&tcc_db).map(|_| ()),
        std::fs::read_dir(&safari).map(|_| ()),
    ];
    Some(MacPrivacyStatus {
        full_disk_access: first_conclusive(probes),
    })
}

/// 查询 `pid` 的 responsible pid（私有 SPI，运行时 dlsym，缺失则 `None`）。
#[cfg(target_os = "macos")]
pub fn responsible_pid(pid: u32) -> Option<u32> {
    use std::sync::OnceLock;
    type ResponsiblePid = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    static FUNCTION: OnceLock<Option<ResponsiblePid>> = OnceLock::new();
    let function = FUNCTION.get_or_init(|| {
        // SAFETY: dlsym 只读符号表；符号缺失时返回空指针。
        let address = unsafe {
            libc::dlsym(
                libc::RTLD_DEFAULT,
                c"responsibility_get_pid_responsible_for_pid".as_ptr(),
            )
        };
        if address.is_null() {
            None
        } else {
            // SAFETY: libSystem 的该 SPI 签名为 pid_t -> pid_t。
            Some(unsafe { std::mem::transmute::<*mut libc::c_void, ResponsiblePid>(address) })
        }
    });
    // SAFETY: 已校验符号存在，参数不含指针。
    let responsible = unsafe { function.as_ref()?(i32::try_from(pid).ok()?) };
    (responsible > 0).then_some(responsible as u32)
}

#[cfg(not(target_os = "macos"))]
pub fn responsible_pid(_pid: u32) -> Option<u32> {
    None
}

/// `other_pid` 的 TCC 归属是否已与本进程不同（例如 daemon 是上一次 app 运行时拉起的、
/// 那个 app 已退出）。拿不到任一方的归属时返回 `false`（不据此做任何动作）。
pub fn responsibility_differs_from_self(other_pid: u32) -> bool {
    let Some(mine) = responsible_pid(std::process::id()) else {
        return false;
    };
    responsible_pid(other_pid).is_some_and(|theirs| theirs != mine)
}

/// Only for a standalone, non-interactive process. Keep the returned guard
/// alive for the process lifetime so Security.framework cannot open dialogs
/// while resolving credentials on behalf of a disconnected desktop.
#[cfg(target_os = "macos")]
pub fn suppress_background_keychain_ui(
) -> anyhow::Result<security_framework::os::macos::keychain::KeychainUserInteractionLock> {
    use security_framework::os::macos::keychain::SecKeychain;
    Ok(SecKeychain::disable_user_interaction()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn permission_denied_means_denied_and_first_conclusive_wins() {
        let probes = [
            Err(Error::from(ErrorKind::NotFound)),
            Err(Error::from(ErrorKind::PermissionDenied)),
            Ok(()),
        ];
        assert_eq!(first_conclusive(probes), FullDiskAccess::Denied);
        assert_eq!(first_conclusive([Ok(())]), FullDiskAccess::Granted);
    }

    #[test]
    fn inconclusive_probes_yield_unknown() {
        let probes = [
            Err(Error::from(ErrorKind::NotFound)),
            Err(Error::other("io")),
        ];
        assert_eq!(first_conclusive(probes), FullDiskAccess::Unknown);
    }

    #[test]
    fn status_serializes_camel_case() {
        let status = MacPrivacyStatus {
            full_disk_access: FullDiskAccess::Denied,
        };
        assert_eq!(
            serde_json::to_string(&status).unwrap(),
            r#"{"fullDiskAccess":"denied"}"#
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn spawned_child_inherits_our_responsibility() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("5")
            .spawn()
            .unwrap();
        let mine = responsible_pid(std::process::id());
        let theirs = responsible_pid(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(mine.is_some());
        assert_eq!(mine, theirs);
        assert!(!responsibility_differs_from_self(std::process::id()));
    }
}
