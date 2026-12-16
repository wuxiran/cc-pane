use super::*;
use serde_json::json;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn homes() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let managed = root.path().join("managed");
    let user = root.path().join("user");
    std::fs::create_dir_all(&managed).unwrap();
    std::fs::create_dir_all(&user).unwrap();
    (root, managed, user)
}

#[test]
fn three_way_decisions() {
    use Action::*;
    let d = |b, m, u| decide(b, m, u, false, FirstContact::UserWins).0;
    assert_eq!(d(None, Some("a"), Some("a")), Nothing);
    assert_eq!(d(Some("a"), Some("b"), Some("a")), ToUser);
    assert_eq!(d(Some("a"), Some("a"), Some("b")), ToManaged);
    assert_eq!(d(Some("a"), Some("a"), None), DeleteInManaged);
    assert_eq!(d(Some("a"), None, Some("a")), DeleteInUser);
    assert_eq!(d(None, Some("a"), None), ToUser);
    // 首次关联：用户侧胜；清单则合并。
    assert_eq!(d(None, Some("a"), Some("b")), ToManaged);
    assert_eq!(
        decide(None, Some("a"), Some("b"), true, FirstContact::Merge).0,
        Merge
    );
    // 两边都改：mtime 新者胜，并记冲突。
    assert_eq!(
        decide(
            Some("x"),
            Some("a"),
            Some("b"),
            true,
            FirstContact::UserWins
        ),
        (ToUser, true)
    );
    assert_eq!(
        decide(
            Some("x"),
            Some("a"),
            Some("b"),
            false,
            FirstContact::UserWins
        ),
        (ToManaged, true)
    );
}

#[test]
fn credentials_merge_per_key_and_keep_browser_secrets_local() {
    let (_root, managed, user) = homes();
    write(
        &user.join(".credentials.yaml"),
        "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-user\nrecords:\n  client-connection/browser-session:\n    kind: grant\n    payload: user-secret\n",
    );
    write(
        &managed.join(".credentials.yaml"),
        "version: 1\nrefs:\n  OTHER_KEY: sk-managed\nrecords:\n  client-connection/browser-session:\n    kind: grant\n    payload: managed-secret\n",
    );
    let mut baseline = Baseline::default();
    let report = sync_homes(&managed, &user, &mut baseline);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let m = std::fs::read_to_string(managed.join(".credentials.yaml")).unwrap();
    let u = std::fs::read_to_string(user.join(".credentials.yaml")).unwrap();
    for doc in [&m, &u] {
        assert!(
            doc.contains("sk-user") && doc.contains("sk-managed"),
            "{doc}"
        );
    }
    assert!(m.contains("managed-secret") && !m.contains("user-secret"));
    assert!(u.contains("user-secret") && !u.contains("managed-secret"));
    // 日志只有键名，没有值。
    assert!(report.changes.iter().all(|c| !c.contains("sk-")));

    // 用户删掉一个键 → 删除传播到托管侧。
    write(
        &user.join(".credentials.yaml"),
        "version: 1\nrefs:\n  OTHER_KEY: sk-managed\n",
    );
    sync_homes(&managed, &user, &mut baseline);
    let m = std::fs::read_to_string(managed.join(".credentials.yaml")).unwrap();
    assert!(!m.contains("sk-user"), "{m}");
}

#[test]
fn first_link_lets_the_user_file_win_then_changes_flow_both_ways() {
    let (_root, managed, user) = homes();
    let rel = "profiles/web/cordis.patch.yml";
    write(&user.join(rel), "- id: llm-deepseek\n  config: {}\n");
    // 托管侧是 dsh 刚建好的模板，而且更新——首次关联不能让它盖掉用户的设置。
    write(&managed.join(rel), "[]\n");
    let mut baseline = Baseline::default();
    sync_homes(&managed, &user, &mut baseline);
    assert_eq!(
        std::fs::read_to_string(managed.join(rel)).unwrap(),
        "- id: llm-deepseek\n  config: {}\n"
    );
    // 之后在 CC-Panes 里改 → 回到用户侧。
    write(&managed.join(rel), "- id: changed\n");
    sync_homes(&managed, &user, &mut baseline);
    assert_eq!(
        std::fs::read_to_string(user.join(rel)).unwrap(),
        "- id: changed\n"
    );
}

#[test]
fn skills_sync_but_the_system_dir_does_not() {
    let (_root, managed, user) = homes();
    write(&user.join("skills/mine/SKILL.md"), "---\nname: mine\n---\n");
    write(&user.join("skills/.system/x/SKILL.md"), "system");
    sync_homes(&managed, &user, &mut Baseline::default());
    assert!(managed.join("skills/mine/SKILL.md").is_file());
    assert!(!managed.join("skills/.system").exists());
}

