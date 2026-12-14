use crate::constants::{
    fs_limits::{MAX_DIR_ENTRIES, MAX_READ_SIZE, MAX_WRITE_SIZE},
    history::BUILTIN_IGNORE_PATTERNS,
};
use crate::models::filesystem::{
    DirListing, FileContent, FsEntry, ProjectContentMatch, ProjectContentSearchResult,
    ProjectFileSearchResult,
};
use crate::utils::error::AppError;
use crate::utils::path_normalize::simplify_path;
use crate::utils::AppResult;
use encoding_rs::Encoding;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tracing::debug;

/// 只读目录前缀（这些目录下的文件不允许编辑）
const READONLY_PREFIXES: &[&str] = &["node_modules", ".git"];

#[derive(Debug, Clone, Copy)]
pub struct ContentSearchLimits {
    pub max_results: usize,
    pub max_file_size: u64,
    pub timeout: Duration,
}

impl Default for ContentSearchLimits {
    fn default() -> Self {
        Self {
            max_results: 300,
            max_file_size: 1024 * 1024,
            timeout: Duration::from_secs(5),
        }
    }
}

enum ContentFileSearchOutcome {
    Continue,
    LimitReached,
    TimedOut,
}

pub struct FileSystemService;

impl Default for FileSystemService {
    fn default() -> Self {
        Self::new()
    }
}

impl FileSystemService {
    pub fn new() -> Self {
        Self
    }

    /// 校验路径安全性（路径沙箱）
    ///
    /// 返回值经 [`simplify_path`] 剥掉 Windows `\\?\` verbatim 前缀：`list_directory`
    /// 与 `entry_from_path` 会把它交给前端文件树，带前缀的路径一旦被用作 PTY cwd
    /// 就会复现 `docs/35-unc-path-contamination.md` 的崩法。
    ///
    /// **顺序不可调整**：`canonicalize` 同时承担路径边界校验（防 `..` 逃逸、解析
    /// 符号链接），剥前缀必须发生在 `validate_system_path` 通过**之后**，
    /// 否则就改变了校验语义本身。
    fn validate_path(path: &str) -> AppResult<PathBuf> {
        let p = Self::validate_path_syntax(path)?;
        let canonical = p
            .canonicalize()
            .map_err(|e| format!("Invalid path '{}': {}", path, e))?;
        Self::validate_system_path(&canonical)?;
        Ok(simplify_path(canonical))
    }

    fn validate_path_syntax(path: &str) -> AppResult<PathBuf> {
        if path.is_empty() {
            return Err("Path cannot be empty".into());
        }
        let p = PathBuf::from(path);
        for component in p.components() {
            if let std::path::Component::ParentDir = component {
                return Err(format!("Path contains illegal '..' component: {}", path).into());
            }
        }
        Ok(p)
    }

    fn validate_system_path(#[allow(unused_variables)] path: &Path) -> AppResult<()> {
        // 确保不是系统关键路径
        #[cfg(windows)]
        {
            let path_str = path.to_string_lossy().to_lowercase();
            // 使用环境变量获取系统目录，不硬编码驱动器号
            let blocked: Vec<String> = [
                std::env::var("WINDIR").ok(),
                std::env::var("ProgramFiles").ok(),
                std::env::var("ProgramFiles(x86)").ok(),
                std::env::var("SystemRoot").ok(),
            ]
            .into_iter()
            .flatten()
            .map(|p| p.to_lowercase())
            .collect();
            for dir in &blocked {
                if path_str.starts_with(dir.as_str()) {
                    return Err("Access to system directories is not allowed".into());
                }
            }
        }
        Ok(())
    }

    /// 解析用于「删除 / 移动」的叶子路径：**保留最后一级符号链接本身**，绝不
    /// canonicalize 到链接目标。仅规范化父目录，既维持路径边界检查，也允许删除悬空链接。
    ///
    /// 关键防线：**不能对原始字符串直接 `symlink_metadata`**。当路径带尾部分隔符
    /// （如 `link/`）时，操作系统会把最终组件当目录解析，从而**跟随**目录符号链接；
    /// 若据此判定为「非符号链接」再走 `canonicalize`，就会落到目标目录并对**目标**
    /// 执行 `remove_dir_all`，永久删除链接指向的真实目录（数据丢失）。
    /// 因此这里先只规范化父目录，再用 `file_name` 重建叶子——既剥掉尾部分隔符，
    /// 又保证最终组件（可能是 symlink）本身不会被跟随。
    fn validate_delete_path(path: &str) -> AppResult<PathBuf> {
        let entry_path = Self::validate_path_syntax(path)?;
        let file_name = entry_path
            .file_name()
            .ok_or_else(|| format!("Invalid path '{}': missing file name", path))?;
        let parent = entry_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let canonical_parent = parent
            .canonicalize()
            .map_err(|e| format!("Invalid path '{}': {}", path, e))?;
        Self::validate_system_path(&canonical_parent)?;
        let leaf = canonical_parent.join(file_name);
        // 叶子本身也要过系统路径边界检查（非 symlink 时它就是最终规范路径）。
        Self::validate_system_path(&leaf)?;
        Ok(leaf)
    }

    /// 判断是否隐藏（接受已有 metadata，避免重复 I/O）
    fn is_hidden_with_meta(
        name: &str,
        #[allow(unused_variables)] meta: Option<&fs::Metadata>,
    ) -> bool {
        #[cfg(windows)]
        let hidden_attr = meta.is_some_and(Self::is_hidden_win_attr);
        #[cfg(not(windows))]
        let hidden_attr = false;
        name.starts_with('.') || hidden_attr
    }

    /// Windows 隐藏属性检查（纯属性判断，无 I/O）
    #[cfg(windows)]
    fn is_hidden_win_attr(meta: &fs::Metadata) -> bool {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
    }

