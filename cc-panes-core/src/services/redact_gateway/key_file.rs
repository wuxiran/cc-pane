//! 指纹密钥持久化（docs/117 §3）：数据目录下一把 32 字节密钥，0600 权限。
//!
//! 同一数据目录的 app 与各代 daemon 共用它，进程重启后占位符不变，prompt cache 不因换代失效。
//! 读写失败时调用方退回进程内随机密钥（只是缓存稳定性变差，不影响脱敏本身）。

use std::io::Write;
use std::path::Path;

const KEY_HEX_LEN: usize = 64;

fn parse(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    // 先判 ASCII：多字节字符会让下面按字节切片落在字符中间而 panic。
    if !text.is_ascii() || text.len() != KEY_HEX_LEN {
        return None;
    }
    let mut key = [0_u8; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(key)
}

fn encode(key: &[u8; 32]) -> String {
    key.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(unix)]
fn restrict(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

fn read(path: &Path) -> std::io::Result<[u8; 32]> {
    let text = std::fs::read_to_string(path)?;
    let key = parse(&text).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "malformed redact key file")
    })?;
    // 被人放宽过权限的旧文件收回 0600。
    restrict(path)?;
    Ok(key)
}

/// 读已有密钥；没有就生成一把。写入走「临时文件 + 硬链接」：硬链接不覆盖已有文件，
/// 并发创建时输家读赢家写好的那份，读不到半截文件。
pub fn load_or_create(path: &Path) -> std::io::Result<[u8; 32]> {
    match read(path) {
        Ok(key) => return Ok(key),
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        Err(_) => {}
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut key = [0_u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut key);
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(encode(&key).as_bytes())?;
        file.sync_all()?;
    }
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(key),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read(path),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("redact-gateway.key");
        let first = load_or_create(&path).unwrap();
        let second = load_or_create(&path).unwrap();
        assert_eq!(first, second);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn non_ascii_key_text_is_rejected_without_panicking() {
        // 64 字节但含多字节字符：按字节切片会切到字符中间。
        let text = format!("é{}", "0".repeat(62));
        assert_eq!(text.len(), KEY_HEX_LEN);
        assert!(parse(&text).is_none());
    }

    #[test]
    fn malformed_key_is_an_error_not_a_silent_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("redact-gateway.key");
        std::fs::write(&path, "garbage").unwrap();
        assert!(load_or_create(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "garbage");
    }
}
