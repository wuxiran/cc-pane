//! `DataDbGuard`：认出数据目录下 data.db 系列文件的各种写法，且 Unix 上不打开它们。

use super::*;

struct Dirs {
    data: PathBuf,
    other: PathBuf,
    root: PathBuf,
}

impl Drop for Dirs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn dirs() -> Dirs {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "cc-panes-web-data-db-guard-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&root);
    let data = root.join("data");
    let other = root.join("other");
    std::fs::create_dir_all(&data).expect("data dir");
    std::fs::create_dir_all(&other).expect("other dir");
    for name in ["data.db", "data.db-wal", "data.db-shm"] {
        std::fs::write(data.join(name), b"sqlite").expect("db file");
    }
    // -journal 平时不存在（WAL 模式），也要拦。
    Dirs { data, other, root }
}

#[test]
fn recognises_every_data_db_file_directly() {
    let d = dirs();
    let guard = DataDbGuard::new(&d.data);
    for name in DATA_DB_FILE_NAMES {
        assert!(guard.is_data_db_file(&d.data.join(name)), "{name}");
    }
    assert!(!guard.is_data_db_file(&d.data.join("data.db.bak")));
    assert!(!guard.is_data_db_file(&d.data.join("config.toml")));
    assert!(
        !guard.is_data_db_file(&d.other.join("data.db")),
        "same name elsewhere is fine"
    );
    assert!(!guard.is_data_db_file(&d.data));
}

#[test]
fn recognises_dot_dot_and_case_variants() {
    let d = dirs();
    let guard = DataDbGuard::new(&d.data);
    assert!(guard.is_data_db_file(&d.other.join("..").join("data").join("data.db")));
    assert!(guard.is_data_db_file(&d.data.join("DATA.DB-WAL")));
    assert!(guard.is_data_db_file(&d.data.join("Data.Db-Journal")));
}

#[cfg(unix)]
#[test]
fn recognises_symlinks_including_dangling_ones_and_symlinked_directories() {
    use std::os::unix::fs::symlink;
    let d = dirs();
    let guard = DataDbGuard::new(&d.data);

    let link = d.other.join("innocent.txt");
    symlink(d.data.join("data.db"), &link).expect("symlink");
    assert!(guard.is_data_db_file(&link));

    // 悬空链接：经它写入会新建 data.db-journal。
    let dangling = d.other.join("dangling");
    symlink("../data/data.db-journal", &dangling).expect("dangling symlink");
    assert!(guard.is_data_db_file(&dangling));

    // 链接的链接。
    let chained = d.other.join("chained");
    symlink(&link, &chained).expect("chained symlink");
    assert!(guard.is_data_db_file(&chained));

    // 目录级符号链接。
    let dir_link = d.other.join("data-alias");
    symlink(&d.data, &dir_link).expect("dir symlink");
    assert!(guard.is_data_db_file(&dir_link.join("data.db-shm")));

    // 链接环：宁可拒绝。
    let a = d.other.join("loop-a");
    let b = d.other.join("loop-b");
    symlink(&b, &a).expect("loop a");
    symlink(&a, &b).expect("loop b");
    assert!(guard.is_data_db_file(&a));
}

#[cfg(unix)]
fn running_as_root() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).trim() == "0")
        .unwrap_or(false)
}

/// 硬链接只能靠 (dev, inode) 认出；Unix 上判定必须不打开文件（打开再关闭会丢 SQLite 锁）。
/// data.db 权限改成 000：只 `stat` 的实现照样认出，要 `open` 的实现会失败。
#[cfg(unix)]
#[test]
fn recognises_hard_links_without_opening_the_database() {
    use std::os::unix::fs::PermissionsExt;
    if running_as_root() {
        return; // root 无视权限，探针无效
    }
    let d = dirs();
    let guard = DataDbGuard::new(&d.data);
    let alias = d.other.join("copy-of-notes.txt");
    std::fs::hard_link(d.data.join("data.db"), &alias).expect("hard link");
    let db = d.data.join("data.db");
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    let recognised = guard.is_data_db_file(&alias);
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644)).expect("chmod back");
    assert!(recognised);
}

#[test]
fn tree_check_covers_directories_that_contain_the_data_dir() {
    let d = dirs();
    let guard = DataDbGuard::new(&d.data);
    let parent = d.data.parent().expect("parent").to_path_buf();
    assert!(guard.touches_data_db(&d.data));
    assert!(guard.touches_data_db(&parent));
    assert!(guard.touches_data_db(&d.data.join("data.db")));
    assert!(!guard.touches_data_db(&d.other));
    let sub = d.data.join("screenshots");
    std::fs::create_dir_all(&sub).expect("sub");
    assert!(
        !guard.touches_data_db(&sub),
        "other things in the data dir stay usable"
    );
}

#[test]
fn default_guard_protects_nothing_and_refusal_is_403() {
    let d = dirs();
    assert!(!DataDbGuard::default().is_data_db_file(&d.data.join("data.db")));
    let (status, message) = DataDbGuard::new(&d.data)
        .check_file(&d.data.join("data.db"))
        .expect_err("refused");
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(message.starts_with(PROTECTED_DATA_DB_CODE), "{message}");
    assert!(DataDbGuard::new(&d.data)
        .check_file(&d.other.join("data.db"))
        .is_ok());
}

/// Codex R2 HIGH：身份判定不能被会变的元数据挡掉。硬链接在 data.db 被追加之后
/// （大小、修改时间都变了）照样认出；同大小但不是链接的文件不认。
#[test]
fn hard_link_is_recognised_whatever_the_size_or_mtime() {
    let d = dirs();
    let guard = DataDbGuard::new(&d.data);
    let alias = d.other.join("alias.bin");
    std::fs::hard_link(d.data.join("data.db-wal"), &alias).expect("hard link");
    assert!(guard.is_data_db_file(&alias));
    {
        use std::io::Write;
        let mut wal = std::fs::OpenOptions::new()
            .append(true)
            .open(d.data.join("data.db-wal"))
            .expect("wal");
        wal.write_all(b"appended frame").expect("append");
    }
    assert!(
        guard.is_data_db_file(&alias),
        "still the same file after a WAL append"
    );

    let lookalike = d.other.join("same-size.bin");
    std::fs::write(&lookalike, b"sqlite").expect("same size as data.db");
    assert!(!guard.is_data_db_file(&lookalike));
}

/// 上面那个测试抓不到「用大小 / 修改时间筛」：硬链接共用一个 inode，同一时刻两个名字的元数据
/// 总是相同，竞态只发生在两次分开的 `stat` 之间，顺序测试构造不出来。所以在源码层面锁住规则：
/// 硬链接判定里不出现会变的元数据。
#[test]
fn identity_decision_never_consults_mutable_metadata() {
    let source = include_str!("data_db_guard.rs");
    let start = source
        .find("fn names_a_data_db_file(")
        .expect("names_a_data_db_file");
    let body = &source[start..];
    let body = &body[..body.find("\n}\n").expect("fn end")];
    for forbidden in [
        ".len()",
        ".modified()",
        ".accessed()",
        ".created()",
        "nlink",
    ] {
        assert!(!body.contains(forbidden), "{forbidden} in:\n{body}");
    }
    assert!(
        body.contains("same_identity(path, &data_dir.join(name))"),
        "{body}"
    );
}
