//! `cc-panes-ctl send <path>`：把文件发到已配对的手机（docs/119）。
//!
//! 直接写一条 toPhone 传输记录（与桌面 app、cc-panes-web 共用 `<data>/transfers/`），
//! 不需要桌面 app 在跑；cc-panes-web 运行时会补发推送，手机前台拉取也能看到。
use std::path::{Path, PathBuf};

use cc_panes_core::services::{CreateToPhone, DeviceTokenService, TransferService};
use serde_json::json;

use super::{candidates, print_json, CommandContext};
use crate::cli::CliExit;

/// 相对路径按当前目录补全。
pub(crate) fn absolute_path(raw: &str, cwd: &Path) -> PathBuf {
    let path = Path::new(raw.trim());
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

/// `--device` 可给令牌 id 或设备名（不区分大小写）。
pub(crate) fn resolve_device(devices: &[(String, String)], key: &str) -> Result<String, CliExit> {
    let key = key.trim();
    if let Some((id, _)) = devices.iter().find(|(id, _)| id == key) {
        return Ok(id.clone());
    }
    let lower = key.to_lowercase();
    let matches: Vec<&(String, String)> = devices
        .iter()
        .filter(|(_, name)| name.to_lowercase() == lower)
        .collect();
    match matches.as_slice() {
        [(id, _)] => Ok(id.clone()),
        [] => Err(CliExit::argument(format!(
            "找不到已配对设备 '{key}'（设置 → Web 访问 → 其他设备 里能看到设备名）"
        ))),
        _ => Err(CliExit::argument(format!(
            "有多台设备叫 '{key}'，请改用 id"
        ))),
    }
}

pub(crate) fn send(
    context: &CommandContext,
    path: &str,
    note: Option<String>,
    device: Option<String>,
) -> Result<(), CliExit> {
    let mut selected = candidates(context)?;
    if selected.len() != 1 {
        return Err(CliExit::argument(
            "send 需要唯一数据目录；请使用 --dev、--release、--data-dir，或设置 CC_PANES_DATA_DIR",
        ));
    }
    let data_dir = selected.remove(0).path;
    let cwd = std::env::current_dir()
        .map_err(|error| CliExit::source(format!("读取当前目录失败: {error}")))?;
    let absolute = absolute_path(path, &cwd);
    let tokens = DeviceTokenService::in_data_dir(&data_dir);
    let devices: Vec<(String, String)> = tokens
        .list()
        .into_iter()
        .map(|record| (record.id, record.name))
        .collect();
    let device_id = device
        .as_deref()
        .map(|key| resolve_device(&devices, key))
        .transpose()?;
    let service = TransferService::in_data_dir(&data_dir);
    let record = service
        .create_to_phone(CreateToPhone {
            path: absolute.to_string_lossy().to_string(),
            device_id,
            note,
            sender: Some("cli".to_string()),
            sender_label: Some("cc-panes-ctl".to_string()),
        })
        .map_err(|error| CliExit::argument(error.to_string()))?;
    if context.json {
        return print_json(&json!({
            "transfer": record.view(None),
            "pairedDevices": devices.len(),
        }));
    }
    println!(
        "已发出 {}（{} 字节）→ {}",
        record.file_name,
        record.size,
        record
            .target_device_id
            .as_deref()
            .and_then(|id| devices
                .iter()
                .find(|(d, _)| d == id)
                .map(|(_, n)| n.as_str()))
            .unwrap_or("所有已配对设备")
    );
    if devices.is_empty() {
        eprintln!("提示：还没有已配对的手机，在 设置 → Web 访问 → 其他设备 生成配对码后用 CC-Panes App 扫码配对");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{absolute_path, resolve_device};
    use std::path::Path;

    #[test]
    fn relative_paths_join_cwd() {
        assert_eq!(
            absolute_path("/a/b.txt", Path::new("/cwd")),
            Path::new("/a/b.txt")
        );
        assert_eq!(
            absolute_path(" out/r.pdf", Path::new("/cwd")),
            Path::new("/cwd/out/r.pdf")
        );
    }

    #[test]
    fn device_resolves_by_id_then_name() {
        let devices = vec![
            ("id-1".to_string(), "Wu iPhone".to_string()),
            ("id-2".to_string(), "Pixel".to_string()),
            ("id-3".to_string(), "pixel".to_string()),
        ];
        assert_eq!(resolve_device(&devices, "id-2").unwrap(), "id-2");
        assert_eq!(resolve_device(&devices, "wu iphone").unwrap(), "id-1");
        assert!(resolve_device(&devices, "PIXEL").is_err(), "ambiguous");
        assert!(resolve_device(&devices, "nope").is_err());
    }
}
