use super::*;

#[test]
fn write_atomic_creates_new_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");

    write_atomic(&path, "a = 1\n").unwrap();

    assert_eq!(fs::read_to_string(path).unwrap(), "a = 1\n");
}

#[test]
fn write_atomic_replaces_existing_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "old\n").unwrap();

    write_atomic(&path, "new\n").unwrap();

    assert_eq!(fs::read_to_string(path).unwrap(), "new\n");
}

#[test]
fn failed_rename_never_deletes_the_previous_file() {
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("config.json");
    fs::write(&destination, "last good configuration").unwrap();

    // A source can disappear or become inaccessible after staging. The old
    // Windows delete-then-retry path destroyed the destination on this error.
    assert!(replace_file(&dir.path().join("missing.tmp"), &destination).is_err());
    assert_eq!(
        fs::read_to_string(&destination).unwrap(),
        "last good configuration"
    );
}

#[test]
fn failed_atomic_replace_preserves_the_destination_and_cleans_staging() {
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("config");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("keep"), "unchanged").unwrap();

    assert!(write_atomic(&destination, "replacement").is_err());
    assert_eq!(
        fs::read_to_string(destination.join("keep")).unwrap(),
        "unchanged"
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn locked_staging_file_does_not_remove_the_previous_configuration() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("config.json");
    let staging = dir.path().join("staging.tmp");
    fs::write(&destination, "last good configuration").unwrap();
    fs::write(&staging, "replacement").unwrap();
    // Permit reads/writes but not deletion/rename of the source. The target
    // remains removable, exercising the old fallback's data-loss sequence.
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0x00000001 | 0x00000002)
        .open(&staging)
        .unwrap();
    let replaced = replace_file(&staging, &destination);
    drop(locked);
    assert!(replaced.is_err());
    assert_eq!(
        fs::read_to_string(destination).unwrap(),
        "last good configuration"
    );
    assert_eq!(fs::read_to_string(staging).unwrap(), "replacement");
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn private_write_keeps_0600_and_never_loosens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared-mcp.json");

    write_atomic(&path, "{}").unwrap();
    assert_eq!(mode_of(&path), 0o600, "new files are private");

    write_atomic(&path, "{\"a\":1}").unwrap();
    assert_eq!(mode_of(&path), 0o600, "a 0600 file stays 0600");

    set_mode(&path, 0o644);
    write_atomic(&path, "{}").unwrap();
    assert_eq!(mode_of(&path), 0o600, "wider modes are tightened to 0600");

    set_mode(&path, 0o400);
    write_atomic(&path, "{}").unwrap();
    assert_eq!(mode_of(&path), 0o400, "stricter modes are kept");
}

#[cfg(unix)]
#[test]
fn staging_file_is_never_group_or_world_readable() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("config.json");
    fs::write(&target, "old").unwrap();
    set_mode(&target, 0o644);
    for policy in [ModePolicy::Private, ModePolicy::PreserveExisting] {
        let staging = dir.path().join(format!("staging-{policy:?}"));
        // 创建后、写入前的瞬间权限：就是写入窗口期间别人能看到的权限
        drop(create_staging_file(&staging, true).unwrap());
        assert_eq!(mode_of(&staging) & 0o077, 0, "{policy:?}");
        fs::remove_file(&staging).unwrap();
    }
    // 写入路径本身：Private 下临时文件以 0600 创建（final_mode 不会放宽）
    assert_eq!(final_mode(&target, ModePolicy::Private), Some(0o600));
}

#[cfg(unix)]
#[test]
fn preserving_write_keeps_existing_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("run.sh");
    fs::write(&path, "old").unwrap();
    set_mode(&path, 0o755);

    write_atomic_preserving_mode(&path, "new").unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(mode_of(&path), 0o755);
}

// ---- replace_user_file_atomic ----

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn user_file_write_never_creates_a_missing_parent() {
    let dir = tempfile::tempdir().unwrap();
    let moved = dir.path().join("moved-project");
    let path = moved.join(".ccpanes").join("specs").join("a.spec.md");

    assert!(replace_user_file_atomic(&path, "new").is_err());
    assert!(
        !moved.exists(),
        "the old project directory must not come back"
    );
}

#[test]
fn user_file_write_creates_a_missing_file_in_an_existing_directory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.spec.md");

    replace_user_file_atomic(&path, "new").unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
}