    /// 判断是否为只读路径（大小写不敏感，兼容 Windows）
    fn is_readonly_path(path: &Path) -> bool {
        for component in path.components() {
            if let std::path::Component::Normal(seg) = component {
                let seg_lower = seg.to_string_lossy().to_lowercase();
                for prefix in READONLY_PREFIXES {
                    if seg_lower == *prefix {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 校验文件名合法性（跨平台）
    fn validate_filename(name: &str) -> AppResult<()> {
        if name.is_empty() {
            return Err("File name cannot be empty".into());
        }
        if name == "." || name == ".." {
            return Err("Invalid file name".into());
        }
        // Windows 禁止字符
        #[cfg(windows)]
        {
            let forbidden = ['<', '>', ':', '"', '/', '\\', '|', '?', '*'];
            for ch in forbidden {
                if name.contains(ch) {
                    return Err(format!("File name cannot contain '{}'", ch).into());
                }
            }
            // Windows 保留名
            let reserved = [
                "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
                "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8",
                "LPT9",
            ];
            let upper = name.to_uppercase();
            let stem = upper.split('.').next().unwrap_or("");
            if reserved.contains(&stem) {
                return Err(format!("'{}' is a reserved name on Windows", name).into());
            }
        }
        #[cfg(not(windows))]
        {
            if name.contains('/') || name.contains('\0') {
                return Err("File name contains invalid characters".into());
            }
        }
        Ok(())
    }

    /// 从 DirEntry 构建 FsEntry（高效路径，list_directory 专用）
    /// DirEntry::metadata()/file_type() 在 Windows 上使用目录遍历缓存，不产生额外系统调用
    fn entry_from_dir_entry(entry: &fs::DirEntry) -> AppResult<FsEntry> {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        let file_type = entry.file_type()?;
        let is_symlink = file_type.is_symlink();

        let (is_dir, is_file, size, modified, hidden) = if is_symlink {
            // symlink 需要一次 fs::metadata 解析目标类型
            match fs::metadata(&path) {
                Ok(target_meta) => {
                    let mod_time = target_meta.modified().ok().map(|t| {
                        let dt: chrono::DateTime<chrono::Utc> = t.into();
                        dt.to_rfc3339()
                    });
                    let h = Self::is_hidden_with_meta(&name, Some(&target_meta));
                    (
                        target_meta.is_dir(),
                        target_meta.is_file(),
                        target_meta.len(),
                        mod_time,
                        h,
                    )
                }
                Err(_) => (false, false, 0, None, name.starts_with('.')), // 悬空 symlink
            }
        } else {
            // 非 symlink：DirEntry::metadata() 无额外系统调用
            let meta = entry.metadata()?;
            let mod_time = meta.modified().ok().map(|t| {
                let dt: chrono::DateTime<chrono::Utc> = t.into();
                dt.to_rfc3339()
            });
            let h = Self::is_hidden_with_meta(&name, Some(&meta));
            (meta.is_dir(), meta.is_file(), meta.len(), mod_time, h)
        };

        let extension = path.extension().map(|e| e.to_string_lossy().to_string());

        Ok(FsEntry {
            name,
            path: path.to_string_lossy().to_string(),
            is_dir,
            is_file,
            is_symlink,
            size,
            modified,
            extension,
            hidden,
            permissions: None,
        })
    }

    /// 从路径构建 FsEntry（用于 get_entry_info 等按路径查询的场景）
    fn entry_from_path(path: &Path) -> AppResult<FsEntry> {
        let meta = fs::symlink_metadata(path)?;
        let is_symlink = meta.is_symlink();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let modified = meta.modified().ok().map(|t| {
            let dt: chrono::DateTime<chrono::Utc> = t.into();
            dt.to_rfc3339()
        });
        let extension = path.extension().map(|e| e.to_string_lossy().to_string());

        let (is_dir, is_file, size, hidden) = if is_symlink {
            match fs::metadata(path) {
                Ok(target_meta) => {
                    let h = Self::is_hidden_with_meta(&name, Some(&target_meta));
                    (
                        target_meta.is_dir(),
                        target_meta.is_file(),
                        target_meta.len(),
                        h,
                    )
                }
                Err(_) => (false, false, 0, name.starts_with('.')),
            }
        } else {
            let h = Self::is_hidden_with_meta(&name, Some(&meta));
            (meta.is_dir(), meta.is_file(), meta.len(), h)
        };

        Ok(FsEntry {
            name,
            path: path.to_string_lossy().to_string(),
            is_dir,
            is_file,
            is_symlink,
            size,
            modified,
            extension,
            hidden,
            permissions: None,
        })
    }

    /// 根据文件扩展名推断 Monaco 语言
    fn detect_language(ext: &str) -> Option<String> {
        let lang = match ext.to_lowercase().as_str() {
            "ts" | "mts" | "cts" => "typescript",
            "tsx" => "typescriptreact",
            "js" | "mjs" | "cjs" => "javascript",
            "jsx" => "javascriptreact",
            "rs" => "rust",
            "py" | "pyw" => "python",
            "json" | "jsonc" => "json",
            "toml" => "ini", // Monaco 无原生 toml 支持，用 ini 近似
            "yaml" | "yml" => "yaml",
            "md" | "markdown" => "markdown",
            "html" | "htm" => "html",
            "css" => "css",
            "scss" => "scss",
            "less" => "less",
            "xml" | "svg" => "xml",
            "sql" => "sql",
            "sh" | "bash" | "zsh" => "shell",
            "ps1" | "psm1" => "powershell",
            "bat" | "cmd" => "bat",
            "c" | "h" => "c",
            "cpp" | "cc" | "cxx" | "hpp" => "cpp",
            "go" => "go",
            "java" => "java",
            "kt" | "kts" => "kotlin",
            "swift" => "swift",
            "rb" => "ruby",
            "php" => "php",
            "lua" => "lua",
            "dart" => "dart",
            "r" => "r",
            "ini" | "cfg" | "conf" => "ini",
            "dockerfile" => "dockerfile",
            "graphql" | "gql" => "graphql",
            _ => return None,
        };
        Some(lang.to_string())
    }

    fn relative_search_path(root: &Path, path: &Path) -> Option<String> {
        path.strip_prefix(root)
            .ok()
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))
    }

    fn is_search_ignored(path: &str) -> bool {
        BUILTIN_IGNORE_PATTERNS
            .iter()
            .any(|pattern| Self::matches_ignore_pattern(path, pattern))
    }

    fn matches_ignore_pattern(path: &str, pattern: &str) -> bool {
        if let Some(prefix) = pattern.strip_suffix("/**") {
            if !prefix.contains('/') {
                return path.split('/').any(|component| component == prefix);
            }
            return path == prefix || path.starts_with(&format!("{prefix}/"));
        }
        if let Some(ext) = pattern.strip_prefix("*.") {
            return path.ends_with(&format!(".{ext}"));
        }
        if !pattern.contains('/') {
            return path.split('/').any(|component| component == pattern);
        }
        path == pattern || path.starts_with(&format!("{pattern}/"))
    }

    fn fuzzy_match_score(candidate: &str, query: &str) -> Option<(usize, usize)> {
        let candidate = candidate.to_lowercase();
        let query = query.to_lowercase();
        if let Some(position) = candidate.find(&query) {
            return Some((0, position));
        }

        let chars: Vec<char> = candidate.chars().collect();
        let mut cursor = 0;
        let mut gap_score = 0;
        let mut previous = None;
        for wanted in query.chars() {
            let relative = chars[cursor..].iter().position(|ch| *ch == wanted)?;
            let index = cursor + relative;
            if let Some(previous) = previous {
                gap_score += index - previous - 1;
            }
            previous = Some(index);
            cursor = index + 1;
        }
        Some((1, gap_score))
    }

    fn search_entries(root: &Path) -> Vec<PathBuf> {
        let mut directories = vec![root.to_path_buf()];
        let mut files = Vec::new();

        while let Some(directory) = directories.pop() {
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(relative) = Self::relative_search_path(root, &path) else {
                    continue;
                };
                if Self::is_search_ignored(&relative) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    directories.push(path);
                } else if file_type.is_file() {
                    files.push(path);
                }
            }
        }

        files
    }

    fn search_file_contents(
        path: &Path,
        relative: &str,
        query: &str,
        limits: ContentSearchLimits,
        started: Instant,
        matches: &mut Vec<ProjectContentMatch>,
    ) -> ContentFileSearchOutcome {
        let Ok(metadata) = fs::metadata(path) else {
            return ContentFileSearchOutcome::Continue;
        };
        if metadata.len() > limits.max_file_size {
            return ContentFileSearchOutcome::Continue;
        }
        let Ok(file) = fs::File::open(path) else {
            return ContentFileSearchOutcome::Continue;
        };
        let mut reader = BufReader::new(file);
        if reader
            .fill_buf()
            .map(|buffer| buffer.contains(&0))
            .unwrap_or(true)
        {
            return ContentFileSearchOutcome::Continue;
        }

        let mut line_bytes = Vec::new();
        let mut line_number = 0;
        loop {
            if started.elapsed() >= limits.timeout {
                return ContentFileSearchOutcome::TimedOut;
            }
            line_bytes.clear();
            let Ok(read) = reader.read_until(b'\n', &mut line_bytes) else {
                return ContentFileSearchOutcome::Continue;
            };
            if read == 0 {
                return ContentFileSearchOutcome::Continue;
            }
            line_number += 1;
            let line = String::from_utf8_lossy(&line_bytes);
            if !line.to_lowercase().contains(query) {
                continue;
            }
            if matches.len() >= limits.max_results.max(1) {
                return ContentFileSearchOutcome::LimitReached;
            }
            matches.push(ProjectContentMatch {
                path: relative.to_string(),
                line: line_number,
                preview: line.trim().chars().take(300).collect(),
            });
        }
    }

    // ===== 公开 API =====

    /// 列出一级目录内容
    pub fn list_directory(&self, path: &str, show_hidden: bool) -> AppResult<DirListing> {
        let dir_path = Self::validate_path(path)?;
        if !dir_path.is_dir() {
            return Err(format!("'{}' is not a directory", path).into());
        }

        let mut entries = Vec::new();
        let read_dir = fs::read_dir(&dir_path)?;

        for (count, entry_result) in read_dir.enumerate() {
            if count >= MAX_DIR_ENTRIES {
                break;
            }
            let dir_entry = match entry_result {
                Ok(e) => e,
                Err(_) => continue, // 跳过无权限的条目
            };
            // 快速隐藏检查：先查名字（零 I/O），再由 entry_from_dir_entry 查属性
            let name = dir_entry.file_name().to_string_lossy().to_string();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            match Self::entry_from_dir_entry(&dir_entry) {
                Ok(fs_entry) => {
                    if !show_hidden && fs_entry.hidden {
                        continue; // Windows 隐藏属性文件
                    }
                    entries.push(fs_entry);
                }
                Err(_) => continue, // 跳过无法读取的条目
            }
        }

        // 排序：目录在前，同类按字母排序（不区分大小写）
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

        Ok(DirListing {
            path: dir_path.to_string_lossy().to_string(),
            entries,
        })
    }

    /// 读取文件内容
    pub fn read_file(&self, path: &str) -> AppResult<FileContent> {
        let file_path = Self::validate_path(path)?;
        if !file_path.is_file() {
            return Err(format!("'{}' is not a file", path).into());
        }

        let meta = fs::metadata(&file_path)?;
        if meta.len() > MAX_READ_SIZE {
            return Err(format!(
                "File too large ({:.1}MB). Maximum is {}MB",
                meta.len() as f64 / 1024.0 / 1024.0,
                MAX_READ_SIZE / 1024 / 1024
            )
            .into());
        }

        let mut raw = Vec::new();
        fs::File::open(&file_path)?.read_to_end(&mut raw)?;

        // 检测是否为二进制文件
        let is_binary = raw.iter().take(8192).any(|&b| b == 0);
        if is_binary {
            return Ok(FileContent {
                path: file_path.to_string_lossy().to_string(),
                content: String::new(),
                encoding: "binary".to_string(),
                size: meta.len(),
                language: None,
            });
        }

        // 编码检测
        let (encoding_name, content) = if let Ok(s) = std::str::from_utf8(&raw) {
            ("utf-8".to_string(), s.to_string())
        } else {
            let (detected, _, _) = Encoding::for_bom(&raw)
                .map(|(enc, _)| (enc, &raw[..], false))
                .unwrap_or_else(|| {
                    let det = encoding_rs::WINDOWS_1252; // fallback
                    (det, &raw[..], false)
                });
            let (decoded, _, _) = detected.decode(&raw);
            (detected.name().to_string(), decoded.into_owned())
        };

        let language = file_path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(Self::detect_language);

        Ok(FileContent {
            path: file_path.to_string_lossy().to_string(),
            content,
            encoding: encoding_name,
            size: meta.len(),
            language,
        })
    }

    pub fn search_project_files(
        &self,
        root: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<ProjectFileSearchResult> {
        let root = Self::validate_path(root)?;
        if !root.is_dir() {
            return Err(format!("'{}' is not a directory", root.display()).into());
        }
        let query = query.trim();
        if query.is_empty() {
            return Ok(ProjectFileSearchResult {
                paths: Vec::new(),
                truncated: false,
            });
        }

        let mut matches = Self::search_entries(&root)
            .into_iter()
            .filter_map(|path| {
                let relative = Self::relative_search_path(&root, &path)?;
                let score = Self::fuzzy_match_score(&relative, query)?;
                Some((score, relative))
            })
            .collect::<Vec<_>>();
        matches.sort_by(|(left_score, left_path), (right_score, right_path)| {
            left_score
                .cmp(right_score)
                .then_with(|| left_path.to_lowercase().cmp(&right_path.to_lowercase()))
        });

        let limit = limit.max(1);
        let truncated = matches.len() > limit;
        matches.truncate(limit);
        Ok(ProjectFileSearchResult {
            paths: matches.into_iter().map(|(_, path)| path).collect(),
            truncated,
        })
    }

    pub fn search_project_contents(
        &self,
        root: &str,
        query: &str,
        limits: ContentSearchLimits,
    ) -> AppResult<ProjectContentSearchResult> {
        self.search_project_contents_skipping(root, query, limits, &|_| false)
    }

    /// 同 [`Self::search_project_contents`]，但 `skip(path)` 为真的文件不打开、不搜索
    /// （cc-panes-web 用它避开自己的 data.db：关掉本进程对 data.db 的 fd 会丢 SQLite 锁）。
    pub fn search_project_contents_skipping(
        &self,
        root: &str,
        query: &str,
        limits: ContentSearchLimits,
        skip: &dyn Fn(&Path) -> bool,
    ) -> AppResult<ProjectContentSearchResult> {
        let root = Self::validate_path(root)?;
        if !root.is_dir() {
            return Err(format!("'{}' is not a directory", root.display()).into());
        }
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Ok(ProjectContentSearchResult {
                matches: Vec::new(),
                truncated: false,
                timed_out: false,
            });
        }

        let started = Instant::now();
        let mut result = ProjectContentSearchResult {
            matches: Vec::new(),
            truncated: false,
            timed_out: false,
        };

        let mut directories = vec![root.clone()];
        'search: while let Some(directory) = directories.pop() {
            if started.elapsed() >= limits.timeout {
                result.truncated = true;
                result.timed_out = true;
                break;
            }
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.flatten() {
                if started.elapsed() >= limits.timeout {
                    result.truncated = true;
                    result.timed_out = true;
                    break 'search;
                }
                let path = entry.path();
                let Some(relative) = Self::relative_search_path(&root, &path) else {
                    continue;
                };
                if Self::is_search_ignored(&relative) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if file_type.is_symlink() {
                    continue;
                }
                if file_type.is_dir() {
                    directories.push(path);
                    continue;
                }
                if !file_type.is_file() || skip(&path) {
                    continue;
                }
                match Self::search_file_contents(
                    &path,
                    &relative,
                    &query,
                    limits,
                    started,
                    &mut result.matches,
                ) {
                    ContentFileSearchOutcome::Continue => {}
                    ContentFileSearchOutcome::LimitReached => {
                        result.truncated = true;
                        break 'search;
                    }
                    ContentFileSearchOutcome::TimedOut => {
                        result.truncated = true;
                        result.timed_out = true;
                        break 'search;
                    }
                }
            }
        }

        result
            .matches
            .sort_by(|left, right| left.path.cmp(&right.path).then(left.line.cmp(&right.line)));
        Ok(result)
    }