#[test]
fn manifests_ignore_the_hook_bridge_and_merge_on_first_contact() {
    let (_root, managed, user) = homes();
    write(
        &user.join("profiles/web/package.json"),
        &json!({"dependencies": {"user-plugin": "link:/abs/user-plugin"},
            "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app", "user-plugin"]}}})
        .to_string(),
    );
    write(
        &managed.join("profiles/web/package.json"),
        &json!({"dependencies": {"@deepseek-ai/dsh-hooks-claude-code": "0.2.2-rc.5", "cc-plugin": "^1.0.0"},
            "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "@deepseek-ai/dsh-web-app", "cc-plugin"]}}})
        .to_string(),
    );
    let report = sync_homes(&managed, &user, &mut Baseline::default());
    assert_eq!(report.manifests.len(), 2);
    let to_user = report.manifests.iter().find(|u| u.home == user).unwrap();
    let to_managed = report.manifests.iter().find(|u| u.home == managed).unwrap();
    // 用户侧拿到并集，但不会被塞进 CC-Panes 的 hooks 桥。
    let deps = to_user.manifest["dependencies"].as_object().unwrap();
    assert!(deps.contains_key("cc-plugin") && deps.contains_key("user-plugin"));
    assert!(!deps.contains_key("@deepseek-ai/dsh-hooks-claude-code"));
    // 托管侧保留自己的 hooks 桥。
    assert!(to_managed.manifest["dependencies"]
        .get("@deepseek-ai/dsh-hooks-claude-code")
        .is_some());
    assert_eq!(
        bundles_of(&to_user.manifest),
        [
            "@deepseek-ai/dsh-base",
            "@deepseek-ai/dsh-web-app",
            "user-plugin",
            "cc-plugin"
        ]
    );
}

#[test]
fn a_bridge_only_difference_is_not_a_change() {
    let (_root, managed, user) = homes();
    let base =
        json!({"dependencies": {}, "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base"]}}});
    let mut with_bridge = base.clone();
    with_bridge["dependencies"]["@deepseek-ai/dsh-hook-protocol"] = json!("0.2.2-rc.5");
    write(&user.join("profiles/web/package.json"), &base.to_string());
    write(
        &managed.join("profiles/web/package.json"),
        &with_bridge.to_string(),
    );
    let report = sync_homes(&managed, &user, &mut Baseline::default());
    assert!(report.manifests.is_empty());
}

#[test]
fn relative_link_specs_become_absolute() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profiles/web");
    let plugin = dir.path().join("plugin");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&plugin).unwrap();
    let spec = absolutize_spec("link:../../plugin", &profile);
    assert_eq!(
        spec,
        format!("link:{}", std::fs::canonicalize(&plugin).unwrap().display())
    );
    assert_eq!(absolutize_spec("^1.2.0", &profile), "^1.2.0");
}

#[test]
fn manifest_apply_installs_before_publishing_the_bundle_list() {
    let (_root, managed, _user) = homes();
    let path = managed.join("profiles/web/package.json");
    write(
        &path,
        &json!({"dependencies": {}, "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base"]}}})
            .to_string(),
    );
    let target = json!({"dependencies": {"p": "link:/x"},
        "dsh": {"profile": {"bundles": ["@deepseek-ai/dsh-base", "p"]}}});
    let update = ManifestUpdate {
        home: managed.clone(),
        profile: "web".into(),
        manifest: target.clone(),
        baseline_key: "k".into(),
        baseline_hash: "h".into(),
    };
    let seen = std::cell::RefCell::new(None);
    apply_manifest(&update, &|_, _| {
        let staged: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        *seen.borrow_mut() = Some(staged);
        Ok(())
    })
    .unwrap();
    let staged = seen.into_inner().unwrap();
    assert_eq!(staged["dependencies"]["p"], "link:/x");
    assert_eq!(
        bundles_of(&staged),
        ["@deepseek-ai/dsh-base"],
        "install 时 bundle 列表还没变"
    );
    let after: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(after, target);

    // install 失败 → 恢复原清单。
    let before = std::fs::read(&path).unwrap();
    let mut failing = update.clone();
    failing.manifest["dependencies"]["q"] = json!("^1");
    assert!(apply_manifest(&failing, &|_, _| Err("pnpm missing".into())).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!managed.join("profiles/web/package.json.lock").exists());
}

#[test]
fn sessions_copy_whole_directories_newest_wins() {
    let (_root, managed, user) = homes();
    let rel = "sessions/--proj--/abc";
    write(&user.join(rel).join("session.v4.jsonl.zstd"), "user-log");
    write(&user.join(rel).join("session.lock"), "");
    let report = sync_homes(&managed, &user, &mut Baseline::default());
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(
        std::fs::read_to_string(managed.join(rel).join("session.v4.jsonl.zstd")).unwrap(),
        "user-log"
    );
    assert!(
        !managed.join(rel).join("session.lock").exists(),
        "租约文件不复制"
    );
    // 已同步（mtime 保留）→ 第二轮无事可做。
    let again = sync_homes(&managed, &user, &mut Baseline::default());
    assert!(again.changes.iter().all(|c| !c.starts_with("session")));
}