#[cfg(unix)]
#[test]
fn user_file_write_goes_through_a_symlink_and_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let real_dir = dir.path().join("real");
    let link_dir = dir.path().join("links");
    fs::create_dir(&real_dir).unwrap();
    fs::create_dir(&link_dir).unwrap();
    let real = real_dir.join("target.md");
    fs::write(&real, "old").unwrap();
    let link = link_dir.join("a.spec.md");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    replace_user_file_atomic(&link, "new").unwrap();

    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), real);
    assert_eq!(fs::read_to_string(&real).unwrap(), "new");
    // 暂存在真实目标旁边，两边都没有残留
    assert_eq!(entries(&real_dir), vec!["target.md"]);
    assert_eq!(entries(&link_dir), vec!["a.spec.md"]);
}

#[cfg(unix)]
#[test]
fn user_file_write_rejects_a_dangling_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("gone").join("target.md");
    let link = dir.path().join("a.spec.md");
    std::os::unix::fs::symlink(&missing, &link).unwrap();

    assert!(replace_user_file_atomic(&link, "new").is_err());

    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(!dir.path().join("gone").exists());
    assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
}

#[test]
fn user_file_write_handles_a_255_byte_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let name = format!("{}.spec.md", "a".repeat(255 - ".spec.md".len()));
    assert_eq!(name.len(), 255);
    let path = dir.path().join(&name);
    fs::write(&path, "old").unwrap();

    replace_user_file_atomic(&path, "new").unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(entries(dir.path()), vec![name]);
}

#[test]
fn staging_name_is_short_and_fixed_length() {
    for _ in 0..32 {
        let name = random_staging_name();
        assert_eq!(name.len(), 17, "{name}");
        assert!(
            name.starts_with(".ccp-") && name.ends_with(".tmp"),
            "{name}"
        );
        assert!(name[5..13].chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    }
}

#[test]
fn user_file_write_skips_a_taken_staging_name_without_touching_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.spec.md");
    fs::write(&path, "old").unwrap();
    let taken = dir.path().join(".ccp-00000000.tmp");
    fs::write(&taken, "someone else's").unwrap();
    let mut names = [".ccp-00000000.tmp", ".ccp-00000001.tmp"].into_iter();

    replace_user_file_atomic_with(&path, b"new", || names.next().unwrap().to_string()).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    assert_eq!(fs::read_to_string(&taken).unwrap(), "someone else's");
    assert_eq!(entries(dir.path()), vec![".ccp-00000000.tmp", "a.spec.md"]);
}

#[test]
fn failed_user_file_write_keeps_the_target_and_cleans_staging() {
    let dir = tempfile::tempdir().unwrap();
    let blocked = dir.path().join("a.spec.md");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("keep"), "unchanged").unwrap();

    assert!(replace_user_file_atomic(&blocked, "new").is_err());

    assert_eq!(
        fs::read_to_string(blocked.join("keep")).unwrap(),
        "unchanged"
    );
    assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
}

#[cfg(unix)]
#[test]
fn user_file_write_keeps_the_existing_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.spec.md");
    for mode in [0o644, 0o640, 0o755, 0o600] {
        fs::write(&path, "old").unwrap();
        set_mode(&path, mode);
        replace_user_file_atomic(&path, "new").unwrap();
        assert_eq!(mode_of(&path), mode, "{mode:o}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
    }
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: geteuid 没有前置条件，不会失败。
    unsafe { libc::geteuid() == 0 }
}

