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
