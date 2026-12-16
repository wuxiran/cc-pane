//! 从 Weixin.dll 代码段提取 internal_db_key 候选（PE 解析 + 机器码模式匹配，跨平台可测）。
//!
//! 微信 4.x 内存里的原始密钥需与一个「内部密钥」XOR 后才是真正库密钥。该内部密钥以
//! 立即数编入 Weixin.dll 代码段：连续 4 条 `mov rdx, imm64`（48 BA + 8 字节），各间隔
//! 3~8 字节，最后紧跟 `test rax, rax`（48 85 C0）；4 个立即数拼成 32 字节即一个候选。
//! 手写 PE 解析（只需 section 表 + Characteristics），不引 goblin。

use anyhow::{bail, Result};
use std::path::{Path, PathBuf};

pub const KEY_SZ: usize = 32;
const IMAGE_SCN_CNT_CODE: u32 = 0x0000_0020;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;

/// 解析 PE，返回所有「代码/可执行」节的原始数据切片。非法 PE 返回 Err。
pub fn code_sections(blob: &[u8]) -> Result<Vec<&[u8]>> {
    if blob.len() < 0x40 || &blob[0..2] != b"MZ" {
        bail!("不是 PE 文件（缺 MZ）");
    }
    let e_lfanew = u32::from_le_bytes([blob[0x3C], blob[0x3D], blob[0x3E], blob[0x3F]]) as usize;
    if e_lfanew + 24 > blob.len() || &blob[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        bail!("不是 PE 文件（缺 PE 签名）");
    }
    let coff = e_lfanew + 4;
    let num_sections = u16::from_le_bytes([blob[coff + 2], blob[coff + 3]]) as usize;
    let size_opt_hdr = u16::from_le_bytes([blob[coff + 16], blob[coff + 17]]) as usize;
    let sect_table = coff + 20 + size_opt_hdr;

    let mut out = Vec::new();
    for i in 0..num_sections {
        let base = sect_table + i * 40;
        if base + 40 > blob.len() {
            break;
        }
        let sh = &blob[base..base + 40];
        let size_raw = u32::from_le_bytes([sh[16], sh[17], sh[18], sh[19]]) as usize;
        let ptr_raw = u32::from_le_bytes([sh[20], sh[21], sh[22], sh[23]]) as usize;
        let chars = u32::from_le_bytes([sh[36], sh[37], sh[38], sh[39]]);
        if chars & (IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE) == 0 {
            continue;
        }
        if ptr_raw + size_raw <= blob.len() && size_raw > 0 {
            out.push(&blob[ptr_raw..ptr_raw + size_raw]);
        }
    }
    Ok(out)
}

/// 在一段机器码里扫描 internal_db_key 候选，去重保序。
pub fn scan_internal_keys(data: &[u8]) -> Vec<[u8; KEY_SZ]> {
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut i = 0usize;
    while i + 10 <= data.len() {
        if data[i] == 0x48 && data[i + 1] == 0xBA {
            if let Some((key, end)) = try_match_at(data, i) {
                if seen.insert(key) {
                    keys.push(key);
                }
                i = end; // 非重叠，继续
                continue;
            }
        }
        i += 1;
    }
    keys
}

/// 从位置 i（指向第一个 48 BA）尝试匹配完整模式，成功返回 (32字节密钥, 匹配结束偏移)。
fn try_match_at(data: &[u8], i: usize) -> Option<([u8; KEY_SZ], usize)> {
    let mut key = [0u8; KEY_SZ];
    // 第一个立即数
    if i + 10 > data.len() {
        return None;
    }
    key[0..8].copy_from_slice(&data[i + 2..i + 10]);
    let mut pos = i + 10;

    // 再匹配 3 个 48 BA imm64，间隔 3~8（非贪婪 => 先试最短间隔）
    for slot in 1..4 {
        let mut matched = None;
        for gap in 3..=8usize {
            let p = pos + gap;
            if p + 10 <= data.len() && data[p] == 0x48 && data[p + 1] == 0xBA {
                key[slot * 8..slot * 8 + 8].copy_from_slice(&data[p + 2..p + 10]);
                matched = Some(p + 10);
                break;
            }
        }
        pos = matched?;
    }

    // 最后 48 85 C0
    for gap in 3..=8usize {
        let p = pos + gap;
        if p + 3 <= data.len() && data[p] == 0x48 && data[p + 1] == 0x85 && data[p + 2] == 0xC0 {
            return Some((key, p + 3));
        }
    }
    None
}

/// 扫描整个 DLL 文件的代码段，返回去重候选。
pub fn extract_internal_db_keys(dll_path: &Path) -> Result<Vec<[u8; KEY_SZ]>> {
    let blob = std::fs::read(dll_path)?;
    let mut keys = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for section in code_sections(&blob)? {
        for k in scan_internal_keys(section) {
            if seen.insert(k) {
                keys.push(k);
            }
        }
    }
    log::info!(
        "从 {} 提取到 {} 个 internal_db_key 候选",
        dll_path.display(),
        keys.len()
    );
    Ok(keys)
}

/// 按版本号从新到旧列出 base 下形如 `4.x.y` 的版本子目录。
#[cfg(windows)]
fn version_dirs(base: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = match std::fs::read_dir(base) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_dir()
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.chars().next().is_some_and(|c| c.is_ascii_digit()))
            })
            .collect(),
        Err(_) => return Vec::new(),
    };
    dirs.sort_by_key(|a| std::cmp::Reverse(ver_key(a))); // 倒序
    dirs
}

#[cfg(windows)]
fn ver_key(p: &Path) -> Vec<u32> {
    p.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .split('.')
        .map(|s| s.parse::<u32>().unwrap_or(0))
        .collect()
}

/// 定位 Weixin.dll。Windows 专属（注册表 + Program Files）。
#[cfg(windows)]
pub fn resolve_weixin_dll(install_path: Option<&str>) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(p) = install_path {
        roots.push(PathBuf::from(p));
    }
    if let Some(p) = registry_install_path() {
        roots.push(PathBuf::from(p));
    }
    roots.push(PathBuf::from(r"C:\Program Files\Tencent\Weixin"));
    roots.push(PathBuf::from(r"C:\Program Files (x86)\Tencent\Weixin"));

    for root in roots {
        if !root.exists() {
            continue;
        }
        let direct = root.join("Weixin.dll");
        if direct.is_file() {
            return Some(direct);
        }
        for vd in version_dirs(&root) {
            let cand = vd.join("Weixin.dll");
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    log::warn!("未找到 Weixin.dll");
    None
}

#[cfg(windows)]
fn registry_install_path() -> Option<String> {
    let key = windows_registry::CURRENT_USER
        .open(r"SOFTWARE\Tencent\Weixin")
        .ok()?;
    key.get_string("InstallPath").ok()
}

#[cfg(not(windows))]
pub fn resolve_weixin_dll(_install_path: Option<&str>) -> Option<PathBuf> {
    None
}

#[cfg(test)]
#[path = "dll_scan_tests.rs"]
mod tests;