#[cfg(unix)]
fn make_fifo(path: &Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

/// `fs::write` 对 0444 文件报 EACCES；暂存 + rename 只要目录可写，不能借此绕过只读。
#[cfg(unix)]
#[test]
fn user_file_write_refuses_a_read_only_file() {
    if running_as_root() {
        return; // root 无视权限位，fs::write 也能写
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.spec.md");
    fs::write(&path, "old").unwrap();
    set_mode(&path, 0o444);
    assert!(fs::write(&path, "probe").is_err(), "fs::write baseline");

    let error = replace_user_file_atomic(&path, "new").unwrap_err();

    assert!(format!("{error:#}").contains("not writable"), "{error:#}");
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
    assert_eq!(mode_of(&path), 0o444);
    assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
}

/// 已存在的非普通文件（FIFO、socket，直接或经符号链接）不能被普通文件顶掉。
#[cfg(unix)]
#[test]
fn user_file_write_refuses_non_regular_targets() {
    use std::os::unix::fs::FileTypeExt;
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    make_fifo(&fifo);
    let socket = dir.path().join("sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let fifo_link = dir.path().join("fifo-link");
    std::os::unix::fs::symlink(&fifo, &fifo_link).unwrap();
    let socket_link = dir.path().join("sock-link");
    std::os::unix::fs::symlink(&socket, &socket_link).unwrap();

    for path in [&fifo, &socket, &fifo_link, &socket_link] {
        let error = replace_user_file_atomic(path, "new").unwrap_err();
        assert!(
            format!("{error:#}").contains("not a regular file"),
            "{}: {error:#}",
            path.display()
        );
    }

    assert!(fs::symlink_metadata(&fifo).unwrap().file_type().is_fifo());
    assert!(fs::symlink_metadata(&socket)
        .unwrap()
        .file_type()
        .is_socket());
    assert!(fs::symlink_metadata(&fifo_link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(fs::symlink_metadata(&socket_link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(
        entries(dir.path()),
        vec!["fifo", "fifo-link", "sock", "sock-link"]
    );
}

/// 查目标时的非 NotFound 错误要上报，不当成「新文件」继续往下走。
#[cfg(unix)]
#[test]
fn user_file_write_reports_unexpected_metadata_errors() {
    if running_as_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("locked");
    fs::create_dir(&locked).unwrap();
    let path = locked.join("a.spec.md");
    fs::write(&path, "old").unwrap();
    set_mode(&locked, 0o000);

    let result = replace_user_file_atomic(&path, "new");
    set_mode(&locked, 0o755);

    let error = result.unwrap_err();
    assert!(
        format!("{error:#}").contains("failed to inspect"),
        "{error:#}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), "old");
}

/// 行为差异（有意）：悬空链接即使链接目标的父目录存在也报错；`fs::write` 会新建目标。
#[cfg(unix)]
#[test]
fn user_file_write_rejects_a_dangling_symlink_with_an_existing_parent() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("target.md");
    let link = dir.path().join("a.spec.md");
    std::os::unix::fs::symlink(&missing, &link).unwrap();

    assert!(replace_user_file_atomic(&link, "new").is_err());

    assert!(!missing.exists());
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    assert_eq!(entries(dir.path()), vec!["a.spec.md"]);
}

/// 在后台线程里跑探测，限时等结果：阻塞的写打开会在这里超时，而不是挂住整个测试。
#[cfg(unix)]
fn probe_with_deadline(path: &Path) -> Result<Option<fs::Metadata>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .name("probe".into())
        .spawn(move || {
            let _ = tx.send(existing_target(&path));
        })
        .unwrap();
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("probe blocked: write-open on a FIFO must not wait for a reader")
}

/// 探测路径上的 FIFO（stat 和 open 之间被换进来的情形）：立即报错，不阻塞。
/// 无读者时 `O_NONBLOCK` 让 open 立即 `ENXIO`；有读者时 open 成功，被句柄元数据拒绝。
#[cfg(unix)]
#[test]
fn probe_returns_promptly_with_an_error_for_a_fifo() {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("fifo");
    make_fifo(&fifo);

    let error = probe_with_deadline(&fifo).unwrap_err();
    assert!(
        format!("{error:#}").contains("not a regular file"),
        "{error:#}"
    );

    let _reader = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&fifo)
        .unwrap();
    let error = probe_with_deadline(&fifo).unwrap_err();
    assert!(
        format!("{error:#}").contains("not a regular file"),
        "{error:#}"
    );
}

/// 探测不跟随链接：目标在解析之后被换成链接（哪怕指向可写的普通文件）也报错。
#[cfg(unix)]
#[test]
fn probe_does_not_follow_a_swapped_in_symlink() {
    let dir = tempfile::tempdir().unwrap();
    let elsewhere = dir.path().join("elsewhere.md");
    fs::write(&elsewhere, "other").unwrap();
    let link = dir.path().join("a.spec.md");
    std::os::unix::fs::symlink(&elsewhere, &link).unwrap();

    let error = probe_with_deadline(&link).unwrap_err();
    assert!(
        format!("{error:#}").contains("not a regular file"),
        "{error:#}"
    );
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "other");
}