#[cfg(unix)]
#[test]
fn a_session_whose_lease_is_held_is_left_alone() {
    use std::os::unix::io::AsRawFd;
    let (_root, managed, user) = homes();
    let dir = user.join("sessions/--proj--/live");
    write(&dir.join("session.v4.jsonl.zstd"), "in-flight");
    write(&dir.join("session.lock"), "");
    let holder = std::fs::File::open(dir.join("session.lock")).unwrap();
    assert_eq!(
        unsafe { libc::flock(holder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
        0
    );
    let report = sync_homes(&managed, &user, &mut Baseline::default());
    assert_eq!(report.skipped_live, ["--proj--/live"]);
    assert!(!managed.join("sessions/--proj--/live").exists());
    drop(holder);
    let report = sync_homes(&managed, &user, &mut Baseline::default());
    assert!(report.skipped_live.is_empty());
    assert!(managed
        .join("sessions/--proj--/live/session.v4.jsonl.zstd")
        .is_file());
}

#[test]
fn storages_and_installed_trees_are_never_synced() {
    let (_root, managed, user) = homes();
    write(&user.join("storages/workspace.json"), "{}");
    write(
        &user.join("profiles/web/pnpm-lock.yaml"),
        "lockfileVersion: '9.0'",
    );
    write(&user.join("profiles/web/node_modules/x/index.js"), "");
    write(&user.join("profiles/desktop/cordis.patch.yml"), "[]");
    write(&user.join(".anonymous-user-id"), "id");
    sync_homes(&managed, &user, &mut Baseline::default());
    for rel in [
        "storages",
        "profiles/web/pnpm-lock.yaml",
        "profiles/web/node_modules",
        "profiles/desktop",
        ".anonymous-user-id",
    ] {
        assert!(!managed.join(rel).exists(), "{rel} must not be synced");
    }
}

#[test]
fn legacy_homes_contribute_sessions_and_missing_keys_only() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path();
    let managed = data.join("dsh-home");
    write(
        &managed.join(".credentials.yaml"),
        "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-new\n",
    );
    let old = data.join("dsh/ws-1234");
    write(
        &old.join(".credentials.yaml"),
        "version: 1\nrefs:\n  DEEPSEEK_API_KEY: sk-old\n  X_KEY: sk-x\n",
    );
    write(&old.join("sessions/--p--/s1/session.v4.jsonl.zstd"), "log");
    let report = migrate_legacy(data, &managed);
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let cred = std::fs::read_to_string(managed.join(".credentials.yaml")).unwrap();
    assert!(cred.contains("sk-new") && !cred.contains("sk-old") && cred.contains("sk-x"));
    assert!(managed
        .join("sessions/--p--/s1/session.v4.jsonl.zstd")
        .is_file());
    assert!(
        old.join("sessions/--p--/s1/session.v4.jsonl.zstd")
            .is_file(),
        "旧目录保留"
    );
}

#[test]
fn file_lock_takes_over_a_dead_holder() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("f");
    // 一个肯定不存在的 pid。
    std::fs::write(dir.path().join("f.lock"), "2147483000\n").unwrap();
    let lock = FileLock::acquire(&target).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("f.lock")).unwrap(),
        format!("{}\n", std::process::id())
    );
    drop(lock);
    assert!(!dir.path().join("f.lock").exists());
}

/// 固定向量来自 Node：
/// `crypto.createHash("sha256").update(path.win32.resolve(p).toLowerCase())`。
/// 名字算错 = 活会话被当成空闲去覆盖，必须与 dsh 逐字节一致。
#[test]
fn win32_lock_name_matches_node() {
    assert_eq!(
        win32_session_lock_name(Path::new(
            "C:/Users/Me/.dsh/sessions/--p--/abc/session.lock"
        )),
        "Local\\dsh-session-lock-61aaf7d0d3a6771fd71bab66b377444880b0103084e8741d9ce20ae20af42f58"
    );
    assert_eq!(
        win32_session_lock_name(Path::new(
            r"C:\Users\Me\AppData\Roaming\com.ccpanes\dsh-home\sessions\g\s1\session.lock"
        )),
        "Local\\dsh-session-lock-a7da24694ca57ecf83585fb1feb4515a8f7d588a0842e6cf3bc0594bab84ef30"
    );
}

#[test]
fn node_win32_resolve_normalizes_like_node() {
    assert_eq!(node_win32_resolve(r"\\?\C:\a\\b\.\c\..\d\"), r"C:\a\b\d");
    assert_eq!(node_win32_resolve("C:/a/b"), r"C:\a\b");
    assert_eq!(
        node_win32_resolve(r"\\?\UNC\srv\share\x\y"),
        r"\\srv\share\x\y"
    );
}

/// Windows：dsh 持有租约时信号量存在 → 活；释放后 → 空闲。
#[cfg(windows)]
#[test]
fn a_session_whose_semaphore_is_held_is_live() {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::CreateSemaphoreW;
    let dir = tempfile::tempdir().unwrap();
    assert!(!session_is_live(dir.path()));
    let name = HSTRING::from(win32_session_lock_name(&dir.path().join("session.lock")));
    let handle = unsafe { CreateSemaphoreW(None, 1, 1, &name) }.unwrap();
    assert!(session_is_live(dir.path()));
    unsafe { CloseHandle(handle) }.unwrap();
    assert!(!session_is_live(dir.path()));
}
