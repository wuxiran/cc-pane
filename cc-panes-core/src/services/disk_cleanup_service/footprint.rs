//! 删掉一个目录真正能腾出多少空间。
//!
//! 同一份数据可能被好几个文件共用：硬链接（cargo、pnpm），或 APFS 克隆（pnpm、`cp -c`）。
//! 只有把共用它的文件全部删掉才会释放，所以记下每份共用数据「一共几处、这里占几处」。
use super::usage::modified_ms;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Sharing {
    HardLink,
    #[cfg_attr(not(unix), allow(dead_code))]
    Clone,
}

/// 共用方式、所在设备、编号。
type SharedKey = (Sharing, u64, u64);

#[derive(Debug, Clone, Copy)]
struct SharedData {
    bytes: u64,
    /// 磁盘上一共有几处在用它。
    total: u32,
    /// 其中几处在统计范围内。
    here: u32,
}

enum FileSpace {
    Own(u64),
    Shared {
        key: SharedKey,
        bytes: u64,
        total: u32,
    },
}

#[derive(Debug, Default)]
pub(super) struct Footprint {
    /// 只有这个目录在用的数据。
    own: u64,
    /// 目录外也有人用的数据。
    shared: Vec<(SharedKey, SharedData)>,
    pub modified_ms: Option<u64>,
}

/// 已经清理掉的那些共用位置：剩下的目录再删时，这几处不用再等。
#[derive(Debug, Default)]
pub(super) struct Removed(HashMap<SharedKey, u32>);

impl Removed {
    pub fn add(&mut self, footprint: &Footprint) {
        for (key, data) in &footprint.shared {
            *self.0.entry(*key).or_default() += data.here;
        }
    }
}

impl Footprint {
    /// 不跟随符号链接。
    pub fn measure(paths: Vec<PathBuf>) -> Self {
        let mut stack = paths;
        let mut footprint = Self::default();
        let mut shared = HashMap::new();
        while let Some(path) = stack.pop() {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            match file_space(&path, &meta) {
                FileSpace::Own(bytes) => footprint.own += bytes,
                FileSpace::Shared { key, bytes, total } => {
                    let data = shared.entry(key).or_insert(SharedData {
                        bytes,
                        total,
                        here: 0,
                    });
                    data.here += 1;
                }
            }
            if meta.is_dir() {
                if let Ok(entries) = fs::read_dir(&path) {
                    stack.extend(entries.flatten().map(|entry| entry.path()));
                }
            } else {
                footprint.modified_ms = footprint.modified_ms.max(modified_ms(&meta));
            }
        }
        for (key, data) in shared {
            if data.here >= data.total {
                footprint.own += data.bytes;
            } else {
                footprint.shared.push((key, data));
            }
        }
        footprint
    }

    /// 目录里看得到、但单独删它腾不出来的部分。
    pub fn shared_bytes(&self, removed: &Removed) -> u64 {
        let all = self.own + self.shared.iter().map(|(_, data)| data.bytes).sum::<u64>();
        all - freed_together([self], removed)
    }
}

/// 把这些目录一起删掉能腾出的空间。互相共用的数据在这里只算一次。
pub(super) fn freed_together<'a>(
    footprints: impl IntoIterator<Item = &'a Footprint>,
    removed: &Removed,
) -> u64 {
    let mut own = 0;
    let mut merged = HashMap::<SharedKey, SharedData>::new();
    for footprint in footprints {
        own += footprint.own;
        for (key, data) in &footprint.shared {
            merged
                .entry(*key)
                .and_modify(|sum| sum.here += data.here)
                .or_insert(*data);
        }
    }
    let shared = merged
        .iter()
        .filter(|(key, data)| data.here + removed.0.get(key).copied().unwrap_or(0) >= data.total)
        .map(|(_, data)| data.bytes)
        .sum::<u64>();
    own + shared
}