    /// 写入文件
    pub fn write_file(&self, path: &str, content: &str) -> AppResult<()> {
        debug!("svc::write_file");
        let file_path = Self::validate_path(path)?;
        if Self::is_readonly_path(&file_path) {
            return Err("Cannot write to read-only path".into());
        }
        if content.len() > MAX_WRITE_SIZE {
            return Err(format!(
                "Content too large ({:.1}MB). Maximum is {}MB",
                content.len() as f64 / 1024.0 / 1024.0,
                MAX_WRITE_SIZE / 1024 / 1024
            )
            .into());
        }
        fs::write(&file_path, content)?;
        Ok(())
    }

    /// 创建空文件
    pub fn create_file(&self, path: &str) -> AppResult<()> {
        debug!("svc::create_file");
        let file_path = PathBuf::from(path);
        if let Some(name) = file_path.file_name().and_then(|n| n.to_str()) {
            Self::validate_filename(name)?;
        }
        if Self::is_readonly_path(&file_path) {
            return Err("Cannot create file in read-only path".into());
        }
        if let Some(parent) = file_path.parent() {
            Self::validate_path(&parent.to_string_lossy())?;
        }
        // Atomic exclusive creation also rejects dangling symlinks. Checking
        // exists() before fs::write() can truncate a file created in between.
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file_path)
        {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(format!("'{}' already exists", path).into())
            }
            Err(error) => Err(error.into()),
        }
    }

    /// 创建目录
    pub fn create_directory(&self, path: &str) -> AppResult<()> {
        debug!("svc::create_directory");
        let dir_path = PathBuf::from(path);
        if let Some(name) = dir_path.file_name().and_then(|n| n.to_str()) {
            Self::validate_filename(name)?;
        }
        if Self::is_readonly_path(&dir_path) {
            return Err("Cannot create directory in read-only path".into());
        }
        if dir_path.exists() {
            return Err(format!("'{}' already exists", path).into());
        }
        if let Some(parent) = dir_path.parent() {
            Self::validate_path(&parent.to_string_lossy())?;
        }
        fs::create_dir_all(&dir_path)?;
        Ok(())
    }

    /// 删除文件/目录（默认移到回收站；`permanent` 为 true 时永久删除）
    ///
    /// 回收站删除失败（文件被占用 / 目标卷无回收站，如 WSL UNC）时返回
    /// `TRASH_FAILED` 结构化错误，前端据此提供"永久删除"兜底。
    pub fn delete_entry(&self, path: &str, permanent: bool) -> AppResult<()> {
        self.delete_entry_using(path, permanent, |path| {
            trash::delete(path).map_err(|e| e.to_string())
        })
    }

    fn delete_entry_using(
        &self,
        path: &str,
        permanent: bool,
        trash_entry: impl FnOnce(&Path) -> Result<(), String>,
    ) -> AppResult<()> {
        debug!("svc::delete_entry permanent={}", permanent);
        let entry_path = Self::validate_delete_path(path)?;
        if Self::is_readonly_path(&entry_path) {
            return Err("Cannot delete read-only path".into());
        }
        if permanent {
            let metadata = fs::symlink_metadata(&entry_path)?;
            if metadata.file_type().is_symlink() {
                // Windows 上目录符号链接/junction 需用 remove_dir 删链接本身。
                // 用元数据的 is_symlink_dir()（不跟随）判定，避免对悬空链接误判为文件。
                #[cfg(windows)]
                {
                    use std::os::windows::fs::FileTypeExt;
                    if metadata.file_type().is_symlink_dir() {
                        fs::remove_dir(&entry_path)?;
                        return Ok(());
                    }
                }
                fs::remove_file(&entry_path)?;
            } else if metadata.is_dir() {
                fs::remove_dir_all(&entry_path)?;
            } else {
                fs::remove_file(&entry_path)?;
            }
            return Ok(());
        }
        trash_entry(&entry_path).map_err(|e| {
            AppError::coded_with_params(
                "TRASH_FAILED",
                format!("Failed to move to trash: {}", e),
                std::collections::HashMap::from([
                    ("detail".to_string(), e.to_string()),
                    ("path".to_string(), path.to_string()),
                ]),
            )
        })?;
        Ok(())
    }

    /// 重命名文件/目录
    pub fn rename_entry(&self, old_path: &str, new_name: &str) -> AppResult<()> {
        debug!("svc::rename_entry");
        Self::validate_filename(new_name)?;
        let source = Self::validate_delete_path(old_path)?;
        if Self::is_readonly_path(&source) {
            return Err("Cannot rename read-only path".into());
        }
        let new_path = source
            .parent()
            .ok_or("Cannot determine parent directory")?
            .join(new_name);
        if fs::symlink_metadata(&new_path).is_ok() {
            return Err(format!("'{}' already exists", new_name).into());
        }
        fs::rename(&source, &new_path)?;
        Ok(())
    }

    /// 复制文件/目录
    pub fn copy_entry(&self, src: &str, dest_dir: &str) -> AppResult<()> {
        let source = Self::validate_path(src)?;
        let dest_parent = Self::validate_path(dest_dir)?;
        if !dest_parent.is_dir() {
            return Err(format!("Destination '{}' is not a directory", dest_dir).into());
        }
        // 防止复制目录到自身子目录（导致无限递归）
        if source.is_dir() && dest_parent.starts_with(&source) {
            return Err("Cannot copy a directory into itself".into());
        }
        let name = source.file_name().ok_or("Cannot determine source name")?;
        let dest = dest_parent.join(name);
        if dest.exists() {
            return Err(
                format!("'{}' already exists in destination", name.to_string_lossy()).into(),
            );
        }

        if source.is_dir() {
            Self::copy_dir_recursive(&source, &dest)?;
        } else {
            fs::copy(&source, &dest)?;
        }
        Ok(())
    }

    /// 移动文件/目录
    pub fn move_entry(&self, src: &str, dest_dir: &str) -> AppResult<()> {
        debug!("svc::move_entry");
        // 解析源时保留最后一级符号链接本身（同删除路径的防线）：否则 canonicalize 会
        // 落到链接目标，跨文件系统降级分支会对**目标**执行 remove_dir_all（数据丢失）。
        let source = Self::validate_delete_path(src)?;
        if Self::is_readonly_path(&source) {
            return Err("Cannot move read-only path".into());
        }
        let dest_parent = Self::validate_path(dest_dir)?;
        if !dest_parent.is_dir() {
            return Err(format!("Destination '{}' is not a directory", dest_dir).into());
        }
        let name = source.file_name().ok_or("Cannot determine source name")?;
        let dest = dest_parent.join(name);
        if dest.exists() {
            return Err(
                format!("'{}' already exists in destination", name.to_string_lossy()).into(),
            );
        }
        let source_meta = fs::symlink_metadata(&source)?;
        if source_meta.is_dir()
            && dest_parent
                .canonicalize()?
                .starts_with(source.canonicalize()?)
        {
            return Err("Cannot move a directory into itself".into());
        }
        // Only EXDEV permits copy/delete fallback. Permission/invalid-path errors
        // must never trigger a second, potentially recursive filesystem operation.
        if let Err(error) = fs::rename(&source, &dest) {
            if error.kind() != std::io::ErrorKind::CrossesDevices {
                return Err(error.into());
            }
            if source_meta.file_type().is_symlink() {
                // 符号链接跨文件系统移动：绝不 copy_dir_recursive + remove_dir_all（那会
                // 复制并删除目标）。这里直接报错，避免数据丢失（重建链接需特权，从简）。
                return Err("Cannot move a symbolic link across filesystems".into());
            } else if source_meta.is_dir() {
                fs::create_dir(&dest)?;
                if let Err(error) = Self::copy_dir_recursive(&source, &dest) {
                    if let Err(cleanup) = fs::remove_dir_all(&dest) {
                        tracing::warn!(%cleanup, "failed to remove incomplete move destination");
                    }
                    return Err(error);
                }
                fs::remove_dir_all(&source)?;
            } else {
                fs::copy(&source, &dest)?;
                fs::remove_file(&source)?;
            }
        }
        Ok(())
    }

    /// 获取单个条目信息
    pub fn get_entry_info(&self, path: &str) -> AppResult<FsEntry> {
        let entry_path = Self::validate_path(path)?;
        Self::entry_from_path(&entry_path)
    }

    // ===== 内部工具方法 =====

    fn copy_dir_recursive(src: &Path, dest: &Path) -> AppResult<()> {
        fs::create_dir_all(dest)?;
        for entry in fs::read_dir(src)? {
            let entry = entry?;
            let dest_child = dest.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                Self::copy_dir_recursive(&entry.path(), &dest_child)?;
            } else {
                fs::copy(entry.path(), &dest_child)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn svc() -> FileSystemService {
        FileSystemService::new()
    }

    fn path_str(p: &Path) -> String {
        p.to_string_lossy().to_string()
    }

    // ===== validate_path =====

    #[test]
    fn validate_path_rejects_empty() {
        let err = svc().get_entry_info("").unwrap_err();
        assert!(err.message().contains("empty"));
    }

    #[test]
    fn validate_path_rejects_parent_dir_component() {
        let err = svc().get_entry_info("foo/../bar").unwrap_err();
        assert!(err.message().contains(".."));
    }

    #[test]
    fn validate_path_rejects_nonexistent() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("no-such-file.txt");
        let err = svc().get_entry_info(&path_str(&missing)).unwrap_err();
        assert!(err.message().contains("Invalid path"));
    }

    /// `validate_path` 必须剥掉 Windows verbatim 前缀，否则文件树的 path 会带
    /// `\\?\`，被当作 PTY cwd 时复现 docs/35 的崩法。非 Windows 上恒成立（no-op）。
    #[test]
    fn validate_path_output_has_no_verbatim_prefix() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("sub")).unwrap();

        let listing = svc().list_directory(&path_str(tmp.path()), false).unwrap();
        assert!(
            !listing.path.starts_with(r"\\?\"),
            "listing.path leaked a verbatim prefix: {}",
            listing.path
        );
        for entry in &listing.entries {
            assert!(
                !entry.path.starts_with(r"\\?\"),
                "entry.path leaked a verbatim prefix: {}",
                entry.path
            );
        }

        let info = svc().get_entry_info(&path_str(tmp.path())).unwrap();
        assert!(!info.path.starts_with(r"\\?\"), "{}", info.path);
    }

    /// 剥前缀发生在校验之后，因此边界校验行为完全不变。
    #[test]
    fn validate_path_boundary_checks_unchanged_after_simplify() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("sub")).unwrap();

        // `..` 语法逃逸仍被拒
        let escape = format!("{}/sub/../sub", path_str(tmp.path()));
        assert!(svc()
            .get_entry_info(&escape)
            .unwrap_err()
            .message()
            .contains(".."));

        // 合法路径仍解析到同一目标（剥前缀不改变指向）
        let sub = tmp.path().join("sub");
        let info = svc().get_entry_info(&path_str(&sub)).unwrap();
        assert_eq!(
            fs::canonicalize(&info.path).unwrap(),
            fs::canonicalize(&sub).unwrap()
        );
        assert!(info.is_dir);
    }

    // ===== list_directory =====

    #[test]
    fn list_directory_sorts_dirs_first_then_case_insensitive() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("zeta")).unwrap();
        fs::create_dir(tmp.path().join("Alpha")).unwrap();
        fs::write(tmp.path().join("b.txt"), "b").unwrap();
        fs::write(tmp.path().join("A.txt"), "a").unwrap();

        let listing = svc().list_directory(&path_str(tmp.path()), false).unwrap();
        let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "zeta", "A.txt", "b.txt"]);
        assert!(listing.entries[0].is_dir);
        assert!(listing.entries[2].is_file);
    }

    #[test]
    fn list_directory_filters_dotfiles_unless_show_hidden() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join(".hidden"), "h").unwrap();
        fs::write(tmp.path().join("visible.txt"), "v").unwrap();

        let dir = path_str(tmp.path());
        let without = svc().list_directory(&dir, false).unwrap();
        assert_eq!(without.entries.len(), 1);
        assert_eq!(without.entries[0].name, "visible.txt");

        let with = svc().list_directory(&dir, true).unwrap();
        let names: Vec<&str> = with.entries.iter().map(|e| e.name.as_str()).collect();
        assert!(names.contains(&".hidden"));
        assert!(names.contains(&"visible.txt"));
    }

    #[test]
    fn list_directory_rejects_file_path() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("f.txt");
        fs::write(&file, "x").unwrap();
        let err = svc().list_directory(&path_str(&file), false).unwrap_err();
        assert!(err.message().contains("not a directory"));
    }

    // ===== read_file =====

    #[test]
    fn read_file_returns_utf8_content_and_language() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("main.rs");
        fs::write(&file, "fn main() {}").unwrap();

        let content = svc().read_file(&path_str(&file)).unwrap();
        assert_eq!(content.content, "fn main() {}");
        assert_eq!(content.encoding, "utf-8");
        assert_eq!(content.language.as_deref(), Some("rust"));
        assert_eq!(content.size, 12);
    }

    #[test]
    fn read_file_detects_language_by_extension() {
        let tmp = TempDir::new().unwrap();
        let cases = [
            ("a.py", Some("python")),
            ("a.tsx", Some("typescriptreact")),
            ("a.toml", Some("ini")),
            ("a.unknownext", None),
        ];
        for (name, expected) in cases {
            let file = tmp.path().join(name);
            fs::write(&file, "x").unwrap();
            let content = svc().read_file(&path_str(&file)).unwrap();
            assert_eq!(content.language.as_deref(), expected, "case: {}", name);
        }
    }

    #[test]
    fn read_file_marks_binary_and_omits_content() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("bin.dat");
        fs::write(&file, [0x41u8, 0x00, 0x42]).unwrap();

        let content = svc().read_file(&path_str(&file)).unwrap();
        assert_eq!(content.encoding, "binary");
        assert!(content.content.is_empty());
        assert_eq!(content.size, 3);
    }

    #[test]
    fn read_file_decodes_non_utf8_with_fallback() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("latin.txt");
        // 0xE9 = 'é' in windows-1252，不是合法 UTF-8
        fs::write(&file, [0x63u8, 0x61, 0x66, 0xE9]).unwrap();

        let content = svc().read_file(&path_str(&file)).unwrap();
        assert_eq!(content.encoding, "windows-1252");
        assert_eq!(content.content, "café");
    }

    #[test]
    fn read_file_rejects_directory() {
        let tmp = TempDir::new().unwrap();
        let err = svc().read_file(&path_str(tmp.path())).unwrap_err();
        assert!(err.message().contains("not a file"));
    }

    // ===== project search =====

    #[test]
    fn search_project_files_matches_subsequence_and_prunes_builtin_ignores() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("src")).unwrap();
        fs::create_dir_all(tmp.path().join("node_modules/pkg")).unwrap();
        fs::create_dir_all(tmp.path().join("target/debug")).unwrap();
        fs::write(tmp.path().join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(tmp.path().join("node_modules/pkg/main.rs"), "ignored").unwrap();
        fs::write(tmp.path().join("target/debug/main.rs"), "ignored").unwrap();

        let result = svc()
            .search_project_files(&path_str(tmp.path()), "mnrs", 200)
            .unwrap();

        assert_eq!(result.paths, vec!["src/main.rs"]);
        assert!(!result.truncated);
    }

    #[test]
    fn search_project_files_marks_limit_truncation() {
        let tmp = TempDir::new().unwrap();
        for name in ["match-a.txt", "match-b.txt", "match-c.txt"] {
            fs::write(tmp.path().join(name), "x").unwrap();
        }

        let result = svc()
            .search_project_files(&path_str(tmp.path()), "match", 2)
            .unwrap();

        assert_eq!(result.paths.len(), 2);
        assert!(result.truncated);
    }

    #[test]
    fn search_project_contents_returns_lines_and_prunes_builtin_ignores() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("src")).unwrap();
        fs::create_dir_all(tmp.path().join("node_modules/pkg")).unwrap();
        fs::write(
            tmp.path().join("src/app.ts"),
            "const first = 1;\nconst needle = first;\n",
        )
        .unwrap();
        fs::write(tmp.path().join("node_modules/pkg/app.ts"), "needle").unwrap();

        let result = svc()
            .search_project_contents(
                &path_str(tmp.path()),
                "needle",
                ContentSearchLimits::default(),
            )
            .unwrap();

        assert_eq!(result.matches.len(), 1);
        assert_eq!(result.matches[0].path, "src/app.ts");
        assert_eq!(result.matches[0].line, 2);
        assert_eq!(result.matches[0].preview, "const needle = first;");
        assert!(!result.truncated);
        assert!(!result.timed_out);
    }

    #[test]
    fn search_project_contents_skipping_never_opens_skipped_files() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir_all(tmp.path().join("data")).unwrap();
        fs::write(tmp.path().join("data/data.db-wal"), "needle").unwrap();
        fs::write(tmp.path().join("data/notes.txt"), "needle").unwrap();

        let skipped = std::sync::Mutex::new(Vec::new());
        let result = svc()
            .search_project_contents_skipping(
                &path_str(tmp.path()),
                "needle",
                ContentSearchLimits::default(),
                &|path| {
                    let hit = path.file_name().is_some_and(|n| n == "data.db-wal");
                    if hit {
                        skipped.lock().unwrap().push(path.to_path_buf());
                    }
                    hit
                },
            )
            .unwrap();

        let paths: Vec<_> = result.matches.iter().map(|m| m.path.as_str()).collect();
        assert_eq!(paths, vec!["data/notes.txt"]);
        assert_eq!(skipped.lock().unwrap().len(), 1);
    }

    #[test]
    fn search_project_contents_skips_binary_and_oversized_files() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("binary.dat"), b"needle\0binary").unwrap();
        fs::write(tmp.path().join("large.txt"), b"needle-too-large").unwrap();
        fs::write(tmp.path().join("small.txt"), b"needle").unwrap();

        let result = svc()
            .search_project_contents(
                &path_str(tmp.path()),
                "needle",
                ContentSearchLimits {
                    max_results: 300,
                    max_file_size: 8,
                    timeout: std::time::Duration::from_secs(5),
                },
            )
            .unwrap();

        assert_eq!(result.matches.len(), 1);
        assert_eq!(result.matches[0].path, "small.txt");
    }

    #[test]
    fn search_project_contents_marks_result_limit_and_timeout_truncation() {
        let tmp = TempDir::new().unwrap();
        fs::write(tmp.path().join("matches.txt"), "needle one\nneedle two\n").unwrap();

        let limited = svc()
            .search_project_contents(
                &path_str(tmp.path()),
                "needle",
                ContentSearchLimits {
                    max_results: 1,
                    ..ContentSearchLimits::default()
                },
            )
            .unwrap();
        assert_eq!(limited.matches.len(), 1);
        assert!(limited.truncated);
        assert!(!limited.timed_out);

        let timed_out = svc()
            .search_project_contents(
                &path_str(tmp.path()),
                "needle",
                ContentSearchLimits {
                    timeout: std::time::Duration::ZERO,
                    ..ContentSearchLimits::default()
                },
            )
            .unwrap();
        assert!(timed_out.truncated);
        assert!(timed_out.timed_out);
    }

    // ===== write_file =====

    #[test]
    fn write_file_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("out.txt");
        fs::write(&file, "").unwrap();

        svc().write_file(&path_str(&file), "hello").unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
    }

    #[test]
    fn write_file_rejects_readonly_prefix() {
        let tmp = TempDir::new().unwrap();
        let nm = tmp.path().join("node_modules");
        fs::create_dir(&nm).unwrap();
        let file = nm.join("pkg.js");
        fs::write(&file, "x").unwrap();

        let err = svc().write_file(&path_str(&file), "y").unwrap_err();
        assert!(err.message().contains("read-only"));
    }

    // ===== create_file / create_directory =====

    #[test]
    fn create_file_creates_empty_file() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("new.txt");
        svc().create_file(&path_str(&file)).unwrap();
        assert!(file.is_file());
        assert_eq!(fs::read_to_string(&file).unwrap(), "");
    }

    #[test]
    fn create_file_rejects_existing() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("dup.txt");
        fs::write(&file, "x").unwrap();
        let err = svc().create_file(&path_str(&file)).unwrap_err();
        assert!(err.message().contains("already exists"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "x");
    }

    #[test]
    fn create_file_only_one_concurrent_creator_succeeds() {
        let tmp = TempDir::new().unwrap();
        let file = path_str(&tmp.path().join("concurrent.md"));
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let attempts: Vec<_> = (0..2)
            .map(|_| {
                let file = file.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    svc().create_file(&file).is_ok()
                })
            })
            .collect();
        let successes = attempts
            .into_iter()
            .map(|attempt| usize::from(attempt.join().unwrap()))
            .sum::<usize>();
        assert_eq!(successes, 1);
        assert_eq!(fs::read_to_string(file).unwrap(), "");
    }

    #[cfg(unix)]
    #[test]
    fn create_file_rejects_dangling_symlink_without_creating_target() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("missing.md");
        let link = tmp.path().join("link.md");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = svc().create_file(&path_str(&link)).unwrap_err();
        assert!(err.message().contains("already exists"));
        assert!(!target.exists());
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
    }

    #[cfg(windows)]
    #[test]
    fn create_file_rejects_windows_reserved_name() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("CON.txt");
        let err = svc().create_file(&path_str(&file)).unwrap_err();
        assert!(err.message().contains("reserved"));
    }

    #[test]
    fn create_directory_creates_and_rejects_existing() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("sub");
        svc().create_directory(&path_str(&dir)).unwrap();
        assert!(dir.is_dir());
        let err = svc().create_directory(&path_str(&dir)).unwrap_err();
        assert!(err.message().contains("already exists"));
    }

    // ===== rename_entry =====

    #[test]
    fn rename_entry_renames_file() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("old.txt");
        fs::write(&file, "data").unwrap();

        svc().rename_entry(&path_str(&file), "new.txt").unwrap();
        assert!(!file.exists());
        assert_eq!(
            fs::read_to_string(tmp.path().join("new.txt")).unwrap(),
            "data"
        );
    }

    #[test]
    fn rename_entry_rejects_existing_target() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        fs::write(&a, "a").unwrap();
        fs::write(tmp.path().join("b.txt"), "b").unwrap();

        let err = svc().rename_entry(&path_str(&a), "b.txt").unwrap_err();
        assert!(err.message().contains("already exists"));
    }

    #[test]
    fn rename_entry_rejects_invalid_name() {
        let tmp = TempDir::new().unwrap();
        let a = tmp.path().join("a.txt");
        fs::write(&a, "a").unwrap();

        assert!(svc().rename_entry(&path_str(&a), "..").is_err());
        assert!(svc().rename_entry(&path_str(&a), "").is_err());
    }

    // ===== copy_entry / move_entry =====

    #[test]
    fn copy_entry_copies_file() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("src.txt");
        fs::write(&src, "content").unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir(&dest_dir).unwrap();

        svc()
            .copy_entry(&path_str(&src), &path_str(&dest_dir))
            .unwrap();
        assert!(src.exists());
        assert_eq!(
            fs::read_to_string(dest_dir.join("src.txt")).unwrap(),
            "content"
        );
    }

    #[test]
    fn copy_entry_copies_directory_recursively() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("srcdir");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("nested").join("deep.txt"), "deep").unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir(&dest_dir).unwrap();

        svc()
            .copy_entry(&path_str(&src), &path_str(&dest_dir))
            .unwrap();
        assert_eq!(
            fs::read_to_string(dest_dir.join("srcdir").join("nested").join("deep.txt")).unwrap(),
            "deep"
        );
    }

    #[test]
    fn copy_entry_rejects_copy_into_itself() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("srcdir");
        let inner = src.join("inner");
        fs::create_dir_all(&inner).unwrap();

        let err = svc()
            .copy_entry(&path_str(&src), &path_str(&inner))
            .unwrap_err();
        assert!(err.message().contains("into itself"));
    }

    #[test]
    fn copy_entry_rejects_existing_destination() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("f.txt");
        fs::write(&src, "x").unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir(&dest_dir).unwrap();
        fs::write(dest_dir.join("f.txt"), "old").unwrap();

        let err = svc()
            .copy_entry(&path_str(&src), &path_str(&dest_dir))
            .unwrap_err();
        assert!(err.message().contains("already exists"));
    }

    #[test]
    fn move_entry_moves_file() {
        let tmp = TempDir::new().unwrap();
        let src = tmp.path().join("mv.txt");
        fs::write(&src, "moved").unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir(&dest_dir).unwrap();

        svc()
            .move_entry(&path_str(&src), &path_str(&dest_dir))
            .unwrap();
        assert!(!src.exists());
        assert_eq!(
            fs::read_to_string(dest_dir.join("mv.txt")).unwrap(),
            "moved"
        );
    }

    #[test]
    fn move_entry_rejects_readonly_source() {
        let tmp = TempDir::new().unwrap();
        let nm = tmp.path().join("node_modules");
        fs::create_dir(&nm).unwrap();
        let src = nm.join("pkg.js");
        fs::write(&src, "x").unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir(&dest_dir).unwrap();

        let err = svc()
            .move_entry(&path_str(&src), &path_str(&dest_dir))
            .unwrap_err();
        assert!(err.message().contains("read-only"));
    }

    // ===== delete_entry（回收站分支只测只读拒绝，避免真实回收站副作用）=====

    #[test]
    fn delete_entry_rejects_readonly_path() {
        let tmp = TempDir::new().unwrap();
        let git = tmp.path().join(".git");
        fs::create_dir(&git).unwrap();
        let file = git.join("HEAD");
        fs::write(&file, "ref").unwrap();

        let err = svc().delete_entry(&path_str(&file), false).unwrap_err();
        assert!(err.message().contains("read-only"));
    }

    #[test]
    fn delete_entry_permanent_removes_file() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("gone.txt");
        fs::write(&file, "bye").unwrap();

        svc().delete_entry(&path_str(&file), true).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn delete_entry_permanent_removes_dir_recursively() {
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("nested");
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("a/b/deep.txt"), "x").unwrap();

        svc().delete_entry(&path_str(&dir), true).unwrap();
        assert!(!dir.exists());
    }

    #[cfg(unix)]
    #[test]
    fn delete_entry_permanent_removes_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        let target_file = target.join("keep.txt");
        fs::write(&target_file, "keep").unwrap();
        let link = tmp.path().join("target-link");
        symlink(&target, &link).unwrap();

        svc().delete_entry(&path_str(&link), true).unwrap();

        assert!(fs::symlink_metadata(&link).is_err());
        assert_eq!(fs::read_to_string(target_file).unwrap(), "keep");
    }

    // 回归：目录符号链接带尾部 '/' 时，绝不能跟随链接删除到目标目录（数据丢失）。
    #[cfg(unix)]
    #[test]
    fn delete_entry_permanent_dir_symlink_trailing_slash_keeps_target() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        let target_file = target.join("keep.txt");
        fs::write(&target_file, "keep").unwrap();
        let link = tmp.path().join("target-link");
        symlink(&target, &link).unwrap();

        // 关键：路径带尾部斜杠
        let link_with_slash = format!("{}/", path_str(&link));
        svc().delete_entry(&link_with_slash, true).unwrap();

        // 链接被删、目标目录与内容原封不动
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.is_dir());
        assert_eq!(fs::read_to_string(&target_file).unwrap(), "keep");
    }

    // 回归：回收站删除（permanent=false）同样不得跟随尾斜杠删到目标。
    #[cfg(unix)]
    #[test]
    fn delete_entry_trash_dir_symlink_trailing_slash_keeps_target() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), "keep").unwrap();
        let link = tmp.path().join("target-link");
        symlink(&target, &link).unwrap();

        // Verify the exact leaf passed to the OS trash adapter without invoking
        // Finder/desktop integration (which may require interactive permission).
        svc()
            .delete_entry_using(&format!("{}/", path_str(&link)), false, |path| {
                assert!(fs::symlink_metadata(path).unwrap().file_type().is_symlink());
                fs::remove_file(path).map_err(|e| e.to_string())
            })
            .unwrap();
        assert!(target.is_dir());
        assert_eq!(fs::read_to_string(target.join("keep.txt")).unwrap(), "keep");
    }

    // 回归：跨文件系统移动一个目录符号链接不得删除目标（这里模拟为报错而非静默删目标）。
    #[cfg(unix)]
    #[test]
    fn move_entry_symlink_source_never_deletes_target() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), "keep").unwrap();
        let link = tmp.path().join("link");
        symlink(&target, &link).unwrap();
        let dest_dir = tmp.path().join("dest");
        fs::create_dir(&dest_dir).unwrap();

        // 同卷 rename 会成功并搬动链接本身；无论成败，目标目录都不能被删。
        let _ = svc().move_entry(&path_str(&link), &path_str(&dest_dir));
        assert!(target.is_dir());
        assert_eq!(fs::read_to_string(target.join("keep.txt")).unwrap(), "keep");
    }

    #[test]
    fn delete_entry_permanent_rejects_readonly_path() {
        let tmp = TempDir::new().unwrap();
        let nm = tmp.path().join("node_modules");
        fs::create_dir(&nm).unwrap();
        let file = nm.join("pkg.json");
        fs::write(&file, "{}").unwrap();

        let err = svc().delete_entry(&path_str(&file), true).unwrap_err();
        assert!(err.message().contains("read-only"));
        assert!(file.exists());
    }

    // ===== get_entry_info =====

    #[test]
    fn get_entry_info_returns_file_metadata() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join("info.md");
        fs::write(&file, "hello").unwrap();

        let entry = svc().get_entry_info(&path_str(&file)).unwrap();
        assert_eq!(entry.name, "info.md");
        assert!(entry.is_file);
        assert!(!entry.is_dir);
        assert!(!entry.is_symlink);
        assert_eq!(entry.size, 5);
        assert_eq!(entry.extension.as_deref(), Some("md"));
        assert!(entry.modified.is_some());
        assert!(!entry.hidden);
    }

    #[test]
    fn get_entry_info_marks_dotfile_hidden() {
        let tmp = TempDir::new().unwrap();
        let file = tmp.path().join(".env");
        fs::write(&file, "K=V").unwrap();

        let entry = svc().get_entry_info(&path_str(&file)).unwrap();
        assert!(entry.hidden);
    }

    // ===== is_readonly_path 单元行为 =====

    #[test]
    fn is_readonly_path_matches_component_case_insensitively() {
        assert!(FileSystemService::is_readonly_path(Path::new(
            "proj/NODE_MODULES/pkg/index.js"
        )));
        assert!(FileSystemService::is_readonly_path(Path::new(
            "repo/.git/config"
        )));
        // 仅前缀相似不算命中
        assert!(!FileSystemService::is_readonly_path(Path::new(
            "proj/node_modules_backup/x"
        )));
    }
    #[cfg(unix)]
    #[test]
    fn rename_preserves_symlink_targets_including_dangling_links() {
        let root = TempDir::new().unwrap();
        for directory in [false, true] {
            let target = root.path().join(if directory {
                "target-dir"
            } else {
                "target-file"
            });
            if directory {
                fs::create_dir(&target).unwrap();
            } else {
                fs::write(&target, "keep").unwrap();
            }
            let link = root.path().join("link");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            svc()
                .rename_entry(link.to_str().unwrap(), "renamed")
                .unwrap();
            assert!(target.exists());
            assert_eq!(fs::read_link(root.path().join("renamed")).unwrap(), target);
            fs::remove_file(root.path().join("renamed")).unwrap();
        }
        let link = root.path().join("dangling");
        std::os::unix::fs::symlink(root.path().join("missing"), &link).unwrap();
        svc()
            .rename_entry(link.to_str().unwrap(), "renamed")
            .unwrap();
        assert!(fs::symlink_metadata(root.path().join("renamed"))
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[test]
    fn move_into_own_descendant_rejects_before_creating_any_destination() {
        let root = TempDir::new().unwrap();
        let source = root.path().join("source");
        let child = source.join("child");
        fs::create_dir_all(&child).unwrap();
        fs::write(source.join("keep.txt"), "keep").unwrap();
        let error = svc()
            .move_entry(source.to_str().unwrap(), child.to_str().unwrap())
            .unwrap_err();
        assert!(error.to_string().contains("itself"));
        assert!(!child.join("source").exists());
        assert_eq!(fs::read_to_string(source.join("keep.txt")).unwrap(), "keep");
    }
}