#[cfg(unix)]
fn file_space(path: &std::path::Path, meta: &fs::Metadata) -> FileSpace {
    use std::os::unix::fs::MetadataExt;
    let bytes = meta.blocks() * 512;
    if !meta.is_file() || bytes == 0 {
        return FileSpace::Own(bytes);
    }
    let blocks = apfs::blocks(path);
    // 克隆后又改过的文件只有一部分是自己的。
    let own = blocks.as_ref().map_or(bytes, |blocks| blocks.private);
    if meta.nlink() > 1 {
        return FileSpace::Shared {
            key: (Sharing::HardLink, meta.dev(), meta.ino()),
            bytes: own,
            total: u32::try_from(meta.nlink()).unwrap_or(u32::MAX),
        };
    }
    match blocks {
        Some(blocks) if blocks.clones > 1 => FileSpace::Shared {
            key: (Sharing::Clone, meta.dev(), blocks.clone_id),
            bytes,
            total: blocks.clones,
        },
        _ => FileSpace::Own(own),
    }
}

/// 标准库在稳定版里拿不到硬链接数，要打开文件问系统；打不开就按独占算。
#[cfg(windows)]
fn file_space(path: &std::path::Path, meta: &fs::Metadata) -> FileSpace {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    if !meta.is_file() {
        return FileSpace::Own(0);
    }
    let bytes = meta.len();
    // 访问权限 0：只查属性，不读内容，文件正被占用时也能打开。
    let Ok(file) = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    else {
        return FileSpace::Own(bytes);
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: 句柄由 `file` 持有，调用期间有效；`info` 是可写的本地变量。
    let status = unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) };
    if status.is_err() || info.nNumberOfLinks <= 1 {
        return FileSpace::Own(bytes);
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    FileSpace::Shared {
        key: (Sharing::HardLink, info.dwVolumeSerialNumber.into(), index),
        bytes,
        total: info.nNumberOfLinks,
    }
}

#[cfg(unix)]
mod apfs {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub struct Blocks {
        /// 单独删除这个文件会释放的字节数。
        pub private: u64,
        pub clone_id: u64,
        /// 共用全部数据的文件数，包括自己。
        pub clones: u32,
    }

    /// 文件系统不支持克隆（或系统太旧）时返回 `None`。
    #[cfg(target_os = "macos")]
    pub fn blocks(path: &std::path::Path) -> Option<Blocks> {
        use std::os::unix::ffi::OsStrExt;

        const CLONE_REFCNT: u32 = 0x1000;
        const WANTED: u32 =
            libc::ATTR_CMNEXT_PRIVATESIZE | libc::ATTR_CMNEXT_CLONEID | CLONE_REFCNT;
        // 长度 4 + 实际返回了哪些属性 20 + 三个属性 8 + 8 + 4，按 4 字节紧密排列。
        const LEN: usize = 44;

        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut request = libc::attrlist {
            bitmapcount: libc::ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: libc::ATTR_CMN_RETURNED_ATTRS,
            volattr: 0,
            dirattr: 0,
            fileattr: 0,
            forkattr: WANTED,
        };
        let mut reply = [0u8; LEN];
        // SAFETY: `path` 以 NUL 结尾；`request` 和 `reply` 在调用期间有效，长度如实传入，
        // 内核最多写 `LEN` 字节。
        let status = unsafe {
            libc::getattrlist(
                path.as_ptr(),
                std::ptr::from_mut(&mut request).cast(),
                reply.as_mut_ptr().cast(),
                LEN,
                libc::FSOPT_NOFOLLOW | libc::FSOPT_ATTR_CMN_EXTENDED,
            )
        };
        let u32_at = |at: usize| u32::from_ne_bytes(reply[at..at + 4].try_into().expect("4 bytes"));
        let u64_at = |at: usize| u64::from_ne_bytes(reply[at..at + 8].try_into().expect("8 bytes"));
        // 缺任何一项时后面的偏移都对不上，整个不用。
        (status == 0 && u32_at(0) as usize == LEN && u32_at(20) == WANTED).then(|| Blocks {
            private: u64_at(24),
            clone_id: u64_at(32),
            clones: u32_at(40),
        })
    }

    #[cfg(not(target_os = "macos"))]
    pub fn blocks(_path: &std::path::Path) -> Option<Blocks> {
        None
    }
}
